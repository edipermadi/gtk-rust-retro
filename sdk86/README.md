# sdk86 — an Intel SDK-86 emulator in Rust + GTK 4

An emulator of Intel's SDK-86 (1978) design kit: a 2.46 MHz 8086 with
2K of RAM, an 8279 driving eight seven-segment LEDs and a 24-key keypad,
an 8251A serial port and two 8255A parallel ports.

```
cargo run --release -p sdk86 -- sdk86/examples/counter.hex
```

Then press **GO** (`2`) and **EXEC** (`.`). The counter counts in hex on
the data field until you press **INTR**. `examples/hello.hex` writes
HELLO on the display and talks to the serial terminal (open it with the
**TTY** button).

## Emulated hardware

- **8086**: every opcode, including the undocumented aliases and
  SALC/SETMO, with 8086 behaviour such as `PUSH SP` pushing the new value,
  shift counts not masked, POP CS, and REP negating an IDIV quotient. It
  passes the full [SingleStepTests 8086](https://github.com/SingleStepTests/8086)
  suite (646,000 cases) on registers, memory and defined flags. Cycle
  counts are approximate: they don't model bus or prefetch-queue timing.
- **Memory**: 2K of RAM at `00000` (`--expand` for 4K). Other addresses
  read `FF`.
- **8279** at `FFE8h` (data) and `FFEAh` (command/status): display RAM
  writes and reads, auto-increment, clear, and an 8-key FIFO. Digits 0–3
  are the address field and 4–7 the data field, left to right. Segment
  bits are `a`–`g` in bits 0–6, with the decimal point in bit 7.
- **8251A** at `FFF0h` (data) and `FFF2h` (status: bit 0 TxRDY, bit 1
  RxRDY). The serial terminal is an 80x24 glass teletype.
- **8255A** ports `FFF8h`–`FFFFh` latch what's written and read it back.

While a program runs, keypad keys go to the 8279 FIFO with these codes:
`0`–`F` → `00`–`0F`, EXEC `10`, NEXT `11`, `+` `12`, `-` `13`, `:` `14`,
REG `15`. **RESET** resets the CPU, and **INTR** raises NMI, which
returns to the monitor.

## The monitor

The original keypad monitor ROM isn't included. A built-in monitor
takes its place. It runs when the 8086 enters the monitor ROM area: at
reset, or through interrupt vectors 1 (single step), 2 (NMI/INTR) and 3
(breakpoint), which it points at itself at reset. A program can return
to the monitor with `INT 3`. Programs that call routines inside the
original ROM stop, and the status line names the address.

At the `-` prompt, a hex key picks a command:

| Key | Command | Use |
|---|---|---|
| `0` | EB examine byte | `addr` `,` shows a byte. Type a new value, then `,` for the next byte, `-` for the previous one, or `.` to finish. |
| `7` | EW examine word | Like EB, for words. |
| `1` | ER examine register | Press a register key (`0` AX … `D` FL). Type a new value, `,` for the next register, `.` to finish. |
| `2` | GO | `[addr]` `.` runs from CS:IP, or from `addr`. `[addr]` `,` `bp` `.` sets a breakpoint at `bp` first. |
| `3` | ST single step | `[addr]` then `,` runs one instruction and shows the new IP. `.` finishes. |
| `4` / `8` | IB / IW input | `port` `,` reads the port. Press `,` again to read it again. |
| `5` / `9` | OB / OW output | `port` `,` `data` `,` … writes each value. |
| `6` | MV move | `start` `,` `end` `,` `dest` `.` copies the bytes. |

Addresses are `[segment:]offset`, and the segment defaults to CS. Use `:`
to separate the two parts. `+` and `-` add or subtract while you type an
address. REG followed by a register key enters that register's value.
Reset sets CS, DS, SS and ES to 0, IP to 0 and SP to the top of RAM.

The keypad layout and the command keys are reconstructed from the SDK-86
documentation without access to the original ROM, so details may differ
from the real board. The display messages are the built-in monitor's
own.

## Tour

The first time the emulator opens, a short tour walks through its parts:
the display, the keypad keys in groups, the status line, the header
buttons and the serial terminal. Each step dims the window except the part it describes. Use
**Next** and **Back** or the arrow keys, and **Esc** to close. Clicks
still go through, so you can try each part as you read. The **?**
button runs it again.

The tour remembers it has been shown with an empty file,
`~/.config/gtk-rust-retro/sdk86-tour-seen`. Delete it to see the tour on
start again.

## Loading programs

Load a program with the open button, or name it on the command line as
`sdk86 file[@[SEG:]OFF]`. CS:IP is set to its start, so GO `.` runs it.

- **Intel HEX** (`.hex`, `.ihx`), with extended segment (02), start
  segment (03) and extended linear (04) records.
- **Raw binary**: loads at `0000:0100` unless an address is given.

## Keyboard

| Keypad | Keys |
|---|---|
| `0`–`F` | `0`–`9`, `A`–`F` |
| NEXT `,` | `,` or Space |
| EXEC `.` | `.` or Enter |
| `+` / `-` | `+` or `=` / `-` |
| `:` | `:` or `;` |
| REG | R |
| INTR | Esc |
| RESET | F12 |

Click the terminal to type into it. Click the board to give the keyboard
back to the keypad. **Turbo** runs the CPU 20 times faster.

## Debug port

Start with `--debug PORT` to control the emulator over TCP. It listens
on 127.0.0.1 only. Send one command per line, and each reply ends with
`ok` or `error: ...`:

```
$ cargo run --release -p sdk86 -- --debug 7800 &
$ nc localhost 7800
key reg
-    0000
40 00 00 00 3F 3F 3F 3F
ok
```

| Command | Does |
|---|---|
| `status`, `regs` | the status line, the CPU registers |
| `peek ADDR [LEN]`, `poke ADDR BYTE...` | read or write memory; ADDR is physical or `SEG:OFF` |
| `key NAME...` | press keys: `0`–`F`, `exec` (`.`), `next` (`,`), `+`, `-`, `:`, `reg`, `reset`, `intr`. Replies with the display. |
| `display` | the LEDs as text, then each digit's segment byte |
| `type TEXT`, `screen` | send to the serial port, read the terminal's text |
| `tour [start\|next\|back\|close]` | run the tour, or say which step is shown |
| `load PATH[@[SEG:]OFF]`, `turbo on\|off` | as the buttons do |

Every machine also has `help`, `ping`, `sleep MS`, `screenshot PATH
[WINDOW]` (saves a PNG) and `quit`. Numbers are hex (`2000`, `$2000`,
`2000h`, `0x2000`), or decimal with `#`. `type` understands `\r`, `\n`,
`\t`, `\e` and `\xHH`.

## Source layout

- `src/cpu.rs`: 8086 core
- `src/machine.rs`: the board (memory, 8279, 8251A, 8255A)
- `src/monitor.rs`: the built-in keypad monitor
- `src/loader.rs`: program loading
- `src/main.rs`: GTK user interface

The serial terminal is in the shared [`retro-common`](../common/src)
crate.
