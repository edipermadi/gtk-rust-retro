//! The IMSAI 8080: 8080 CPU, RAM, front panel and serial boards.
//!
//! I/O map:
//!   $00/$01  MITS 88-SIO style serial (status/data, active-low ready bits)
//!   $02/$03  IMSAI SIO-2 channel A (8251: data/status)
//!   $10/$11  MITS 88-2SIO style serial (6850: status/data)
//!   $FF      in: sense switches (A15-A8), out: programmed output LEDs

use crate::cpu::{Bus, Cpu};
use std::collections::VecDeque;

/// 8080 status word bits, as shown on the front panel.
pub const ST_INTA: u8 = 0x01;
pub const ST_WO: u8 = 0x02; // shown lit when the CPU is *not* writing (/WO)
pub const ST_STACK: u8 = 0x04;
pub const ST_HLTA: u8 = 0x08;
pub const ST_OUT: u8 = 0x10;
pub const ST_M1: u8 = 0x20;
pub const ST_INP: u8 = 0x40;
pub const ST_MEMR: u8 = 0x80;

/// Time-weighted record of what the bus showed, so the panel lights glow
/// in proportion to how often each line was high.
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
            let b = a.trailing_zeros() as usize;
            self.addr[b] += weight;
            a &= a - 1;
        }
        for (bits, acc) in [(data, &mut self.data[..]), (status, &mut self.status[..])] {
            let mut v = bits;
            while v != 0 {
                let b = v.trailing_zeros() as usize;
                acc[b] += weight;
                v &= v - 1;
            }
        }
    }
}

pub struct ImsaiBus {
    pub mem: Vec<u8>,
    /// Installed RAM, from address 0. Reads above return $FF.
    pub ram_size: usize,
    /// Sense switches (the upper eight address switches).
    pub sense: u8,
    /// Last byte written to the programmed output port.
    pub out_port: u8,
    /// Serial input waiting to be read by the CPU.
    pub rx: VecDeque<u8>,
    /// Serial output not yet shown on the terminal.
    pub tx: Vec<u8>,
    activity: Activity,
}

impl ImsaiBus {
    fn new(ram_size: usize) -> Self {
        ImsaiBus {
            mem: vec![0; 0x10000],
            ram_size: ram_size.min(0x10000),
            sense: 0,
            out_port: 0xFF,
            rx: VecDeque::new(),
            tx: Vec::new(),
            activity: Activity::default(),
        }
    }

    pub fn peek(&self, addr: u16) -> u8 {
        if (addr as usize) < self.ram_size {
            self.mem[addr as usize]
        } else {
            0xFF
        }
    }

    pub fn poke(&mut self, addr: u16, v: u8) {
        if (addr as usize) < self.ram_size {
            self.mem[addr as usize] = v;
        }
    }

    fn send(&mut self, v: u8) {
        self.tx.push(v & 0x7F);
    }

    fn recv(&mut self) -> u8 {
        self.rx.pop_front().unwrap_or(0)
    }
}

impl Bus for ImsaiBus {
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
            0x01 | 0x02 | 0x11 => self.recv(),
            // 8251: TxRDY, RxRDY, TxEMPTY
            0x03 => 0x05 | (ready as u8) << 1,
            // 6850: RDRF, TDRE
            0x10 => 0x02 | ready as u8,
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
        match port {
            0x01 | 0x02 | 0x11 => self.send(v),
            0xFF => self.out_port = v,
            _ => {}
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
    pub output: [f32; 8],
    pub inte: bool,
    pub run: bool,
}

pub struct Imsai {
    pub cpu: Cpu,
    pub bus: ImsaiBus,
    pub running: bool,
    /// The 16 address/data paddle switches (up = 1).
    pub switches: u16,
    pub cycles: u64,
}

impl Imsai {
    pub fn new(ram_size: usize) -> Self {
        Imsai {
            cpu: Cpu::new(),
            bus: ImsaiBus::new(ram_size),
            running: false,
            switches: 0,
            cycles: 0,
        }
    }

    pub fn set_switches(&mut self, v: u16) {
        self.switches = v;
        self.bus.sense = (v >> 8) as u8;
    }

