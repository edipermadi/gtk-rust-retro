//! The Altair 8800: 8080 CPU, RAM with memory protect, front panel and
//! MITS serial boards.
//!
//! I/O map:
//!   00/01  88-SIO (status/data; active-low ready bits)
//!   10/11  88-2SIO port A (6850: status/control, data) -> terminal
//!   12/13  88-2SIO port B (nothing connected)
//!   FF     in: sense switches (A15-A8)

use retro_common::i8080::{Bus, Cpu};
use std::collections::VecDeque;

/// 8080 status word bits, as shown on the front panel.
pub const ST_INTA: u8 = 0x01;
pub const ST_WO: u8 = 0x02; // lit when the CPU is *not* writing (/WO)
pub const ST_STACK: u8 = 0x04;
pub const ST_HLTA: u8 = 0x08;
pub const ST_OUT: u8 = 0x10;
pub const ST_M1: u8 = 0x20;
pub const ST_INP: u8 = 0x40;
pub const ST_MEMR: u8 = 0x80;

/// Memory boards protect in 1K blocks.
const BLOCK: usize = 1024;

/// Time-weighted record of what the bus showed, so the lights glow in
/// proportion to how often each line was high.
#[derive(Clone, Debug, Default)]
struct Activity {
    total: u64,
    addr: [u64; 16],
    data: [u64; 8],
    status: [u64; 8],
}

impl Activity {
    fn note(&mut self, addr: u16, data: u8, status: u8, weight: u64) {
        self.total += weight;
        let mut a = addr;
        while a != 0 {
            self.addr[a.trailing_zeros() as usize] += weight;
            a &= a - 1;
        }
        for (bits, acc) in [(data, &mut self.data[..]), (status, &mut self.status[..])] {
            let mut v = bits;
            while v != 0 {
                acc[v.trailing_zeros() as usize] += weight;
                v &= v - 1;
            }
        }
    }
}

pub struct AltairBus {
    pub mem: Vec<u8>,
    /// Installed RAM, from address 0. Reads above return $FF.
    pub ram_size: usize,
    pub protected: [bool; 64],
    /// Sense switches (the upper eight address switches).
    pub sense: u8,
    /// Serial input waiting to be read by the CPU.
    pub rx: VecDeque<u8>,
    /// Serial output not yet shown on the terminal.
    pub tx: Vec<u8>,
    activity: Activity,
}

impl AltairBus {
    fn new(ram_size: usize) -> Self {
        AltairBus {
            mem: vec![0; 0x10000],
            ram_size: ram_size.min(0x10000),
            protected: [false; 64],
            sense: 0,
            rx: VecDeque::new(),
            tx: Vec::new(),
            activity: Activity::default(),
        }
    }

    pub fn is_protected(&self, addr: u16) -> bool {
        self.protected[addr as usize / BLOCK]
    }

    pub fn peek(&self, addr: u16) -> u8 {
        if (addr as usize) < self.ram_size {
            self.mem[addr as usize]
        } else {
            0xFF
        }
    }

    /// Store a byte unless the RAM is missing or protected.
    pub fn poke(&mut self, addr: u16, v: u8) {
        if (addr as usize) < self.ram_size && !self.is_protected(addr) {
            self.mem[addr as usize] = v;
        }
    }

    /// Store a byte even into protected memory (for program loading).
    pub fn load(&mut self, addr: u16, v: u8) {
        if (addr as usize) < self.ram_size {
            self.mem[addr as usize] = v;
        }
    }
}

impl Bus for AltairBus {
    fn read(&mut self, addr: u16) -> u8 {
        let v = self.peek(addr);
        self.activity.note(addr, v, ST_MEMR | ST_WO, 1);
        v
    }

    fn write(&mut self, addr: u16, v: u8) {
        self.activity.note(addr, v, 0, 1);
        self.poke(addr, v);
    }

    fn fetch(&mut self, addr: u16) -> u8 {
        let v = self.peek(addr);
        self.activity.note(addr, v, ST_MEMR | ST_M1 | ST_WO, 1);
        v
    }

    fn stack_read(&mut self, addr: u16) -> u8 {
        let v = self.peek(addr);
        self.activity.note(addr, v, ST_MEMR | ST_STACK | ST_WO, 1);
        v
    }

