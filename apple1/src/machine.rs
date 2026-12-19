//! The Apple-1: a 6502 at 1.023 MHz, RAM, a 6821 PIA joining the
//! keyboard and the terminal section, and a 256-byte monitor PROM.
//!
//! Memory map:
//!   0000-0FFF  RAM (more with --ram)
//!   D010-D013  PIA: KBD, KBDCR, DSP, DSPCR (any $Dxxx address with A4=1)
//!   E000-EFFF  RAM (the second 4K bank, where BASIC goes)
//!   FF00-FFFF  monitor PROM (mirrored through $F000-$FFFF)

use crate::monitor::{self, Monitor};
use crate::screen::Screen;
use retro_common::mos6502::{Bus, Cpu};
use std::collections::VecDeque;

pub const CPU_HZ: f64 = 1_022_727.0;
/// The terminal takes at most one character per video frame (60 Hz).
pub const CHAR_CYCLES: u64 = 17_045;

pub struct Pia {
    /// Port A: the last key, with bit 7 set as the keyboard sends it.
    pub kbd: u8,
    /// CA1 flag: a key is waiting (bit 7 of KBDCR).
    pub key_ready: bool,
    pub kbdcr: u8,
    /// Port B output latch (bits 0-6 go to the terminal).
    pub dsp: u8,
    pub ddrb: u8,
    pub dspcr: u8,
    /// The terminal hasn't taken the last character yet (PB7).
    pub busy: bool,
    accept_at: u64,
}

impl Pia {
    fn new() -> Self {
        Pia {
            kbd: 0,
            key_ready: false,
            kbdcr: 0,
            dsp: 0,
            ddrb: 0,
            dspcr: 0,
            busy: false,
            accept_at: 0,
        }
    }
}

pub struct AppleBus {
    pub mem: Vec<u8>,
    /// RAM from $0000 up to here (exclusive).
    pub ram_top: u32,
    pub rom: [u8; 256],
    pub pia: Pia,
    pub screen: Screen,
    /// Keys typed but not yet latched into the PIA.
    pub keys: VecDeque<u8>,
    /// Emulated time, for the terminal's pace.
    pub now: u64,
}

impl AppleBus {
    pub fn is_ram(&self, a: u16) -> bool {
        (a as u32) < self.ram_top || (0xE000..0xF000).contains(&a)
    }

    pub fn peek(&self, a: u16) -> u8 {
        match a {
            _ if self.is_ram(a) => self.mem[a as usize],
            0xF000..=0xFFFF => self.rom[(a & 0xFF) as usize],
            _ => 0xFF,
        }
    }

    /// Store into RAM; anything else is ignored.
    pub fn poke(&mut self, a: u16, v: u8) {
        if self.is_ram(a) {
            self.mem[a as usize] = v;
        }
    }

    fn is_pia(a: u16) -> bool {
        a & 0xF010 == 0xD010
    }

    /// Hand the terminal a character, as a store to DSP does.
    pub fn send(&mut self, v: u8) {
        self.pia.dsp = v;
        self.pia.busy = true;
        // It waits for its turn in the next video frame.
        self.pia.accept_at = (self.now / CHAR_CYCLES + 1) * CHAR_CYCLES;
    }

    /// Let the terminal take a waiting character, and the keyboard latch
    /// the next key.
    pub fn tick(&mut self) {
        if self.pia.busy && self.now >= self.pia.accept_at {
            self.pia.busy = false;
            let c = self.pia.dsp & 0x7F;
            self.screen.put(c);
        }
        if !self.pia.key_ready
            && let Some(k) = self.keys.pop_front()
        {
            self.pia.kbd = k | 0x80;
            self.pia.key_ready = true;
        }
    }

    /// Read KBD: the key, which clears the flag.
    pub fn take_key(&mut self) -> Option<u8> {
        if self.pia.key_ready {
            self.pia.key_ready = false;
            Some(self.pia.kbd)
        } else {
            None
        }
    }
}

impl Bus for AppleBus {
    fn read(&mut self, a: u16) -> u8 {
        if !Self::is_pia(a) {
            return self.peek(a);
        }
        let p = &mut self.pia;
        match a & 3 {
            0 => {
                if p.kbdcr & 4 != 0 {
                    p.key_ready = false;
                    p.kbd
                } else {
                    0
                }
            }
            1 => (p.kbdcr & 0x3F) | (p.key_ready as u8) << 7,
            2 => {
                if p.dspcr & 4 != 0 {
                    (p.dsp & p.ddrb & 0x7F) | (p.busy as u8) << 7
                } else {
                    p.ddrb
                }
            }
            _ => p.dspcr & 0x3F,
        }
    }

    fn write(&mut self, a: u16, v: u8) {
        if !Self::is_pia(a) {
            self.poke(a, v);
            return;
        }
        match a & 3 {
            0 => {} // port A is all inputs
            1 => self.pia.kbdcr = v & 0x3F,
            2 => {
                if self.pia.dspcr & 4 != 0 {
                    self.send(v);
                } else {
                    self.pia.ddrb = v;
                }
            }
            _ => self.pia.dspcr = v & 0x3F,
        }
    }
}

pub struct Apple1 {
    pub cpu: Cpu,
    pub bus: AppleBus,
    /// The built-in monitor, unless a real PROM image was given.
    pub(crate) mon: Option<Monitor>,
    pub message: Option<String>,
}

