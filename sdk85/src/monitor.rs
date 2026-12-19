//! A built-in stand-in for the SDK-85 monitor ROM (the original isn't
//! distributed). It takes over whenever the 8085 runs inside the ROM area
//! (0000-07FF): at reset, on RST and TRAP vectors, and when a program
//! calls one of the ROM routines programs commonly use:
//!
//!   UPDAD 0363  show DE in the address field
//!   UPDDT 036E  show A in the data field
//!   RDKBD 02E7  wait for a key, return its code in A
//!   DELAY 05F1  wait about DE x 24 T-states
//!
//! RST 5.5, 6.5 and 7.5 (VECT INTR) jump on to 20C8, 20CB and 20CE in RAM,
//! where a program puts its handlers. RST 1 returns to the monitor.

use crate::cpu::{M55, M65};
use crate::machine::{Key, Sdk85};

pub const UPDAD: u16 = 0x0363;
pub const UPDDT: u16 = 0x036E;
pub const RDKBD: u16 = 0x02E7;
pub const DELAY: u16 = 0x05F1;

/// Where RST 5.5, 6.5 and 7.5 continue in RAM.
const USER_VECTORS: [u16; 3] = [0x20C8, 0x20CB, 0x20CE];
const USER_SP: u16 = 0x20C2;
const USER_PC: u16 = 0x2000;

/// EXAM REG order (NEXT steps through it) and the key for each.
const REGS: [(&str, u8); 12] = [
    ("A", 0xA),
    ("b", 0xB),
    ("C", 0xC),
    ("d", 0xD),
    ("E", 0xE),
    ("F", 0xF),
    ("H", 0x8),
    ("L", 0x9),
    ("SPH", 0x4),
    ("SPL", 0x5),
    ("PCH", 0x6),
    ("PCL", 0x7),
];

#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    val: u16,
    typed: bool,
}

