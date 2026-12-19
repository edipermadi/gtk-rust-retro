# sdk85 — an Intel SDK-85 emulator in Rust + GTK 4

An emulator of Intel's SDK-85 (1977) design kit: a 3.072 MHz 8085, an
8155 with 256 bytes of RAM, I/O ports and a timer, and an 8279 driving
six seven-segment LEDs and a 24-key keypad.

```
cargo run --release -p sdk85 -- sdk85/examples/counter.hex
```

Then press **GO** and **EXEC** (`.`). Press **RESET** to stop. The
examples:

- `counter.hex` counts in hex using the monitor's UPDAD, UPDDT and
  DELAY routines.
- `keys.hex` shows the code of each key you press (RDKBD).
- `spin.hex` writes the 8279 directly to spin a segment on every digit,
  and lights the SOD LED once per turn.

## Emulated hardware

- **8085**: the full instruction set with 8085 T-state counts, RIM/SIM,
  and the 8085 flag differences (AND sets AC). The interrupts are TRAP,
  RST 7.5 (edge-latched) and RST 6.5/5.5 (levels), with masks, and HLT
  waits for one. The undocumented 8085 instructions (DSUB, ARHL, RDEL,
  LDHI, LDSI, RSTV, SHLX, JNK, LHLX, JK) and the V (PSW bit 1) and K
  (bit 5) flags are implemented. The K flag follows published
  descriptions and may not match the chip in every case. The core passes
  the TST8080 diagnostic. CPUTEST isn't used, because it expects PSW
  bit 1 to read 1 as on the 8080, while the 8085 keeps V there.
- **Memory**: 8155 RAM at `2000`–`20FF`. `--expand` adds the second
  8155 at `2800`–`28FF`. Reads elsewhere return `FF`.
- **8279** at memory address `1800` (data) and `1900` (command/status):
  display RAM, auto-increment, clear, and an 8-key FIFO. Digits 0–3 are
  the address field and 4–5 the data field. Segment bits are `a`–`g` in
  bits 0–6, with the decimal point in bit 7.
- **8155** ports at `20h`–`25h` (and `28h`–`2Dh` with `--expand`):
  command/status, ports A–C (latched), and the 14-bit timer, clocked at
  the CPU clock. The timer's terminal count sets the status bit and
  raises TRAP.
- **SID and SOD**: a switch drives the SID pin (read with RIM), and an
  LED shows SOD (set with SIM).

While a program runs, keys go to the 8279 FIFO with these codes: `0`–`F`
→ `00`–`0F`, EXEC `10`, NEXT `11`, GO `12`, SUBST MEM `13`, EXAM REG
`14`, SINGLE STEP `15`. **RESET** pulls the 8085's RESET IN. RAM keeps
its contents. **VECT INTR** pulls RST 7.5.

## The monitor

The original monitor ROM isn't included. A built-in monitor takes its
place whenever the 8085 runs inside the ROM area (`0000`–`07FF`):

- **Reset** (`0000`): user registers cleared, SP = `20C2`, PC = `2000`.
  Interrupts are enabled with only RST 7.5 unmasked, so VECT INTR works.
- **RST 1** returns to the monitor, which shows PC and the next opcode.
  Other RSTs and TRAP do the same and say which one it was.
- **RST 5.5, 6.5 and 7.5** jump on to `20C8`, `20CB` and `20CE` in RAM,
  where a program puts its handlers. At power-on each holds RST 1, so
  VECT INTR stops a running program unless it sets up its own handler.
- **ROM routines**, at the addresses SDK-85 program listings commonly
  use (worth checking against your own listings):

| Routine | Address | Does |
|---|---|---|
| UPDAD | `0363` | shows DE in the address field |
| UPDDT | `036E` | shows A in the data field |
| RDKBD | `02E7` | waits for a key and returns its code in A |
| DELAY | `05F1` | waits about DE × 24 T-states |

A call to any other ROM address stops the program, and the status line
names the address.

