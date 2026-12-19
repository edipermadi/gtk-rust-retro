# kim1 — a KIM-1 emulator in Rust + GTK 4

An emulator of the MOS Technology KIM-1 single-board computer (1976): a
1 MHz 6502, 1K of RAM, two 6530 RRIOT chips, a six-digit LED display and
a 23-key hex keypad.

```
cargo run --release -p kim1 -- kim1/examples/counter.ptp
```

Then press **GO** (or Enter). The counter example shows a six-digit
decimal counter through the monitor's `SCANDS` routine. Its source is
`examples/counter.asm`, which you can load the same way: the emulator
assembles it as it loads.

## Emulated hardware

- **NMOS 6502**: every documented opcode, with NMOS decimal mode, cycle
  counts and the `JMP ($xxFF)` page bug. Undocumented opcodes run as
  NOPs, and JAM opcodes halt the CPU. It passes Klaus Dormann's 6502
  functional test, decimal mode included. The core is shared with the
  Apple-1 in [`retro-common`](../common/src); to run the test, set
  `M6502_TEST=/path/to/6502_functional_test.bin` and run
  `cargo test --release -p retro-common -- --ignored`.
- **6530-002 / 6530-003**: ports, data direction registers and the
  interval timer (÷1/8/64/1024, IRQ flag). The 6530-003 timer IRQ is
  wired to the CPU.
- **Keypad and display**: scanned through the 74145 decoder exactly as
  on the real board. Each LED's brightness comes from how long a program
  lit it, so programs that drive `$1740`/`$1742` themselves display
  correctly, and stop being visible when they stop scanning.
- **Memory map**: only A0–A12 are decoded, so the 8K repeats across
  64K. `--expand` adds RAM at `$0400-$13FF`.
- **SST switch**: raises NMI after each instruction outside the monitor
  ROM. **ST** pulls NMI, and **RS** resets.

## Monitor ROM

The original KIM-1 monitor ROM isn't included. Without it, a **built-in
monitor** runs instead. It provides the keypad interface (AD, DA, +, PC,
GO, ST, RS, SST), saves and restores registers in `$EF-$F5`, and stands
in for the ROM routines programs most often call:

| Routine | Address | | Routine | Address |
|---|---|---|---|---|
| SAVE (BRK/NMI entry) | `$1C00` | | SCAND / SCANDS | `$1F19` / `$1F1F` |
| RESET / START | `$1C22` / `$1C4F` | | AK / KEYIN / GETKEY | `$1EFE` / `$1F40` / `$1F6A` |
| OUTCH / OUTSP / CRLF | `$1EA0` / `$1E9E` / `$1E2F` | | PRTBYT / PRTPNT / GETCH | `$1E3B` / `$1E1E` / `$1E5A` |

The TTY routines print to the **TTY** panel. A program that calls any
other ROM address stops, and the status line names the routine.

To use the original ROM, put your dump in one of these folders:
`--rom-dir DIR`, `./roms/` or `~/.local/share/kim1/`. Accepted files:

- `kim1.bin` (or `kim.bin`): 2048 bytes covering `$1800-$1FFF`, or
- `6530-002.bin` (1024 bytes, `$1C00`), with an optional `6530-003.bin`
  (`$1800`).

With the original ROM, the machine runs in keypad mode. The bit-banged
teletype interface isn't emulated.

At power-on, `$17FA/$17FE` already point to `$1C00`. That makes ST and
BRK return to the monitor, which on the real board you would set by hand.

## Tour

The first time the emulator opens, a short tour walks through its parts:
the display, the keypad, the SST switch, the status line, the header
buttons and the Code and TTY panels. Each step dims the window except
the part it describes. Use **Next** and **Back** or the arrow keys, and
**Esc** to close. Clicks still go through, so you can try each part as
you read. The **?** button runs it again.

The tour remembers it has been shown with an empty file,
`~/.config/gtk-rust-retro/kim1-tour-seen`. Delete it to see the tour on
start again.

## Loading programs

Load a program with the open button, or name it on the command line as
`kim1 file[@ADDR]`. Supported formats:

- **6502 assembly** (`.asm`, `.s`, `.a65`, `.src`): assembled as it
  loads (see below). `.END label` sets the start address,