    fn stack_write(&mut self, addr: u16, v: u8) {
        self.activity.note(addr, v, ST_STACK, 1);
        self.poke(addr, v);
    }

    fn input(&mut self, port: u8) -> u8 {
        let ready = !self.rx.is_empty();
        let v = match port {
            // 88-SIO: bit 0 low = byte waiting, bit 7 low = ready to send
            0x00 => {
                if ready {
                    0x7E
                } else {
                    0x7F
                }
            }
            0x01 | 0x11 => self.rx.pop_front().unwrap_or(0),
            // 6850: RDRF, TDRE
            0x10 => 0x02 | ready as u8,
            0x12 => 0x02,
            0x13 => 0,
            0xFF => self.sense,
            _ => 0xFF,
        };
        self.activity
            .note(u16::from_le_bytes([port, port]), v, ST_INP | ST_WO, 1);
        v
    }

    fn output(&mut self, port: u8, v: u8) {
        self.activity
            .note(u16::from_le_bytes([port, port]), v, ST_OUT, 1);
        if port == 0x01 || port == 0x11 {
            self.tx.push(v & 0x7F);
        }
    }
}

/// Brightness (0.0..=1.0) of every front panel light.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    pub addr: [f32; 16],
    pub data: [f32; 8],
    /// Indexed by status bit (see the `ST_*` constants).
    pub status: [f32; 8],
    pub inte: bool,
    pub prot: bool,
    pub wait: bool,
}

pub struct Altair {
    pub cpu: Cpu,
    pub bus: AltairBus,
    pub running: bool,
    /// The 16 address/data switches (up = 1).
    pub switches: u16,
    pub cycles: u64,
}

impl Altair {
    pub fn new(ram_size: usize) -> Self {
        Altair {
            cpu: Cpu::new(),
            bus: AltairBus::new(ram_size),
            running: false,
            switches: 0,
            cycles: 0,
        }
    }

    pub fn set_switches(&mut self, v: u16) {
        self.switches = v;
        self.bus.sense = (v >> 8) as u8;
    }

    /// Run for up to `budget` cycles if RUN is on.
    pub fn run(&mut self, budget: u64) {
        let end = self.cycles + budget;
        while self.running && self.cycles < end {
            if self.cpu.halted {
                // The halt acknowledge repeats; the data lines float high.
                let rest = end - self.cycles;
                self.bus.activity.note(
                    self.cpu.pc,
                    0xFF,
                    ST_HLTA | ST_MEMR | ST_WO,
                    rest.div_ceil(4),
                );
                self.cycles = end;
                break;
            }
            self.cycles += self.cpu.step(&mut self.bus) as u64;
        }
    }

    // ---- front panel switches

    pub fn stop(&mut self) {
        self.running = false;
    }

    pub fn start(&mut self) {
        self.running = true;
    }

    /// SINGLE STEP: one instruction while stopped.
    pub fn single_step(&mut self) {
        if !self.running {
            self.cycles += self.cpu.step(&mut self.bus) as u64;
        }
    }

    pub fn examine(&mut self) {
        if !self.running {
            self.cpu.pc = self.switches;
            self.cpu.halted = false;
        }
    }

    pub fn examine_next(&mut self) {
        if !self.running {
            self.cpu.pc = self.cpu.pc.wrapping_add(1);
            self.cpu.halted = false;
        }
    }

    /// DEPOSIT: store switches 7-0 at the current address (not into
    /// protected memory).
    pub fn deposit(&mut self) {
        if !self.running {
            self.bus.poke(self.cpu.pc, self.switches as u8);
        }
    }

    pub fn deposit_next(&mut self) {
        if !self.running {
            self.examine_next();
            self.deposit();
        }
    }

    /// PROTECT / UNPROTECT the 1K block holding the current address.
    pub fn protect(&mut self, on: bool) {
        if !self.running {
            self.bus.protected[self.cpu.pc as usize / BLOCK] = on;
        }
    }

    /// RESET: the CPU starts again at 0000.
    pub fn reset(&mut self) {
        self.cpu.reset();
    }

    /// CLR: clear the I/O boards.
    pub fn clear(&mut self) {
        self.bus.rx.clear();
    }