impl Entry {
    fn digit(&mut self, d: u8) {
        if !self.typed {
            self.val = 0;
        }
        self.val = self.val << 4 | d as u16;
        self.typed = true;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Prompt {
    #[default]
    Dash,
    SignOn,
    /// Stopped in a program: show PC and the next opcode.
    Break,
}

#[derive(Clone, Debug)]
enum State {
    Prompt(Prompt),
    SubstAddr { e: Entry },
    SubstData { addr: u16, e: Entry },
    RegSelect,
    Reg { idx: usize, e: Entry },
    Go { e: Entry },
    Step { e: Entry },
}

impl State {
    fn entry(&mut self) -> Option<&mut Entry> {
        match self {
            State::SubstAddr { e }
            | State::SubstData { e, .. }
            | State::Reg { e, .. }
            | State::Go { e }
            | State::Step { e } => Some(e),
            State::Prompt(_) | State::RegSelect => None,
        }
    }
}

impl Default for State {
    fn default() -> Self {
        State::Prompt(Prompt::Dash)
    }
}

#[derive(Debug, Default)]
pub struct Monitor {
    pub active: bool,
    state: State,
    stepping: bool,
}

fn glyph(c: char) -> u8 {
    const HEX: [u8; 16] = [
        0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F, 0x77, 0x7C, 0x39, 0x5E, 0x79,
        0x71,
    ];
    match c {
        '0'..='9' | 'A'..='F' => HEX[c.to_digit(16).unwrap() as usize],
        'b' => 0x7C,
        'd' => 0x5E,
        'G' => 0x3D,
        'H' => 0x76,
        'L' => 0x38,
        'P' => 0x73,
        'r' => 0x50,
        'S' => 0x6D,
        '-' => 0x40,
        _ => 0,
    }
}

fn text(d: &mut [u8], s: &str) {
    for (slot, c) in d.iter_mut().zip(s.chars()) {
        *slot = glyph(c);
    }
}

fn hex(d: &mut [u8], v: u16) {
    let s = format!("{v:0width$X}", width = d.len());
    text(d, &s[s.len() - d.len()..]);
}

impl Sdk85 {
    /// At power-on, each user interrupt vector holds RST 1, so an
    /// interrupt nobody handles returns to the monitor.
    pub(crate) fn power_on_vectors(&mut self) {
        for v in USER_VECTORS {
            self.bus.poke(v, 0xCF);
        }
    }

    fn reg_value(&self, idx: usize) -> u8 {
        let c = &self.cpu;
        match idx {
            0 => c.a,
            1 => c.b,
            2 => c.c,
            3 => c.d,
            4 => c.e,
            5 => c.psw(),
            6 => c.h,
            7 => c.l,
            8 => (c.sp >> 8) as u8,
            9 => c.sp as u8,
            10 => (c.pc >> 8) as u8,
            _ => c.pc as u8,
        }
    }

    fn set_reg_value(&mut self, idx: usize, v: u8) {
        let c = &mut self.cpu;
        match idx {
            0 => c.a = v,
            1 => c.b = v,
            2 => c.c = v,
            3 => c.d = v,
            4 => c.e = v,
            5 => c.set_psw(v),
            6 => c.h = v,
            7 => c.l = v,
            8 => c.sp = (c.sp & 0x00FF) | (v as u16) << 8,
            9 => c.sp = (c.sp & 0xFF00) | v as u16,
            10 => c.pc = (c.pc & 0x00FF) | (v as u16) << 8,
            _ => c.pc = (c.pc & 0xFF00) | v as u16,
        }
    }

    /// Set PC, e.g. after loading a program.
    pub fn set_start(&mut self, pc: u16) {
        self.cpu.pc = pc;
        self.cpu.halted = false;
        if self.mon.active {
            self.mon.state = State::Prompt(Prompt::Break);
            self.show();
        }
    }

    fn ret(&mut self, cycles: u64) {
        self.cpu.pc = self.cpu.pop(&mut self.bus);
        self.cycles += cycles + 10;
    }

    /// Stop the program and hand the keypad to the monitor. While single
    /// stepping, just note why.
    fn stop(&mut self, why: String) {
        self.message = Some(why);
        if !self.mon.stepping {
            self.enter(Prompt::Break);
        }
    }

    fn enter(&mut self, p: Prompt) {
        self.mon.active = true;
        self.mon.state = State::Prompt(p);
        self.show();
    }

    /// The CPU is executing in the ROM area. Returns false when the call
    /// is waiting (RDKBD with no key) and made no progress.
    pub(crate) fn rom_call(&mut self) -> bool {
        let pc = self.cpu.pc;
        match pc {
            0x0000 => {
                // Cold start: fresh user registers, interrupts on with only
                // RST 7.5 (VECT INTR) unmasked.
                let c = &mut self.cpu;
                (c.a, c.b, c.c, c.d, c.e, c.h, c.l) = (0, 0, 0, 0, 0, 0, 0);
                c.set_psw(0);
                c.sp = USER_SP;
                c.pc = USER_PC;
                c.ie = true;
                c.mask = M55 | M65;
                self.bus.kbd = Default::default();
                self.message = None;
                self.enter(Prompt::SignOn);
            }
            0x002C | 0x0034 | 0x003C => {
                self.cpu.pc = USER_VECTORS[((pc - 0x2C) / 8) as usize];
                self.cycles += 10;
            }
            0x0008 => {
                self.cpu.pc = self.cpu.pop(&mut self.bus);
                let at = self.cpu.pc.wrapping_sub(1);
                self.stop(format!("RST 1 at {at:04X}"));
            }
            0x0024 => {
                self.cpu.pc = self.cpu.pop(&mut self.bus);
                let at = self.cpu.pc;
                self.stop(format!("TRAP (8155 timer) at {at:04X}"));
            }
            0x0010 | 0x0018 | 0x0020 | 0x0028 | 0x0030 | 0x0038 => {
                self.cpu.pc = self.cpu.pop(&mut self.bus);
                let at = self.cpu.pc.wrapping_sub(1);
                self.stop(format!("RST {} at {at:04X}", pc / 8));
            }
            UPDAD => {
                let de = self.cpu.de();
                hex(&mut self.bus.kbd.display[..4], de);
                self.ret(400);
            }
            UPDDT => {
                let a = self.cpu.a as u16;
                hex(&mut self.bus.kbd.display[4..6], a);
                self.ret(250);
            }
            RDKBD => match self.bus.kbd.fifo.pop_front() {
                Some(k) => {
                    self.cpu.a = k;
                    self.ret(100);
                }
                None => return false,
            },
            DELAY => {
                let de = self.cpu.de() as u64;
                self.cpu.set_de(0);
                self.cpu.a = 0;
                self.cpu.z = true;
                self.ret(24 * de.max(1));
            }
            _ => {
                let at = self.cpu.pc;
                self.stop(format!(
                    "Program called the monitor ROM at {at:04X}, which the built-in monitor doesn't provide"
                ));
            }
        }
        true
    }

    fn step_once(&mut self) {
        let c = self.cpu.step(&mut self.bus);
        self.cycles += c as u64;
        // Calls into the ROM run to completion as part of the step.
        self.mon.stepping = true;
        for _ in 0..4 {
            if self.cpu.pc >= crate::machine::ROM_END || !self.mon.active || !self.rom_call() {
                break;
            }
        }
        self.mon.stepping = false;
    }

    pub(crate) fn monitor_key(&mut self, k: Key) {
        let mut st = std::mem::take(&mut self.mon.state);
        if let (Key::Hex(d), Some(e)) = (k, st.entry()) {
            e.digit(d);
            self.mon.state = st;
            self.show();
            return;
        }
        self.mon.state = match (st, k) {
            (_, Key::SubstMem) => State::SubstAddr {
                e: Entry::default(),
            },
            (_, Key::ExamReg) => State::RegSelect,
            (_, Key::Go) => State::Go {
                e: Entry::default(),
            },
            (_, Key::SingleStep) => State::Step {
                e: Entry::default(),
            },
            (State::SubstAddr { e }, Key::Next) => State::SubstData {
                addr: e.val,
                e: Entry::default(),
            },
            (State::SubstData { addr, e }, Key::Next | Key::Exec) => {
                if e.typed {
                    self.bus.poke(addr, e.val as u8);
                }
                if k == Key::Next {
                    State::SubstData {
                        addr: addr.wrapping_add(1),
                        e: Entry::default(),
                    }
                } else {
                    State::default()
                }
            }
            (State::RegSelect, Key::Hex(n)) => match REGS.iter().position(|r| r.1 == n) {
                Some(idx) => State::Reg {
                    idx,
                    e: Entry::default(),
                },
                None => State::RegSelect,
            },
            (State::Reg { idx, e }, Key::Next | Key::Exec) => {
                if e.typed {
                    self.set_reg_value(idx, e.val as u8);
                }
                if k == Key::Next && idx + 1 < REGS.len() {
                    State::Reg {
                        idx: idx + 1,
                        e: Entry::default(),
                    }
                } else {
                    State::default()
                }
            }
            (State::Go { e }, Key::Exec) => {
                if e.typed {
                    self.cpu.pc = e.val;
                }
                self.cpu.halted = false;
                self.cpu.ie = true;
                self.mon.active = false;
                self.message = None;
                self.bus.kbd.display = [0; 16];
                return;
            }
            (State::Step { e }, Key::Next) => {
                if e.typed {
                    self.cpu.pc = e.val;
                }
                self.cpu.halted = false;
                self.step_once();
                State::Step {
                    e: Entry::default(),
                }
            }
            (State::SubstAddr { .. } | State::Step { .. } | State::RegSelect, Key::Exec) => {
                State::default()
            }
            (st, _) => st,
        };
        self.show();
    }

    /// Draw the monitor's state into the 8279 display RAM.
    fn show(&mut self) {
        if !self.mon.active {
            return;
        }
        let mut d = [0u8; 6];
        let pc = self.cpu.pc;
        let (addr, data) = d.split_at_mut(4);
        let mut dp = None;
        match &self.mon.state {
            State::Prompt(Prompt::SignOn) => {
                text(addr, "- 80");
                text(data, "85");
            }
            State::Prompt(Prompt::Dash) => text(addr, "-"),
            State::Prompt(Prompt::Break) => {
                hex(addr, pc);
                hex(data, self.bus.peek(pc) as u16);
            }
            State::SubstAddr { e } => {
                if e.typed {
                    hex(addr, e.val);
                }
                dp = Some(3);
            }
            State::SubstData { addr: a, e } => {
                hex(addr, *a);
                hex(
                    data,
                    if e.typed {
                        e.val
                    } else {
                        self.bus.peek(*a) as u16
                    },
                );
                dp = Some(5);
            }
            State::RegSelect => {
                dp = Some(5);
            }
            State::Reg { idx, e } => {
                text(addr, REGS[*idx].0);
                hex(
                    data,
                    if e.typed {
                        e.val
                    } else {
                        self.reg_value(*idx) as u16
                    },
                );
                dp = Some(5);
            }
            State::Go { e } | State::Step { e } => {
                let a = if e.typed { e.val } else { pc };
                hex(addr, a);
                hex(data, self.bus.peek(a) as u16);
                dp = Some(3);
            }
        }
        if let Some(i) = dp {
            d[i] |= 0x80;
        }
        self.bus.kbd.display[..6].copy_from_slice(&d);
    }

    pub fn monitor_status(&self) -> &'static str {
        match &self.mon.state {
            State::Prompt(_) => "ready for a command",
            State::SubstAddr { .. } => "SUBST MEM: address",
            State::SubstData { .. } => "SUBST MEM: data",
            State::RegSelect => "EXAM REG: pick a register",
            State::Reg { .. } => "EXAM REG",
            State::Go { .. } => "GO: start address, then EXEC",
            State::Step { .. } => "SINGLE STEP: NEXT runs one instruction",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Key::*;

    fn keys(m: &mut Sdk85, s: &str) {
        for c in s.chars() {
            m.key(match c {
                ',' => Next,
                '.' => Exec,
                'M' => SubstMem,
                'R' => ExamReg,
                'G' => Go,
                'S' => SingleStep,
                c => Hex(c.to_digit(16).unwrap() as u8),
            });
        }
    }

    #[test]
    fn signs_on() {
        let m = Sdk85::new(false);
        assert!(m.in_monitor());
        assert_eq!(m.digits()[0], glyph('-'));
        assert_eq!(&m.digits()[4..], &[glyph('8'), glyph('5')]);
        assert_eq!((m.cpu.pc, m.cpu.sp), (0x2000, 0x20C2));
    }

    #[test]
    fn substitute_memory() {
        let mut m = Sdk85::new(false);
        keys(&mut m, "M2000,3E,42,.");
        assert_eq!(&m.bus.mem[0x2000..0x2002], &[0x3E, 0x42]);
        assert_eq!(m.monitor_status(), "ready for a command");
    }

    #[test]
    fn go_and_rst1() {
        let mut m = Sdk85::new(false);
        // 2000: MVI A,42h; RST 1
        keys(&mut m, "M2000,3E,42,CF.");
        keys(&mut m, "G2000.");
        assert!(!m.in_monitor());
        m.run(1000);
        assert!(m.in_monitor());
        assert_eq!((m.cpu.a, m.cpu.pc), (0x42, 0x2003));
        assert_eq!(m.message.as_deref(), Some("RST 1 at 2002"));
        // EXAM REG A shows 42; set B to 7
        keys(&mut m, "RA");
        assert_eq!(&m.digits()[4..], &[glyph('4'), glyph('2') | 0x80]);
        keys(&mut m, ",07.");
        assert_eq!(m.cpu.b, 0x07);
    }

    #[test]
    fn single_step() {
        let mut m = Sdk85::new(false);
        keys(&mut m, "M2000,3C,3C,.");
        keys(&mut m, "S2000,,");
        assert_eq!((m.cpu.a, m.cpu.pc), (2, 0x2002));
        assert!(m.in_monitor());
    }

    #[test]
    fn vect_intr_stops_a_program() {
        let mut m = Sdk85::new(false);
        keys(&mut m, "M2000,C3,00,20.");
        keys(&mut m, "G.");
        m.run(10_000);
        assert!(!m.in_monitor());
        m.key(VectIntr);
        m.run(1000);
        assert!(m.in_monitor(), "via RST 7.5 -> 20CE -> RST 1");
        assert_eq!(m.cpu.pc, 0x20CF);
    }

    #[test]
    fn unknown_rom_routine_stops() {
        let mut m = Sdk85::new(false);
        keys(&mut m, "M2000,CD,00,01.");
        keys(&mut m, "G2000.");
        m.run(1000);
        assert!(m.in_monitor());
        assert!(m.message.as_deref().unwrap().contains("0100"));
    }

    #[test]
    fn reset_keeps_ram() {
        let mut m = Sdk85::new(false);
        keys(&mut m, "M2010,99.");
        m.key(Reset);
        assert!(m.in_monitor());
        assert_eq!(m.bus.mem[0x2010], 0x99);
    }
}