- **KIM paper tape** (`.ptp`): `;NNAAAA…CCCC` records,
- **Intel HEX** (`.hex`, `.ihx`),
- **raw binary**: loads at `$0200`, or at the address given as
  `file.bin@0300` or in the file name (`game@0300.bin`).

After loading, the monitor's address is set to the start of the program,
so pressing GO runs it.

## Assembler and disassembler

A two-pass 6502 assembler and a disassembler are built in. Both know the
KIM-1's names, so source can call `JSR SCANDS` or `STA POINTL` without
defining them, and disassembly shows those names:

| Kind | Names |
|---|---|
| Monitor routines | `SAVE` `RESET` `START` `PRTPNT` `CRLF` `PRTBYT` `GETCH` `OUTSP` `OUTCH` `AK` `SCAND` `SCANDS` `KEYIN` `GETKEY` |
| Zero page | `PCL` `PCH` `PREG` `SPUSER` `ACC` `YREG` `XREG` (`$EF`–`$F5`), `INH` `POINTL` `POINTH` (`$F9`–`$FB`) |
| I/O | `SAD` `PADD` `SBD` `PBDD` (`$1740`–`$1743`, the display and keypad port) |
| Vectors | `NMIV` `RSTV` `IRQV` (`$17FA`, `$17FC`, `$17FE`) |

A source file's own definitions take priority over these.

**Source syntax:**

```
DELAY   = $E0           ; or DELAY EQU $E0
        *= $0200        ; or .ORG $0200
start   LDA #0          ; labels take an optional colon
loop    JSR SCANDS
        DEC DELAY
        BNE loop
        JMP (vector)
vector  .WORD start     ; also .BYTE 1,"text",'c'  .TEXT "x"  .DS 4
        .END start
```

- **Numbers:** `$hex`, `%binary`, decimal or `'c'`. As in other 6502
  assemblers, `302` is decimal; write `$302` for hex.
- **Expressions:** use `+ - * / & | ^`, unary `-`, `<` (low byte), `>`
  (high byte), `*` (this address) and brackets.
- **Zero page:** an operand known to fit in a byte by the first pass
  uses zero-page addressing.
- **Errors:** each one names its line.

**From the command line,** without opening a window:

```
kim1 --assemble prog.asm             # print a listing and symbol table
kim1 --assemble prog.asm prog.ptp    # ...and write paper tape (or .hex)
kim1 --disassemble prog.ptp          # any loadable file, also prog.bin@0300
```

On a terminal the output is in colour, so labels, mnemonics, directives,
numbers, strings and comments stand out. Output piped to a file or
another program stays plain, as it does when `NO_COLOR` is set.

**In the window,** the **Code** button opens a panel:

- **Disassembly:** with **Follow PC** on, it shows the code at the PC
  while a program runs, or at the monitor's address while you step
  through memory with `+`. A `>` marks that instruction. The view only
  scrolls when the PC leaves the lines shown, so a running loop stays
  still. Type an address in the box to look elsewhere.
- **Labels:** a program loaded from source shows its own labels, as in
  `BNE show`.
- **Cursor:** click a line to put a cursor on it. This turns Follow PC
  off, so the view stays still while the program runs. Then:

  | Key | Does |
  |---|---|
  | ↑ ↓ | the instruction above or below; the view scrolls to keep it in sight |
  | Page Up, Page Down | a screenful up or down |
  | Enter | edit this instruction: the line assembler opens with it filled in. Press Enter there to store the change, and the cursor moves on to the next instruction |
  | Home, Esc | drop the cursor and follow the PC again |

  Other keys still work the keypad.
- **Range:** the listing covers `$0200`–`$03FF`, the RAM free for
  programs (zero page and the stack are below it). Scrolling, the cursor
  and the address box stay inside this range. Following a PC outside it
  leaves the view where it is.
- **Disassembly:** the range is always read from `$0200`, so moving up a
  line is exact. If the cursor or the PC lands inside an instruction (on
  an operand, say), a line starts there.
- **Registers:** the strip at the top shows PC, A, X, Y, SP and P, with
  each flag lit when set. While a program runs these are the CPU's own.
  While the monitor has control they're the ones it saved at
  `$EF`–`$F5`, which GO loads back, so change them there to change what
  GO resumes with. After a step or a stop, the values that changed are
  highlighted.
- **Colours:** mnemonics, numbers, names and registers each have their
  own colour, and a bar marks the current instruction.