    pub fn set_pc(&mut self, pc: u16) {
        self.cpu.pc = pc;
        self.cpu.halted = false;
    }

    /// The lights since the last call. While stopped, the panel shows the
    /// address and contents of the next instruction.
    pub fn panel(&mut self) -> Panel {
        let mut p = Panel {
            inte: self.cpu.inte,
            prot: self.bus.is_protected(self.cpu.pc),
            wait: !self.running,
            ..Panel::default()
        };
        let act = std::mem::take(&mut self.bus.activity);
        if self.running && act.total > 0 {
            let level = |n: u64| {
                let duty = n as f32 / act.total as f32;
                if duty < 0.02 {
                    0.0
                } else {
                    0.3 + 0.7 * duty.sqrt()
                }
            };
            for b in 0..16 {
                p.addr[b] = level(act.addr[b]);
            }
            for b in 0..8 {
                p.data[b] = level(act.data[b]);
                p.status[b] = level(act.status[b]);
            }
        } else {
            let pc = self.cpu.pc;
            let (data, status) = if self.cpu.halted {
                (0xFF, ST_HLTA | ST_MEMR | ST_WO)
            } else {
                (self.bus.peek(pc), ST_M1 | ST_MEMR | ST_WO)
            };
            let on = |v: bool| if v { 1.0 } else { 0.0 };
            for b in 0..16 {
                p.addr[b] = on(pc & (1 << b) != 0);
            }
            for b in 0..8 {
                p.data[b] = on(data & (1 << b) != 0);
                p.status[b] = on(status & (1 << b) != 0);
            }
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toggle_in(m: &mut Altair, at: u16, prog: &[u8]) {
        m.set_switches(at);
        m.examine();
        m.set_switches(prog[0] as u16);
        m.deposit();
        for &b in &prog[1..] {
            m.set_switches(b as u16);
            m.deposit_next();
        }
        m.set_switches(at);
        m.examine();
    }

    #[test]
    fn toggle_in_and_run() {
        let mut m = Altair::new(0x10000);
        // IN 0FFh; STA 0080h; HLT
        toggle_in(&mut m, 0, &[0xDB, 0xFF, 0x32, 0x80, 0x00, 0x76]);
        let p = m.panel(); // DB = 1101_1011 at 0000
        assert_eq!((p.data[0], p.data[2], p.data[7]), (1.0, 0.0, 1.0));
        assert!(p.wait);
        m.set_switches(0xA500);
        m.start();
        m.run(1000);
        assert!(m.cpu.halted);
        assert_eq!(m.bus.mem[0x80], 0xA5);
        let p = m.panel();
        assert!(p.status[3] > 0.9 && !p.wait); // HLTA, running
    }

    #[test]
    fn memory_protect() {
        let mut m = Altair::new(0x10000);
        m.set_switches(0x0400);
        m.examine();
        m.protect(true);
        assert!(m.panel().prot);
        m.set_switches(0x55);
        m.deposit();
        assert_eq!(m.bus.mem[0x400], 0, "deposit refused");
        // MVI A,1; STA 0410h; STA 0010h; HLT
        toggle_in(
            &mut m,
            0,
            &[0x3E, 0x01, 0x32, 0x10, 0x04, 0x32, 0x10, 0x00, 0x76],
        );
        m.start();
        m.run(1000);
        assert_eq!((m.bus.mem[0x410], m.bus.mem[0x10]), (0, 1));
        m.stop();
        m.set_switches(0x0400);
        m.examine();
        m.protect(false);
        assert!(!m.panel().prot);
    }

    #[test]
    fn serial_boards() {
        let mut m = Altair::new(0x10000);
        m.bus.rx.push_back(b'x');
        assert_eq!(m.bus.input(0x10) & 3, 3);
        assert_eq!(m.bus.input(0x00) & 0x81, 0x00);
        assert_eq!(m.bus.input(0x11), b'x');
        assert_eq!(m.bus.input(0x10) & 3, 2);
        assert_eq!(m.bus.input(0x00) & 0x01, 1);
        m.bus.output(0x11, b'A');
        m.bus.output(0x01, b'B');
        assert_eq!(m.bus.tx, b"AB");
    }
}
