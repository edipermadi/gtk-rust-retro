# gtk-rust-retro

Emulators of vintage computers, written in Rust with GTK 4 user
interfaces.

| Machine | Crate | Run it |
|---|---|---|
| Apple-1 (1976, 6502) | [`apple1`](apple1/README.md) | `cargo run --release -p apple1 -- apple1/examples/hello.txt` |
| MOS KIM-1 (1976, 6502) | [`kim1`](kim1/README.md) | `cargo run --release -p kim1 -- kim1/examples/counter.ptp` |
| MITS Altair 8800 (1975, 8080) | [`altair8800`](altair8800/README.md) | `cargo run --release -p altair8800 -- altair8800/examples/lights.hex` |
| IMSAI 8080 (1975, 8080) | [`imsai8080`](imsai8080/README.md) | `cargo run --release -p imsai8080 -- --run imsai8080/examples/echo.hex` |
| Intel SDK-85 (1977, 8085) | [`sdk85`](sdk85/README.md) | `cargo run --release -p sdk85 -- sdk85/examples/counter.hex` |
| Intel SDK-86 (1978, 8086) | [`sdk86`](sdk86/README.md) | `cargo run --release -p sdk86 -- sdk86/examples/counter.hex` |

The [`retro-common`](common/src) crate holds the parts the machines
share: the 6502 and 8080 cores, a 6502 assembler and disassembler, the
serial terminal, the debug port and a guided UI tour.

Every machine takes `--debug PORT` to open a TCP control port on
127.0.0.1. Through it you can press keys and switches, read the display,
lights, registers and memory, type on the terminal, and save screenshots.
Each machine's README lists its commands.

You need Rust and the GTK 4 development files (`libgtk-4-dev` on
Debian/Ubuntu). Run every test with `cargo test`.
