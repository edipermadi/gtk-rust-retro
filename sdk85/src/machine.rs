//! The SDK-85 board: 8085, 8155 RAM/I/O/timer, 8279 keyboard/display
//! controller, and the monitor ROM area.
//!
//! Memory map:
//!   0000-07FF  8355/8755 monitor ROM (provided by the built-in monitor)
//!   0800-0FFF  expansion 8755 socket (empty)
//!   1800       8279 data (memory mapped; 1800-1FFF with A8 = 0)
//!   1900       8279 command/status (A8 = 1)
//!   2000-20FF  8155 RAM
//!   2800-28FF  second 8155 RAM (--expand)
//!
//! I/O map:
//!   00-03  8355/8755 ports (latched)
//!   20-25  8155: command/status, port A, B, C, timer low, timer high
//!   28-2D  second 8155 (--expand)

use crate::cpu::{Bus, Cpu};
use crate::monitor::Monitor;
use std::collections::VecDeque;

pub const CPU_HZ: f64 = 3_072_000.0;
pub const ROM_END: u16 = 0x0800;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Hex(u8),
    /// `.` EXEC
    Exec,
    /// `,` NEXT
    Next,
    Go,
    SubstMem,
    ExamReg,
    SingleStep,
    /// RESET: the 8085 RESET IN line.
    Reset,
    /// VECT INTR: the RST 7.5 input.
    VectIntr,
}

impl Key {
    /// The code the 8279 puts in its FIFO (and RDKBD returns).
    pub fn code(self) -> Option<u8> {
        Some(match self {
            Key::Hex(n) => n,
            Key::Exec => 0x10,
            Key::Next => 0x11,
            Key::Go => 0x12,
            Key::SubstMem => 0x13,
            Key::ExamReg => 0x14,
            Key::SingleStep => 0x15,
            Key::Reset | Key::VectIntr => return None,
        })
    }
}

/// Intel 8279 keyboard/display controller.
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

/// Intel 8155: I/O ports and a 14-bit timer (the RAM lives in `mem`).
#[derive(Clone, Debug, Default)]
pub struct I8155 {
    pub command: u8,
    pub ports: [u8; 3],
    count: u16,
    mode: u8,
    left: i64,
    running: bool,
    tc: bool,
}

impl I8155 {
    fn read(&mut self, reg: u8) -> u8 {
        match reg {
            0 => {
                let v = (self.tc as u8) << 6;
                self.tc = false;
                v
            }
            1..=3 => self.ports[reg as usize - 1],
            4 => self.count as u8,
            _ => (self.count >> 8) as u8 & 0x3F | self.mode << 6,
        }
    }

    fn write(&mut self, reg: u8, v: u8) {
        match reg {
            0 => {
                self.command = v;
                match v >> 6 {
                    1 => self.running = false,
                    3 => {
                        self.running = true;
                        self.left = self.count.max(2) as i64;
                    }
                    _ => {}
                }
            }
            1..=3 => self.ports[reg as usize - 1] = v,
            4 => self.count = (self.count & 0x3F00) | v as u16,
            _ => {
                self.count = (self.count & 0x00FF) | ((v & 0x3F) as u16) << 8;
                self.mode = v >> 6;
            }
        }
    }

    /// Count down `cycles` timer clocks; true at each terminal count.
    fn tick(&mut self, cycles: u32) -> bool {
        if !self.running {
            return false;
        }
        self.left -= cycles as i64;
        if self.left > 0 {
            return false;
        }
        self.tc = true;
        if self.mode & 1 != 0 {
            // continuous modes reload
            let n = self.count.max(2) as i64;
            while self.left <= 0 {
                self.left += n;
            }
        } else {
            self.running = false;
        }
        true
    }
}

pub struct SdkBus {
    pub mem: Vec<u8>,
    pub expanded: bool,
    pub kbd: Kbd8279,
    pub i8155: [I8155; 2],
    pub rom_ports: [u8; 4],
}

impl SdkBus {
    fn new(expanded: bool) -> Self {
        SdkBus {
            mem: vec![0; 0x10000],
            expanded,
            kbd: Kbd8279::default(),
            i8155: [I8155::default(), I8155::default()],
            rom_ports: [0; 4],
        }
    }

    pub fn is_ram(&self, a: u16) -> bool {
        (0x2000..0x2100).contains(&a) || (self.expanded && (0x2800..0x2900).contains(&a))
    }

    pub fn peek(&self, a: u16) -> u8 {
        if self.is_ram(a) {
            self.mem[a as usize]
        } else {
            0xFF
        }
    }

    pub fn poke(&mut self, a: u16, v: u8) {
        if self.is_ram(a) {
            self.mem[a as usize] = v;
        }
    }

    fn timer_tick(&mut self, cycles: u32) -> bool {
        // Only the first 8155's TIMER OUT is wired (to TRAP).
        self.i8155[1].tick(cycles);
        self.i8155[0].tick(cycles)
    }
}