impl Apple1 {
    /// `ram_kb` of RAM from $0000 (plus the 4K at $E000); `rom` is a
    /// 256-byte monitor PROM image, or None for the built-in monitor.
    pub fn new(ram_kb: u32, rom: Option<[u8; 256]>) -> Self {
        let builtin = rom.is_none();
        let mut m = Apple1 {
            cpu: Cpu::new(),
            bus: AppleBus {
                mem: vec![0; 0x10000],
                ram_top: ram_kb.clamp(4, 48) * 1024,
                rom: rom.unwrap_or_else(monitor::rom_image),
                pia: Pia::new(),
                screen: Screen::default(),
                keys: VecDeque::new(),
                now: 0,
            },
            mon: builtin.then(Monitor::default),
            message: None,
        };
        m.reset();
        m
    }

    pub fn builtin_monitor(&self) -> bool {
        self.mon.is_some()
    }

    /// The RESET key: the CPU and PIA restart; RAM and the screen stay.
    pub fn reset(&mut self) {
        self.bus.pia = Pia::new();
        self.bus.keys.clear();
        if let Some(m) = &mut self.mon {
            m.active = false;
        }
        self.message = None;
        self.cpu.reset(&mut self.bus);
    }

    /// A key from the keyboard (upper case, bit 7 clear).
    pub fn type_key(&mut self, c: u8) {
        self.bus.keys.push_back(c.to_ascii_uppercase() & 0x7F);
    }

    /// True while the built-in monitor has control.
    pub fn in_monitor(&self) -> bool {
        self.mon.as_ref().is_some_and(|m| m.active) || (0xFF00..=0xFF2F).contains(&self.cpu.pc)
    }

    /// Run for (at least) `budget` cycles.
    pub fn run(&mut self, budget: u64) {
        let end = self.cpu.cycles + budget;
        while self.cpu.cycles < end {
            self.bus.now = self.cpu.cycles;
            self.bus.tick();
            if self.mon.is_some() && monitor::owns(self.cpu.pc) {
                self.monitor_step();
                continue;
            }
            self.cpu.step(&mut self.bus);
        }
    }

    /// Point the monitor's examine address at `start`, so `R` runs it.
    pub fn set_start(&mut self, start: u16) {
        if let Some(m) = &mut self.mon {
            m.xam = start;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_map() {
        let mut m = Apple1::new(4, None);
        m.bus.write(0x0FFF, 1);
        m.bus.write(0x1000, 2);
        m.bus.write(0xE123, 3);
        assert_eq!(
            (m.bus.read(0x0FFF), m.bus.read(0x1000), m.bus.read(0xE123)),
            (1, 0xFF, 3)
        );
        assert_eq!(m.bus.read(0xFFFC), 0x00);
        assert_eq!(m.bus.read(0xFFFD), 0xFF);
        assert_eq!(m.bus.read(0xFEEF), m.bus.read(0xFFEF), "PROM mirrors");
        let big = Apple1::new(32, None);
        assert!(big.bus.is_ram(0x7FFF) && !big.bus.is_ram(0x8000));
    }

    #[test]
    fn a_prom_image_runs_as_6502_code() {
        // A stand-in PROM: set up the PIA, print X with ECHO, then wait.
        let mut rom = crate::monitor::rom_image();
        let code = [
            0xA0, 0x7F, 0x8C, 0x12, 0xD0, // LDY #$7F; STY DSP (DDR)
            0xA9, 0xA7, 0x8D, 0x13, 0xD0, // LDA #$A7; STA DSPCR
            0xA9, 0xD8, 0x20, 0xEF, 0xFF, // LDA #'X'; JSR ECHO
            0x4C, 0x0F, 0xFF, //             JMP *
        ];
        rom[..code.len()].copy_from_slice(&code);
        let mut m = Apple1::new(4, Some(rom));
        assert!(!m.builtin_monitor());
        m.run(3 * CHAR_CYCLES);
        assert_eq!(m.bus.screen.text(), "X");
        assert_eq!(m.cpu.pc, 0xFF0F);
    }

    #[test]
    fn pia_keyboard_and_display() {
        let mut b = Apple1::new(4, None).bus;
        // the monitor's PIA setup
        b.write(0xD012, 0x7F);
        b.write(0xD011, 0xA7);
        b.write(0xD013, 0xA7);
        assert_eq!(b.read(0xD011) & 0x80, 0);
        b.keys.push_back(b'A');
        b.tick();
        assert_eq!(b.read(0xD011) & 0x80, 0x80);
        assert_eq!(b.read(0xD010), 0xC1);
        assert_eq!(b.read(0xD011) & 0x80, 0, "reading KBD clears the flag");
        b.now = 100;
        b.write(0xD012, 0xC8);
        assert_eq!(b.read(0xD012) & 0x80, 0x80, "busy");
        b.now = CHAR_CYCLES - 1;
        b.tick();
        assert_eq!(b.read(0xD012) & 0x80, 0x80);
        b.now = CHAR_CYCLES;
        b.tick();
        assert_eq!(b.read(0xD012) & 0x80, 0);
        assert_eq!(b.screen.row(0)[0], b'H');
        // mirrors: any $Dxxx address with A4 set
        assert_eq!(b.read(0xDF13), 0x27);
    }
}
