//! Parts shared by the machines in this workspace.

/// TCP control port for debugging (`--debug PORT`).
pub mod debug;
/// Intel 8080 CPU core (IMSAI 8080, Altair 8800).
pub mod i8080;
/// 80x24 glass-teletype terminal for serial ports.
pub mod terminal;
