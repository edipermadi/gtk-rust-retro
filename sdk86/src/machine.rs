//! The SDK-86 board: 8086, RAM, 8279 keyboard/display controller, 8251A
//! serial port and two 8255A parallel ports.
//!
//! Memory map:
//!   00000-007FF  2K RAM (00000-00FFF with --expand)
//!   FE000-FFFFF  monitor ROM (provided by the built-in monitor)
//!
//! I/O map:
//!   FFE8 / FFEA  8279 data / command+status
//!   FFF0 / FFF2  8251A data / command+status
//!   FFF8-FFFF    8255A P1 (even ports) and P2 (odd ports)

use crate::cpu::{Bus, Cpu};
use crate::monitor::Monitor;
use std::collections::VecDeque;

pub const ROM_BASE: u32 = 0xFE000;
pub const CPU_HZ: f64 = 2_457_600.0;

/// Keys on the board's keypad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Hex(u8),
    /// `.` (EXEC): finish a command.
    Exec,
    /// `,` (NEXT): next field or location.
    Next,
    Plus,
    Minus,
    Colon,
    Reg,
    /// SYSTEM RESET: wired to the 8086 RESET line.
    Reset,
    /// INTR: wired to NMI, returns to the monitor.
    Intr,
}

impl Key {
    /// The code the 8279 puts in its FIFO for a key.
    pub fn code(self) -> Option<u8> {
        Some(match self {
            Key::Hex(n) => n,
            Key::Exec => 0x10,
            Key::Next => 0x11,
            Key::Plus => 0x12,
            Key::Minus => 0x13,
            Key::Colon => 0x14,
            Key::Reg => 0x15,
            Key::Reset | Key::Intr => return None,
        })
    }
}

/// Intel 8279 keyboard/display controller: 16 bytes of display RAM that
/// it refreshes onto the LEDs by itself, and an 8-key FIFO.
#[derive(Clone, Debug, Default)]
pub struct Kbd8279 {
    pub display: [u8; 16],
    addr: usize,
    auto_inc: bool,
    read_ram: bool,
    pub fifo: VecDeque<u8>,
    overrun: bool,
}

impl Kbd8279 {
    pub fn press(&mut self, code: u8) {
        if self.fifo.len() < 8 {
            self.fifo.push_back(code);
        } else {
            self.overrun = true;
        }
    }

    fn command(&mut self, v: u8) {
        match v >> 5 {
            2 => self.read_ram = false,
            3 | 4 => {
                self.read_ram = v >> 5 == 3;
                self.auto_inc = v & 0x10 != 0;
                self.addr = (v & 0x0F) as usize;
            }
            6 => {
                if v & 0x10 != 0 {
                    let fill = match (v >> 2) & 3 {
                        2 => 0x20,
                        3 => 0xFF,
                        _ => 0x00,
                    };
                    self.display = [fill; 16];
                }
                if v & 0x03 != 0 {
                    self.fifo.clear();
                    self.overrun = false;
                }
            }
            _ => {}
        }
    }

    fn write_data(&mut self, v: u8) {
        self.display[self.addr] = v;
        if self.auto_inc {
            self.addr = (self.addr + 1) & 0x0F;
        }
    }

    fn read_data(&mut self) -> u8 {
        if self.read_ram {
            let v = self.display[self.addr];
            if self.auto_inc {
                self.addr = (self.addr + 1) & 0x0F;
            }
            v
        } else {
            self.fifo.pop_front().unwrap_or(0)
        }
    }

    fn status(&self) -> u8 {
        let full = (self.fifo.len() >= 8) as u8;
        self.fifo.len().min(7) as u8 | full << 3 | (self.overrun as u8) << 5
    }
}

pub struct SdkBus {
    pub mem: Vec<u8>,
    pub ram_size: usize,
    pub kbd: Kbd8279,
    /// Serial input waiting to be read by the CPU.
    pub rx: VecDeque<u8>,
    /// Serial output not yet shown on the terminal.
    pub tx: Vec<u8>,
    /// 8255A port latches, indexed by port address - FFF8.
    pub ppi: [u8; 8],
}

impl SdkBus {
    fn new(ram_size: usize) -> Self {
        SdkBus {
            mem: vec![0; 0x10_0000],
            ram_size,
            kbd: Kbd8279::default(),
            rx: VecDeque::new(),
            tx: Vec::new(),
            ppi: [0; 8],
        }
    }

    pub fn peek(&self, addr: u32) -> u8 {
        let a = (addr & 0xF_FFFF) as usize;
        if a < self.ram_size { self.mem[a] } else { 0xFF }
    }

    pub fn poke(&mut self, addr: u32, v: u8) {
        let a = (addr & 0xF_FFFF) as usize;
        if a < self.ram_size {
            self.mem[a] = v;
        }
    }
}