- **Line assembler:** type an instruction and press Enter. It is stored
  at the address shown above the box, and the address moves on. Start
  with `0300:` to assemble somewhere else.

## Memory panel

The **Memory** button opens a hex dump: 24 lines of 8 bytes, with the
same bytes as text. With **Follow monitor** on, it keeps the monitor's
address (the one on the display, marked green) in view while the
monitor has control. Bytes a program changed are bright: for a second
while it runs, and until it next starts once it stops.

Click a byte to put the cursor (blue) on it, then:

| Key | Does |
|---|---|
| 0–9, A–F | type a new value, two digits a byte; the cursor moves on |
| ← → ↑ ↓ | a byte, or a line |
| Page Up, Page Down | a screenful |
| Esc | drop a half-typed byte, or follow the monitor again |

Type an address in the box to jump there. The line under the dump names
the byte at the cursor and what's at that address. Only RAM can be
changed. The 6530s' I/O registers show as `--`, because reading them
has side effects (it clears the timer's flag), and so do addresses with
nothing fitted.

## Keyboard

| KIM key | PC key |
|---|---|
| 0–F | 0–9, A–F |
| AD | F1 or `[` |
| DA | F2 or `]` |
| PC | F3 or P |
| + | F4, `+`, `=` or Space |
| GO | F5, Enter or G |
| ST | Esc or S |
| RS | F12 or R |

## Building

You need Rust and the GTK 4 development files (`libgtk-4-dev` on
Debian/Ubuntu). Run tests with `cargo test -p kim1`.

## Debug port

Start with `--debug PORT` to control the emulator over TCP. It listens
on 127.0.0.1 only. Send one command per line, and each reply ends with
`ok` or `error: ...`:

```
$ cargo run --release -p kim1 -- --debug 7800 &
$ nc localhost 7800
key AD 0 2 0 0 DA A 9
8 keys queued
ok
sleep 2000
ok
display
0200 A9
3F 5B 3F 3F 77 6F
ok
```

| Command | Does |
|---|---|
| `status`, `regs` | the status line, the program's registers (the saved ones while the monitor has control) |
| `peek ADDR [LEN]`, `poke ADDR BYTE...` | read or write memory |
| `key NAME...` | press keys 0.15 s apart (emulated time): `0`–`F`, `AD`, `DA`, `+`, `GO`, `PC`, `ST`, `RS` |
| `display` | the LEDs as text, then each digit's segment byte |
| `sst on\|off` | the single-step switch |
| `type TEXT`, `tty` | send to the teletype, read what it printed |
| `disasm [ADDR] [N]` | N instructions (16) from ADDR (the PC, or the monitor's address) |
| `asm [ADDR:] INSTRUCTION` | assemble one line into memory, as the Code panel does |
| `show code\|mem\|tty on\|off` | show or hide a side panel |
| `mem [goto ADDR\|left\|right\|up\|down\|pgup\|pgdn\|home\|esc\|type HEX\|click LINE COL]` | work the memory panel as its keys and clicks do; on its own, print the bytes shown |
| `code [up\|down\|pgup\|pgdn\|home\|enter\|line N]` | move the Code panel's cursor as its keys and clicks do (`line 0` is the top line), and say where it is |
| `tour [start\|next\|back\|close]` | run the tour, or say which step is shown |
| `load PATH[@ADDR]`, `turbo on\|off` | as the buttons do (`.asm` is assembled) |

Keys are queued, so `sleep` before reading the display.

Every machine also has `help`, `ping`, `sleep MS`, `screenshot PATH
[WINDOW]` (saves a PNG) and `quit`. Numbers are hex (`2000`, `$2000`,
`2000h`, `0x2000`), or decimal with `#`. `type` understands `\r`, `\n`,
`\t`, `\e` and `\xHH`.

## Source layout

- `src/riot.rs`: 6530 I/O and timer
- `src/kim.rs`: the machine (bus, keypad, display, built-in monitor)
- `src/loader.rs`: program and ROM loading, paper tape and Intel HEX
  output
- `src/inspect.rs`: the register and memory views
- `src/colour.rs`: syntax colours for the Code panel and the terminal
- `src/symbols.rs`: the KIM-1 names the assembler and disassembler know
- `src/main.rs`: GTK user interface, the Code panel and the command
  line tools

The 6502 core, assembler and disassembler are in the shared
[`retro-common`](../common/src) crate.
