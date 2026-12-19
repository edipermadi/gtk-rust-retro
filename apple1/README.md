# apple1 — an Apple-1 emulator in Rust + GTK 4

An emulator of the Apple-1 (1976): a 1 MHz 6502, 8K of RAM, a keyboard,
and a terminal section showing 40x24 upper-case characters on a video
monitor.

```
cargo run --release -p apple1 -- apple1/examples/hello.txt
```

The screen shows `\`, the monitor's prompt. Type `R` and Return to run
the loaded program. `examples/charset.txt` prints every character the
Apple-1 can show, at the terminal's own pace; press Reset to stop it.

## Tour

The first time the emulator opens, a short tour walks through the
screen and the monitor's commands, the status line and the header
buttons. It ends with a tiny program to type in and run. Use **Next**
and **Back** or the arrow keys, and **Esc** to close. The **?** button
runs it again. Hover over any part of the window for a tooltip saying
what it is.

The tour remembers it has been shown with an empty file,
`~/.config/gtk-rust-retro/apple1-tour-seen`. Delete it to see the tour
on start again.

## Emulated hardware

- **MOS 6502** at 1.023 MHz: the KIM-1's core, shared in
  [`retro-common`](../common/src). It passes Klaus Dormann's functional
  test.
- **Memory**: 4K of RAM at `$0000` and 4K at `$E000`, the usual
  Apple-1 setup. `--ram KB` sets the RAM at `$0000` (4 to 48K). Other
  addresses read `$FF`.
- **6821 PIA** at `$D010`–`$D013` (mirrored at every `$Dxxx` address
  with A4 set):
  - `KBD` (`$D010`): the last key, with bit 7 set. Reading it clears
    the flag.
  - `KBDCR` (`$D011`): bit 7 is set while a key is waiting.
  - `DSP` (`$D012`): a store sends a character to the display. Bit 7
    reads 1 until the display has taken it.
  - `DSPCR` (`$D013`): control.
- **Display**: 40x24 characters with a blinking `@` cursor. It takes at
  most one character per video frame (60 a second), as the original
  does, so output appears at the real speed. Return is the only control
  code it obeys. Lower case shows as upper case, and the screen scrolls
  at the bottom.
- **Keyboard**: sends upper-case ASCII. Typed and pasted keys are queued
  and handed over one at a time, so pasting a long program loses
  nothing.

The cassette interface isn't emulated: load programs from files
instead.

## The monitor

The original 256-byte Woz Monitor PROM isn't included. A built-in
monitor takes its place, with the same commands and output:

| Type | Does |
|---|---|
| `0280` | show one location: `0280: A9` |
| `0280.028F` | show a range, eight bytes a line |
| `0280: A9 00 85` | store bytes from `0280` |
| `0280R` | run from `0280` (`R` alone runs from the last address shown) |

Several commands can share a line, as in `0280.0287 0300`. `_`
(Backspace) rubs out a character, ESC cancels the line, and anything it
doesn't understand prints `\`. Its output, blank lines included, is
laid out the way the Woz Monitor lays it out.

Programs can call the usual monitor routines. These are real 6502 code
at the original addresses:

| Address | Routine |
|---|---|
| `$FFEF` | ECHO: print the character in A |
| `$FFDC` | PRBYTE: print A as two hex digits |
| `$FFE5` | PRHEX: print the low digit of A |
| `$FF1F` | GETLINE: return to the monitor (also `$FF00` RESET, `$FF1A` ESCAPE) |

A jump anywhere else in `$FF00`–`$FFDB` returns to the monitor, and the
status line names the address.

If you have a dump of the original PROM, `--rom FILE` (256 bytes) runs
it instead of the built-in monitor. `--basic FILE` loads a 4K image at
`$E000`; start it with `E000R`.

## Loading programs

Load a program with the open button, or name it on the command line as
`apple1 [--ram KB] file[@ADDR]`. Supported formats:

- **Hex text** (`.txt`): the lines you would type at the monitor, the
  usual way Apple-1 programs are shared. `0280: A9 00` stores bytes, a
  line starting with `:` continues where the last one ended, and
  `280R` gives the start address. Lines starting with `;` or `#` are
  comments.
- **Intel HEX** (`.hex`, `.ihx`),
- **raw binary** (`.bin`): loads at `$0280`, or at the address given as
  `file.bin@0300`.

After loading, `R` and Return runs the program. You can also paste hex
text with Ctrl+Shift+V and let the monitor take it in, as you would
type it.

## Keyboard

Typing goes to the Apple-1. Letters are sent as upper case, Backspace
sends `_`, Escape sends ESC, and Ctrl+letter sends control codes.
**Reset** (F12) returns to the monitor and keeps memory and the screen.
**Clear Screen** (F11) clears the display. **Turbo** runs 25 times
faster, display included.

## Debug port

Start with `--debug PORT` to control the emulator over TCP. It listens
on 127.0.0.1 only. Send one command per line, and each reply ends with
`ok` or `error: ...`:

```
$ cargo run --release -p apple1 -- --debug 7800 &
$ nc localhost 7800
type 280: A9 C1 20 EF FF 4C 1F FF\r280R\r
34 keys queued
ok
sleep 2500
ok
screen
\
280: A9 C1 20 EF FF 4C 1F FF

0280: 00
280R

0280: A9A
ok
```

| Command | Does |
|---|---|
| `status`, `regs` | the status line, the CPU registers |
| `peek ADDR [LEN]`, `poke ADDR BYTE...` | read or write memory |
| `type TEXT` | type on the keyboard (`\r` is Return) |
| `screen` | the display's text |
| `reset`, `clear` | the RESET and CLEAR SCREEN keys |
| `load PATH[@ADDR]`, `turbo on\|off` | as the buttons do |
| `tour [start\|next\|back\|close]` | run the tour, or say which step is shown |

Every machine also has `help`, `ping`, `sleep MS`, `screenshot PATH`
(saves a PNG) and `quit`. Numbers are hex (`2000`, `$2000`, `2000h`,
`0x2000`), or decimal with `#`. `type` understands `\r`, `\n`, `\t`,
`\e` and `\xHH`. Output comes at the display's real pace, so `sleep`
(or `turbo on`) before reading the screen.

## Tests

`cargo test -p apple1` checks the memory map, the PIA, the monitor's
commands and output, booting from a PROM image, and both examples.

## Source layout

- `src/machine.rs`: memory, the PIA and the display's timing
- `src/monitor.rs`: the built-in monitor and its PROM routines
- `src/screen.rs`: the 40x24 display
- `src/loader.rs`: program loading
- `src/main.rs`: GTK user interface and debug commands