Keypad commands:

| Key | Use |
|---|---|
| SUBST MEM | Type an address, then NEXT shows its byte. Type a new value, then NEXT for the next byte or EXEC to finish. |
| EXAM REG | Press a register key: `A`–`F` (`F` is the flags), `8` H, `9` L, `4`/`5` SP high/low, `6`/`7` PC high/low. Type a new value, then NEXT for the next register or EXEC to finish. |
| GO | Shows PC. Optionally type an address, then EXEC runs. GO enables interrupts. |
| SINGLE STEP | Shows PC and the opcode. Optionally type an address. Each NEXT runs one instruction, and EXEC finishes. Calls to the ROM routines run as one step. |

The command keys work from any state. The keypad layout follows the
SDK-85. The display messages are the built-in monitor's own.

## Tour

The first time the emulator opens, a short tour walks through its parts:
the display, the keypad keys in groups, the SID switch and SOD LED,
the status line and the header buttons. Each step dims the window except the part it describes. Use
**Next** and **Back** or the arrow keys, and **Esc** to close. Clicks
still go through, so you can try each part as you read. The **?**
button runs it again.

The tour remembers it has been shown with an empty file,
`~/.config/gtk-rust-retro/sdk85-tour-seen`. Delete it to see the tour on
start again.

## Loading programs

Load a program with the open button, or name it on the command line as
`sdk85 file[@ADDR]`. PC is set to its start, so GO then EXEC runs it.

- **Intel HEX** (`.hex`, `.ihx`), including a type 03 start address.
- **Raw binary**: loads at `2000` unless an address is given.

A program has to fit in the RAM.

## Keyboard

| Keypad | Keys |
|---|---|
| `0`–`F` | `0`–`9`, `A`–`F` |
| NEXT `,` | `,` or Space |
| EXEC `.` | `.` or Enter |
| GO | G |
| SUBST MEM | M |
| EXAM REG | X |
| SINGLE STEP | S |
| VECT INTR | Esc |
| RESET | F12 |

**Turbo** runs the CPU 20 times faster.

## Tests

`cargo test -p sdk85` runs the unit tests and the three examples. To run
TST8080 too, put `TST8080.COM` in a folder and run:

```
I8080_TESTS=/path/to/folder cargo test --release -p sdk85 -- --ignored
```

## Debug port

Start with `--debug PORT` to control the emulator over TCP. It listens
on 127.0.0.1 only. Send one command per line, and each reply ends with
`ok` or `error: ...`:

```
$ cargo run --release -p sdk85 -- --debug 7800 &
$ nc localhost 7800
key subst 2 0 0 0 next
2000 00.
5B 3F 3F 3F 3F BF
ok
```

| Command | Does |
|---|---|
| `status`, `regs` | the status line, the CPU registers (with SID/SOD) |
| `peek ADDR [LEN]`, `poke ADDR BYTE...` | read or write memory |
| `key NAME...` | press keys: `0`–`F`, `exec` (`.`), `next` (`,`), `go`, `subst`, `exam`, `step`, `reset`, `vect`. Replies with the display. |
| `display` | the LEDs as text, then each digit's segment byte |
| `sid on\|off` | the SID switch |
| `tour [start\|next\|back\|close]` | run the tour, or say which step is shown |
| `load PATH[@ADDR]`, `turbo on\|off` | as the buttons do |

Every machine also has `help`, `ping`, `sleep MS`, `screenshot PATH
[WINDOW]` (saves a PNG) and `quit`. Numbers are hex (`2000`, `$2000`,
`2000h`, `0x2000`), or decimal with `#`. `type` understands `\r`, `\n`,
`\t`, `\e` and `\xHH`.

## Source layout

- `src/cpu.rs`: 8085 core
- `src/machine.rs`: the board (memory map, 8279, 8155)
- `src/monitor.rs`: the built-in monitor and ROM routines
- `src/loader.rs`: program loading
- `src/main.rs`: GTK user interface
