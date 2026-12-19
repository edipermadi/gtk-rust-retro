# kim1 — a KIM-1 emulator in Rust + GTK 4

An emulator of the MOS Technology KIM-1 single-board computer (1976): a
1 MHz 6502, 1K of RAM, two 6530 RRIOT chips, a six-digit LED display and
a 23-key hex keypad.

```
cargo run --release -p kim1 -- kim1/examples/counter.ptp
```

Then press **GO** (or Enter). The counter example shows a six-digit
decimal counter through the monitor's `SCANDS` routine.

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

## Loading programs

Load a program with the open button, or name it on the command line as
`kim1 file[@ADDR]`. Supported formats:

- **KIM paper tape** (`.ptp`): `;NNAAAA…CCCC` records,
- **Intel HEX** (`.hex`, `.ihx`),
- **raw binary**: loads at `$0200`, or at the address given as
  `file.bin@0300` or in the file name (`game@0300.bin`).

After loading, the monitor's address is set to the start of the program,
so pressing GO runs it.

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
| `status`, `regs` | the status line, the CPU registers |
| `peek ADDR [LEN]`, `poke ADDR BYTE...` | read or write memory |
| `key NAME...` | press keys 0.15 s apart (emulated time): `0`–`F`, `AD`, `DA`, `+`, `GO`, `PC`, `ST`, `RS` |
| `display` | the LEDs as text, then each digit's segment byte |
| `sst on\|off` | the single-step switch |
| `type TEXT`, `tty` | send to the teletype, read what it printed |
| `load PATH[@ADDR]`, `turbo on\|off` | as the buttons do |

Keys are queued, so `sleep` before reading the display.

Every machine also has `help`, `ping`, `sleep MS`, `screenshot PATH
[WINDOW]` (saves a PNG) and `quit`. Numbers are hex (`2000`, `$2000`,
`2000h`, `0x2000`), or decimal with `#`. `type` understands `\r`, `\n`,
`\t`, `\e` and `\xHH`.

## Source layout

- `src/riot.rs`: 6530 I/O and timer
- `src/kim.rs`: the machine (bus, keypad, display, built-in monitor)
- `src/loader.rs`: program and ROM loading
- `src/main.rs`: GTK user interface