impl Bus for SdkBus {
    fn read(&mut self, a: u16) -> u8 {
        match a {
            0x1800..=0x1FFF if a & 0x100 == 0 => self.kbd.read_data(),
            0x1800..=0x1FFF => self.kbd.status(),
            _ => self.peek(a),
        }
    }

    fn write(&mut self, a: u16, v: u8) {
        match a {
            0x1800..=0x1FFF if a & 0x100 == 0 => self.kbd.write_data(v),
            0x1800..=0x1FFF => self.kbd.command(v),
            _ => self.poke(a, v),
        }
    }

    fn input(&mut self, port: u8) -> u8 {
        match port {
            0x00..=0x03 => self.rom_ports[port as usize],
            0x20..=0x25 => self.i8155[0].read(port - 0x20),
            0x28..=0x2D if self.expanded => self.i8155[1].read(port - 0x28),
            _ => 0xFF,
        }
    }

    fn output(&mut self, port: u8, v: u8) {
        match port {
            0x00..=0x03 => self.rom_ports[port as usize] = v,
            0x20..=0x25 => self.i8155[0].write(port - 0x20, v),
            0x28..=0x2D if self.expanded => self.i8155[1].write(port - 0x28, v),
            _ => {}
        }
    }
}

pub struct Sdk85 {
    pub cpu: Cpu,
    pub bus: SdkBus,
    pub(crate) mon: Monitor,
    pub message: Option<String>,
    pub cycles: u64,
}

impl Sdk85 {
    pub fn new(expanded: bool) -> Self {
        let mut m = Sdk85 {
            cpu: Cpu::new(),
            bus: SdkBus::new(expanded),
            mon: Monitor::default(),
            message: None,
            cycles: 0,
        };
        m.power_on_vectors();
        m.run(1); // through RESET into the monitor
        m
    }

    pub fn in_monitor(&self) -> bool {
        self.mon.active
    }

    pub fn key(&mut self, k: Key) {
        match k {
            Key::Reset => {
                self.cpu.reset();
                self.mon.active = false;
                self.run(1);
            }
            Key::VectIntr => {
                if !self.mon.active {
                    self.cpu.rst75 = true;
                }
            }
            _ if self.mon.active => self.monitor_key(k),
            _ => {
                if let Some(c) = k.code() {
                    self.bus.kbd.press(c);
                }
            }
        }
    }

    pub fn run(&mut self, budget: u64) {
        let end = self.cycles + budget;
        while self.cycles < end {
            if self.mon.active {
                self.cycles = end;
                break;
            }
            if self.cpu.pc < ROM_END && !self.cpu.halted {
                if !self.rom_call() {
                    // Waiting (e.g. RDKBD with no key): let time pass.
                    self.cycles = end;
                }
                continue;
            }
            let c = self.cpu.step(&mut self.bus);
            self.cycles += c as u64;
            if self.bus.timer_tick(c) {
                self.cpu.trap = true;
            }
        }
    }

    /// Segments of the six digits: 8279 display RAM 0-3 is the address
    /// field, 4-5 the data field (bit 0 = a ... bit 6 = g, bit 7 = DP).
    pub fn digits(&self) -> [u8; 6] {
        self.bus.kbd.display[..6].try_into().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_mapped_8279() {
        let mut b = SdkBus::new(false);
        b.write(0x1900, 0x90);
        b.write(0x1800, 0x3F);
        b.write(0x1800, 0x06);
        assert_eq!(&b.kbd.display[..2], &[0x3F, 0x06]);
        b.kbd.press(0x12);
        assert_eq!(b.read(0x1900) & 7, 1);
        b.write(0x1900, 0x40);
        assert_eq!(b.read(0x1800), 0x12);
    }

    #[test]
    fn ram_map() {
        let mut b = SdkBus::new(false);
        b.poke(0x20FF, 1);
        b.poke(0x2800, 1);
        assert_eq!((b.peek(0x20FF), b.peek(0x2800)), (1, 0xFF));
        let mut b = SdkBus::new(true);
        b.poke(0x2800, 1);
        assert_eq!(b.peek(0x2800), 1);
    }

    #[test]
    fn timer_counts_to_trap() {
        let mut b = SdkBus::new(false);
        b.output(0x24, 100);
        b.output(0x25, 0x40); // continuous square wave
        b.output(0x20, 0xC0); // start
        assert!(!b.timer_tick(60));
        assert!(b.timer_tick(60));
        assert_eq!(b.input(0x20) & 0x40, 0x40);
        assert_eq!(b.input(0x20) & 0x40, 0, "TC clears on read");
        assert!(b.timer_tick(100), "reloads");
        b.output(0x20, 0x40); // stop
        assert!(!b.timer_tick(1000));
    }
}