impl Bus for SdkBus {
    fn read(&mut self, addr: u32) -> u8 {
        self.peek(addr)
    }

    fn write(&mut self, addr: u32, v: u8) {
        self.poke(addr, v);
    }

    fn input(&mut self, port: u16) -> u8 {
        match port {
            0xFFE8 => self.kbd.read_data(),
            0xFFEA => self.kbd.status(),
            0xFFF0 => self.rx.pop_front().unwrap_or(0),
            // TxRDY, TxEMPTY, DSR, and RxRDY when a byte is waiting
            0xFFF2 => 0x85 | (!self.rx.is_empty() as u8) << 1,
            0xFFF8..=0xFFFF => self.ppi[(port - 0xFFF8) as usize],
            _ => 0xFF,
        }
    }

    fn output(&mut self, port: u16, v: u8) {
        match port {
            0xFFE8 => self.kbd.write_data(v),
            0xFFEA => self.kbd.command(v),
            0xFFF0 => self.tx.push(v & 0x7F),
            0xFFF8..=0xFFFF => self.ppi[(port - 0xFFF8) as usize] = v,
            _ => {}
        }
    }
}

pub struct Sdk86 {
    pub cpu: Cpu,
    pub bus: SdkBus,
    pub(crate) mon: Monitor,
    /// Why the monitor last took over, for the status line.
    pub message: Option<String>,
    pub cycles: u64,
}

impl Sdk86 {
    pub fn new(ram_size: usize) -> Self {
        let mut m = Sdk86 {
            cpu: Cpu::new(),
            bus: SdkBus::new(ram_size),
            mon: Monitor::default(),
            message: None,
            cycles: 0,
        };
        m.run(1); // through the reset vector into the monitor
        m
    }

    pub fn in_monitor(&self) -> bool {
        self.mon.active
    }

    pub fn key(&mut self, k: Key) {
        match k {
            Key::Reset => {
                self.cpu.reset();
                self.bus.kbd = Kbd8279::default();
                self.bus.rx.clear();
                self.mon.active = false;
                self.run(1);
            }
            Key::Intr if !self.mon.active => self.cpu.nmi(),
            _ if self.mon.active => self.monitor_key(k),
            _ => {
                if let Some(c) = k.code() {
                    self.bus.kbd.press(c);
                }
            }
        }
    }

    /// Run for up to `budget` cycles of user code.
    pub fn run(&mut self, budget: u64) {
        let end = self.cycles + budget;
        while self.cycles < end {
            if self.mon.active {
                self.cycles = end;
                break;
            }
            let pc = self.cpu.pc();
            if pc >= ROM_BASE && !self.cpu.halted {
                self.monitor_trap(pc);
                continue;
            }
            self.cycles += self.cpu.step(&mut self.bus) as u64;
        }
    }

    /// Segments lit on each of the eight digits (bit 0 = a ... bit 6 = g,
    /// bit 7 = decimal point): display RAM 0-3 is the address field,
    /// 4-7 the data field.
    pub fn digits(&self) -> [u8; 8] {
        self.bus.kbd.display[..8].try_into().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i8279_display_and_fifo() {
        let mut b = SdkBus::new(0x800);
        b.output(0xFFEA, 0x90); // write display RAM from 0, auto-increment
        for v in [1, 2, 3] {
            b.output(0xFFE8, v);
        }
        assert_eq!(&b.kbd.display[..4], &[1, 2, 3, 0]);
        b.kbd.press(0x05);
        b.kbd.press(0x11);
        assert_eq!(b.input(0xFFEA) & 7, 2);
        b.output(0xFFEA, 0x40);
        assert_eq!(b.input(0xFFE8), 0x05);
        assert_eq!(b.input(0xFFE8), 0x11);
        assert_eq!(b.input(0xFFEA) & 7, 0);
        b.output(0xFFEA, 0xD1); // clear display and FIFO
        assert_eq!(b.kbd.display[0], 0);
    }

    #[test]
    fn serial_status() {
        let mut b = SdkBus::new(0x800);
        assert_eq!(b.input(0xFFF2) & 3, 1);
        b.rx.push_back(b'x');
        assert_eq!(b.input(0xFFF2) & 3, 3);
        assert_eq!(b.input(0xFFF0), b'x');
        b.output(0xFFF0, b'y');
        assert_eq!(b.tx, b"y");
    }

    #[test]
    fn memory_map() {
        let mut b = SdkBus::new(0x800);
        b.poke(0x7FF, 1);
        b.poke(0x800, 1);
        assert_eq!((b.peek(0x7FF), b.peek(0x800)), (1, 0xFF));
        assert_eq!(b.peek(0xFFFF0), 0xFF);
    }
}