    /// Run for up to `budget` cycles if the RUN switch is on.
    pub fn run(&mut self, budget: u64) {
        let end = self.cycles + budget;
        while self.running && self.cycles < end {
            if self.cpu.halted {
                // The bus repeats the halt acknowledge until reset;
                // the data lines float high.
                let rest = end - self.cycles;
                let status = ST_HLTA | ST_MEMR | ST_WO;
                self.bus
                    .activity
                    .note(self.cpu.pc, 0xFF, status, rest.div_ceil(4));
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

    /// EXAMINE: jump to the address set on the switches.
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

    /// DEPOSIT: store the low eight switches at the current address.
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

    /// RESET: the CPU starts again at $0000.
    pub fn reset(&mut self) {
        self.cpu.reset();
    }

    /// EXT CLR: clear the I/O boards.
    pub fn ext_clear(&mut self) {
        self.bus.rx.clear();
        self.bus.out_port = 0xFF;
    }

    /// Point the CPU at a freshly loaded program.
    pub fn set_pc(&mut self, pc: u16) {
        self.cpu.pc = pc;
        self.cpu.halted = false;
    }

    /// The lights since the last call. While stopped, the panel shows the
    /// address and contents of the next instruction to run.
    pub fn panel(&mut self) -> Panel {
        let mut p = Panel {
            inte: self.cpu.inte,
            run: self.running,
            ..Panel::default()
        };
        // Programmed output LEDs light for 0 bits.
        for (b, l) in p.output.iter_mut().enumerate() {
            *l = if self.bus.out_port & (1 << b) == 0 {
                1.0
            } else {
                0.0
            };
        }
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

    #[test]
    fn toggle_in_and_run() {
        let mut m = Imsai::new(0x10000);
        // Deposit MVI A,0AAh; OUT 0FFh; HLT at $0000 using the switches.
        m.set_switches(0x0000);
        m.examine();
        let prog = [0x3E, 0xAA, 0xD3, 0xFF, 0x76];
        m.set_switches(prog[0] as u16);
        m.deposit();
        for &b in &prog[1..] {
            m.set_switches(b as u16);
            m.deposit_next();
        }
        assert_eq!(&m.bus.mem[..5], &prog);
        m.set_switches(0);
        m.examine();
        let p = m.panel(); // shows $3E = 0011_1110 at $0000
        assert_eq!((p.data[0], p.data[1], p.data[7]), (0.0, 1.0, 0.0));
        assert!(p.addr.iter().all(|&l| l == 0.0));
        m.start();
        m.run(1000);
        assert!(m.cpu.halted);
        assert_eq!(m.bus.out_port, 0xAA);
        let p = m.panel();
        assert_eq!(p.output[0], 1.0); // bit 0 is 0 -> lit
        assert_eq!(p.output[1], 0.0);
        assert!(p.status[3] > 0.9); // HLTA
    }

    #[test]
    fn sense_switches_and_serial() {
        let mut m = Imsai::new(0x10000);
        // IN 0FFh; OUT 02h; IN 03h; ANI 02h; JZ 4; IN 02h; OUT 02h; HLT
        let prog = [
            0xDB, 0xFF, 0xD3, 0x02, 0xDB, 0x03, 0xE6, 0x02, 0xCA, 0x04, 0x00, 0xDB, 0x02, 0xD3,
            0x02, 0x76,
        ];
        m.bus.mem[..prog.len()].copy_from_slice(&prog);
        m.set_switches(0x4100);
        m.start();
        m.run(500);
        assert!(!m.cpu.halted, "waits for input");
        m.bus.rx.push_back(b'Z');
        m.run(500);
        assert!(m.cpu.halted);
        assert_eq!(m.bus.tx, b"AZ");
    }

    #[test]
    fn memory_above_ram_is_empty() {
        let mut m = Imsai::new(0x1000);
        m.bus.poke(0x2000, 0x12);
        assert_eq!(m.bus.peek(0x2000), 0xFF);
        m.bus.poke(0x0FFF, 0x12);
        assert_eq!(m.bus.peek(0x0FFF), 0x12);
    }
}
