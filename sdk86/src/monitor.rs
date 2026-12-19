//! A built-in stand-in for the SDK-86 keypad monitor (the original ROM
//! isn't distributed). It runs outside the CPU: when the 8086 fetches from
//! the monitor ROM area (reset, or interrupt vectors 1-3, which point
//! there), the monitor takes over the keypad and display until GO.
//!
//! Commands, picked with a hex key at the `-` prompt:
//!   0 EB  examine/modify bytes     7 EW  examine/modify words
//!   1 ER  examine/modify registers 2 GO  run, with optional breakpoint
//!   3 ST  single step              6 MV  block move
//!   4 IB / 8 IW  input from a port 5 OB / 9 OW  output to a port
//! Addresses are `[segment:]offset` (segment defaults to CS); `,` moves to
//! the next field or location, `.` executes, REG + a register key enters
//! that register's value, `+`/`-` add or subtract two values.

use crate::cpu::{AX, BP, BX, CS, CX, DI, DS, DX, ES, SI, SP, SS, phys};
use crate::machine::{Key, Sdk86};

/// Where the monitor's interrupt vectors and reset vector point.
const ENTRY_TRAP: u32 = 0xFF010;
const ENTRY_NMI: u32 = 0xFF020;
const ENTRY_BRK: u32 = 0xFF030;
const ENTRY_RESET: u32 = 0xFFFF0;

const REG_NAMES: [&str; 14] = [
    "AX", "bX", "CX", "dX", "SP", "bP", "SI", "dI", "CS", "dS", "SS", "ES", "IP", "FL",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cmd {
    ExamByte,
    ExamWord,
    Go,
    InByte,
    InWord,
    OutByte,
    OutWord,
    Move,
}

/// A value being typed: `[segment:]offset`, optionally `a+b` or `a-b`.
#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    seg: Option<u16>,
    val: u16,
    typed: bool,
    pending: Option<(bool, u16)>,
}

impl Entry {
    fn digit(&mut self, d: u8) {
        if !self.typed {
            self.val = 0;
        }
        self.val = self.val << 4 | d as u16;
        self.typed = true;
    }

    fn set(&mut self, v: u16) {
        self.val = v;
        self.typed = true;
    }

    fn colon(&mut self) {
        self.seg = Some(self.value());
        self.pending = None;
        self.val = 0;
        self.typed = false;
    }

    fn op(&mut self, minus: bool) {
        self.pending = Some((minus, self.value()));
        self.val = 0;
        self.typed = false;
    }

    fn value(&self) -> u16 {
        match self.pending {
            Some((true, a)) => a.wrapping_sub(self.val),
            Some((false, a)) => a.wrapping_add(self.val),
            None => self.val,
        }
    }

    fn given(&self) -> bool {
        self.typed || self.seg.is_some() || self.pending.is_some()
    }
}

#[derive(Clone, Debug, Default)]
enum State {
    #[default]
    Prompt,
    /// Typing the first field of a command.
    Addr {
        cmd: Cmd,
        e: Entry,
    },
    Mem {
        word: bool,
        seg: u16,
        off: u16,
        e: Entry,
    },
    RegSelect,
    Reg {
        idx: usize,
        e: Entry,
    },
    GoBreak {
        e: Entry,
    },
    Step {
        e: Entry,
    },
    Port {
        word: bool,
        out: bool,
        port: u16,
        last: u16,
        e: Entry,
    },
    Move {
        stage: u8,
        src: (u16, u16),
        end: u16,
        e: Entry,
    },
}

impl State {
    fn entry(&mut self) -> Option<&mut Entry> {
        match self {
            State::Addr { e, .. }
            | State::Mem { e, .. }
            | State::Reg { e, .. }
            | State::GoBreak { e }
            | State::Step { e }
            | State::Port { e, .. }
            | State::Move { e, .. } => Some(e),
            State::Prompt | State::RegSelect => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Monitor {
    pub active: bool,
    state: State,
    reg_key: bool,
    breakpoint: Option<(u32, u8)>,
    signon: bool,
}

/// Seven-segment pattern for a character (bit 0 = a ... bit 6 = g).
fn glyph(c: char) -> u8 {
    const HEX: [u8; 16] = [
        0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F, 0x77, 0x7C, 0x39, 0x5E, 0x79,
        0x71,
    ];
    match c {
        '0'..='9' | 'A'..='F' => HEX[c.to_digit(16).unwrap() as usize],
        'b' => 0x7C,
        'c' => 0x58,
        'd' => 0x5E,
        'G' => 0x3D,
        'H' | 'X' => 0x76,
        'I' => 0x30,
        'L' => 0x38,
        'n' => 0x54,
        'o' => 0x5C,
        'P' => 0x73,
        'r' => 0x50,
        'S' => 0x6D,
        't' => 0x78,
        'U' => 0x3E,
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

impl Sdk86 {
    fn reg_value(&self, idx: usize) -> u16 {
        let c = &self.cpu;
        match idx {
            0 => c.regs[AX],
            1 => c.regs[BX],
            2 => c.regs[CX],
            3 => c.regs[DX],
            4 => c.regs[SP],
            5 => c.regs[BP],
            6 => c.regs[SI],
            7 => c.regs[DI],
            8 => c.sregs[CS],
            9 => c.sregs[DS],
            10 => c.sregs[SS],
            11 => c.sregs[ES],
            12 => c.ip,
            _ => c.flags,
        }
    }

    fn set_reg_value(&mut self, idx: usize, v: u16) {
        let c = &mut self.cpu;
        match idx {
            0 => c.regs[AX] = v,
            1 => c.regs[BX] = v,
            2 => c.regs[CX] = v,
            3 => c.regs[DX] = v,
            4 => c.regs[SP] = v,
            5 => c.regs[BP] = v,
            6 => c.regs[SI] = v,
            7 => c.regs[DI] = v,
            8 => c.sregs[CS] = v,
            9 => c.sregs[DS] = v,
            10 => c.sregs[SS] = v,
            11 => c.sregs[ES] = v,
            12 => c.ip = v,
            _ => c.set_flags(v),
        }
    }

    /// Set CS:IP, e.g. after loading a program.
    pub fn set_start(&mut self, seg: u16, off: u16) {
        self.cpu.sregs[CS] = seg;
        self.cpu.ip = off;
        self.cpu.halted = false;
        if self.mon.active {
            self.mon.state = State::Prompt;
            self.mon.signon = false;
            self.show();
        }
    }

    /// Called when the CPU reaches the monitor ROM area.
    pub(crate) fn monitor_trap(&mut self, pc: u32) {
        match pc {
            ENTRY_RESET => {
                // Point the single-step, NMI and breakpoint vectors at the
                // monitor, and give the user a clean register set.
                for (n, entry) in [(1u32, ENTRY_TRAP), (2, ENTRY_NMI), (3, ENTRY_BRK)] {
                    let off = (entry - 0xFF000) as u16;
                    for (i, b) in [off.to_le_bytes(), 0xFF00u16.to_le_bytes()]
                        .concat()
                        .iter()
                        .enumerate()
                    {
                        self.bus.poke(n * 4 + i as u32, *b);
                    }
                }
                self.cpu.sregs = [0; 4];
                self.cpu.ip = 0;
                self.cpu.regs = [0; 8];
                self.cpu.regs[SP] = self.bus.ram_size.min(0x10000) as u16;
                self.mon.breakpoint = None;
                self.message = None;
                self.mon.signon = true;
            }
            ENTRY_TRAP | ENTRY_NMI | ENTRY_BRK => {
                self.cpu.pop_frame(&mut self.bus);
                let at = phys(self.cpu.sregs[CS], self.cpu.ip.wrapping_sub(1));
                self.message = Some(match (pc, self.mon.breakpoint.take()) {
                    (ENTRY_BRK, Some((a, b))) if a == at => {
                        self.bus.poke(a, b);
                        self.cpu.ip = self.cpu.ip.wrapping_sub(1);
                        format!("Breakpoint at {}", self.cs_ip())
                    }
                    (_, bp) => {
                        // Not ours: take the breakpoint out anyway.
                        if let Some((a, b)) = bp {
                            self.bus.poke(a, b);
                        }
                        match pc {
                            ENTRY_BRK => format!("INT 3, stopped at {}", self.cs_ip()),
                            ENTRY_NMI => format!("Interrupted at {}", self.cs_ip()),
                            _ => format!("Single step trap at {}", self.cs_ip()),
                        }
                    }
                });
                self.mon.signon = false;
            }
            _ => {
                self.message = Some(format!(
                    "Program called the monitor ROM at {pc:05X}, which the built-in monitor doesn't provide"
                ));
                self.mon.signon = false;
            }
        }
        self.mon.active = true;
        self.mon.state = State::Prompt;
        self.mon.reg_key = false;
        self.show();
    }

    fn cs_ip(&self) -> String {
        format!("{:04X}:{:04X}", self.cpu.sregs[CS], self.cpu.ip)
    }

    fn go(&mut self) {
        self.mon.active = false;
        self.message = None;
        self.bus.kbd.display = [0; 16];
    }

    fn step_once(&mut self) {
        self.cycles += self.cpu.step(&mut self.bus) as u64;
        // An INT 3 or trap while stepping lands in the monitor: undo it.
        if matches!(self.cpu.pc(), ENTRY_TRAP | ENTRY_NMI | ENTRY_BRK) {
            self.cpu.pop_frame(&mut self.bus);
        }
    }

    fn read_port(&mut self, port: u16, word: bool) -> u16 {
        use crate::cpu::Bus;
        let lo = self.bus.input(port) as u16;
        if word {
            lo | (self.bus.input(port.wrapping_add(1)) as u16) << 8
        } else {
            lo
        }
    }

    pub(crate) fn monitor_key(&mut self, k: Key) {
        let mut st = std::mem::take(&mut self.mon.state);
        // REG followed by a register key enters that register's value.
        if self.mon.reg_key {
            self.mon.reg_key = false;
            if let (Key::Hex(n), Some(e)) = (k, st.entry())
                && n < 14
            {
                e.set(self.reg_value(n as usize));
            }
            self.mon.state = st;
            self.show();
            return;
        }
        self.mon.signon = false;
        let cs = self.cpu.sregs[CS];
        let in_mem = matches!(st, State::Mem { .. });
        if let Some(e) = st.entry() {
            let edited = match k {
                Key::Hex(d) => {
                    e.digit(d);
                    true
                }
                Key::Colon => {
                    e.colon();
                    true
                }
                Key::Plus => {
                    e.op(false);
                    true
                }
                Key::Minus if !in_mem => {
                    e.op(true);
                    true
                }
                Key::Reg => {
                    self.mon.reg_key = true;
                    true
                }
                _ => false,
            };
            if edited {
                self.mon.state = st;
                self.show();
                return;
            }
        }
        let next = k == Key::Next;
        self.mon.state = match (st, k) {
            (State::Prompt, Key::Hex(n)) => {
                let cmd = |cmd| State::Addr {
                    cmd,
                    e: Entry::default(),
                };
                match n {
                    0 => cmd(Cmd::ExamByte),
                    1 => State::RegSelect,
                    2 => cmd(Cmd::Go),
                    3 => State::Step {
                        e: Entry::default(),
                    },
                    4 => cmd(Cmd::InByte),
                    5 => cmd(Cmd::OutByte),
                    6 => cmd(Cmd::Move),
                    7 => cmd(Cmd::ExamWord),
                    8 => cmd(Cmd::InWord),
                    9 => cmd(Cmd::OutWord),
                    _ => State::Prompt,
                }
            }
            (State::Addr { cmd, e }, Key::Next | Key::Exec) => {
                let (seg, off) = (e.seg.unwrap_or(cs), e.value());
                match cmd {
                    Cmd::ExamByte | Cmd::ExamWord if next => State::Mem {
                        word: cmd == Cmd::ExamWord,
                        seg,
                        off,
                        e: Entry::default(),
                    },
                    Cmd::Go => {
                        if e.given() {
                            self.cpu.sregs[CS] = seg;
                            self.cpu.ip = off;
                            self.cpu.halted = false;
                        }
                        if next {
                            State::GoBreak {
                                e: Entry::default(),
                            }
                        } else {
                            self.go();
                            State::Prompt
                        }
                    }
                    Cmd::InByte | Cmd::InWord if next => {
                        let word = cmd == Cmd::InWord;
                        State::Port {
                            word,
                            out: false,
                            port: off,
                            last: self.read_port(off, word),
                            e: Entry::default(),
                        }
                    }
                    Cmd::OutByte | Cmd::OutWord if next => State::Port {
                        word: cmd == Cmd::OutWord,
                        out: true,
                        port: off,
                        last: 0,
                        e: Entry::default(),
                    },
                    Cmd::Move if next => State::Move {
                        stage: 1,
                        src: (seg, off),
                        end: off,
                        e: Entry::default(),
                    },
                    _ => State::Prompt,
                }
            }
            (State::Mem { word, seg, off, e }, Key::Next | Key::Exec | Key::Minus) => {
                if e.typed && k != Key::Minus {
                    let a = phys(seg, off);
                    self.bus.poke(a, e.val as u8);
                    if word {
                        self.bus
                            .poke(phys(seg, off.wrapping_add(1)), (e.val >> 8) as u8);
                    }
                }
                let size = if word { 2 } else { 1 };
                match k {
                    Key::Exec => State::Prompt,
                    _ => State::Mem {
                        word,
                        seg,
                        off: if next {
                            off.wrapping_add(size)
                        } else {
                            off.wrapping_sub(size)
                        },
                        e: Entry::default(),
                    },
                }
            }
            (State::RegSelect, Key::Hex(n)) if n < 14 => State::Reg {
                idx: n as usize,
                e: Entry::default(),
            },
            (State::Reg { idx, e }, Key::Next | Key::Exec) => {
                if e.typed {
                    self.set_reg_value(idx, e.val);
                }
                if next && idx < 13 {
                    State::Reg {
                        idx: idx + 1,
                        e: Entry::default(),
                    }
                } else {
                    State::Prompt
                }
            }
            (State::GoBreak { e }, Key::Exec) => {
                if e.given() {
                    let a = phys(e.seg.unwrap_or(cs), e.value());
                    self.mon.breakpoint = Some((a, self.bus.peek(a)));
                    self.bus.poke(a, 0xCC);
                }
                self.go();
                State::Prompt
            }
            (State::Step { e }, Key::Next) => {
                if e.given() {
                    self.cpu.sregs[CS] = e.seg.unwrap_or(cs);
                    self.cpu.ip = e.value();
                }
                self.step_once();
                State::Step {
                    e: Entry::default(),
                }
            }
            (
                State::Port {
                    word,
                    out,
                    port,
                    last,
                    e,
                },
                Key::Next | Key::Exec,
            ) => {
                if out && e.typed {
                    use crate::cpu::Bus;
                    self.bus.output(port, e.val as u8);
                    if word {
                        self.bus.output(port.wrapping_add(1), (e.val >> 8) as u8);
                    }
                }
                if next {
                    let last = if out {
                        last
                    } else {
                        self.read_port(port, word)
                    };
                    State::Port {
                        word,
                        out,
                        port,
                        last,
                        e: Entry::default(),
                    }
                } else {
                    State::Prompt
                }
            }
            (
                State::Move {
                    stage: 1, src, e, ..
                },
                Key::Next,
            ) => State::Move {
                stage: 2,
                src,
                end: e.value(),
                e: Entry::default(),
            },
            (
                State::Move {
                    stage: 2,
                    src,
                    end,
                    e,
                },
                Key::Exec,
            ) => {
                let (dseg, mut doff) = (e.seg.unwrap_or(src.0), e.value());
                let mut off = src.1;
                loop {
                    let v = self.bus.peek(phys(src.0, off));
                    self.bus.poke(phys(dseg, doff), v);
                    if off == end {
                        break;
                    }
                    off = off.wrapping_add(1);
                    doff = doff.wrapping_add(1);
                }
                State::Prompt
            }
            (State::Step { .. } | State::Move { .. }, Key::Exec) => State::Prompt,
            (st, _) => st,
        };
        self.show();
    }

    /// Draw the monitor's state into the 8279 display RAM.
    fn show(&mut self) {
        if !self.mon.active {
            return;
        }
        let mut d = [0u8; 8];
        let cs = self.cpu.sregs[CS];
        let byte_at = |m: &Self, seg: u16, off: u16| m.bus.peek(phys(seg, off)) as u16;
        let (addr, data) = d.split_at_mut(4);
        let mut dp = None;
        match &self.mon.state {
            State::Prompt => {
                if self.mon.signon {
                    text(addr, "- 86");
                    text(data, "  10");
                    data[2] |= 0x80;
                } else {
                    text(addr, "-");
                    hex(data, self.cpu.ip);
                }
            }
            State::Addr { cmd, e } => {
                if e.typed || *cmd == Cmd::Go {
                    hex(addr, if e.typed { e.val } else { self.cpu.ip });
                }
                match cmd {
                    Cmd::Go if !e.given() => hex(&mut data[2..], byte_at(self, cs, self.cpu.ip)),
                    Cmd::Move => text(data, "Src"),
                    _ => {}
                }
                dp = Some(3);
            }
            State::Mem { word, seg, off, e } => {
                hex(addr, *off);
                let v = if e.typed {
                    e.val
                } else if *word {
                    byte_at(self, *seg, *off) | byte_at(self, *seg, off.wrapping_add(1)) << 8
                } else {
                    byte_at(self, *seg, *off)
                };
                if *word {
                    hex(data, v);
                } else {
                    hex(&mut data[2..], v);
                }
                dp = Some(7);
            }
            State::RegSelect => text(addr, "rEG"),
            State::Reg { idx, e } => {
                text(addr, REG_NAMES[*idx]);
                hex(data, if e.typed { e.val } else { self.reg_value(*idx) });
                dp = Some(7);
            }
            State::GoBreak { e } => {
                if e.typed {
                    hex(addr, e.val);
                }
                text(data, "  br");
                dp = Some(3);
            }
            State::Step { e } => {
                hex(addr, if e.typed { e.val } else { self.cpu.ip });
                if !e.given() {
                    hex(&mut data[2..], byte_at(self, cs, self.cpu.ip));
                }
                dp = Some(3);
            }
            State::Port {
                word,
                out,
                port,
                last,
                e,
            } => {
                hex(addr, *port);
                let v = if *out {
                    e.typed.then_some(e.val)
                } else {
                    Some(*last)
                };
                if let Some(v) = v {
                    if *word {
                        hex(data, v);
                    } else {
                        hex(&mut data[2..], v);
                    }
                }
                dp = Some(7);
            }
            State::Move { stage, e, .. } => {
                if e.typed {
                    hex(addr, e.val);
                }
                text(data, if *stage == 1 { "End" } else { "  to" });
                dp = Some(3);
            }
        }
        if let Some(i) = dp {
            d[i] |= 0x80;
        }
        self.bus.kbd.display[..8].copy_from_slice(&d);
    }

    /// What the monitor is doing, for the status line.
    pub fn monitor_status(&self) -> &'static str {
        match &self.mon.state {
            State::Prompt => "prompt",
            State::Addr { cmd, .. } => match cmd {
                Cmd::ExamByte => "EB: address",
                Cmd::ExamWord => "EW: address",
                Cmd::Go => "GO: start address",
                Cmd::InByte | Cmd::InWord => "input: port",
                Cmd::OutByte | Cmd::OutWord => "output: port",
                Cmd::Move => "MV: source start",
            },
            State::Mem { word: false, .. } => "EB: byte",
            State::Mem { word: true, .. } => "EW: word",
            State::RegSelect => "ER: pick a register",
            State::Reg { .. } => "ER: register",
            State::GoBreak { .. } => "GO: breakpoint",
            State::Step { .. } => "ST: single step",
            State::Port { out: false, .. } => "input: data",
            State::Port { out: true, .. } => "output: data",
            State::Move { stage: 1, .. } => "MV: source end",
            State::Move { .. } => "MV: destination",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Key::*;
    use crate::machine::ROM_BASE;

    fn keys(m: &mut Sdk86, ks: &[Key]) {
        for k in ks {
            m.key(*k);
        }
    }

    fn hexkeys(s: &str) -> Vec<Key> {
        s.chars()
            .map(|c| match c {
                ':' => Colon,
                ',' => Next,
                '.' => Exec,
                '+' => Plus,
                c => Hex(c.to_digit(16).unwrap() as u8),
            })
            .collect()
    }

    #[test]
    fn signs_on_at_reset() {
        let m = Sdk86::new(0x800);
        assert!(m.in_monitor());
        assert_eq!(m.digits()[0], glyph('-'));
        assert_eq!(m.cpu.sregs[CS], 0);
        assert_eq!(m.cpu.regs[SP], 0x800);
        // vector 3 -> FF00:0030
        assert_eq!(&m.bus.mem[12..16], &[0x30, 0x00, 0x00, 0xFF]);
    }

    #[test]
    fn examine_and_modify_bytes() {
        let mut m = Sdk86::new(0x800);
        // EB 0:200 , 12 , 34 .
        keys(&mut m, &hexkeys("00:200,12,34."));
        assert_eq!(&m.bus.mem[0x200..0x202], &[0x12, 0x34]);
        // EW 202 , ABCD .
        keys(&mut m, &hexkeys("7202,ABCD."));
        assert_eq!(&m.bus.mem[0x202..0x204], &[0xCD, 0xAB]);
        assert_eq!(m.monitor_status(), "prompt");
    }

    #[test]
    fn registers_go_and_breakpoint() {
        let mut m = Sdk86::new(0x800);
        // 0100: MOV AX,1234h; INC AX; INT 3
        m.bus.mem[0x100..0x106].copy_from_slice(&[0xB8, 0x34, 0x12, 0x40, 0xCC, 0x90]);
        // ER BX = 55AA
        keys(&mut m, &[Hex(1), Hex(1)]);
        keys(&mut m, &hexkeys("55AA."));
        assert_eq!(m.cpu.regs[BX], 0x55AA);
        // GO 100, breakpoint at 103 .
        keys(&mut m, &hexkeys("2100,103."));
        assert!(!m.in_monitor());
        m.run(1000);
        assert!(m.in_monitor());
        assert_eq!(m.cpu.ip, 0x103);
        assert_eq!(m.cpu.regs[AX], 0x1234);
        assert_eq!(m.bus.mem[0x103], 0x40, "breakpoint removed");
        // GO again from 103 to the INT 3.
        keys(&mut m, &[Hex(2), Exec]);
        m.run(1000);
        assert!(m.in_monitor());
        assert_eq!((m.cpu.regs[AX], m.cpu.ip), (0x1235, 0x105));
        assert!(m.message.as_deref().unwrap().starts_with("INT 3"));
    }

    #[test]
    fn single_step_and_reg_key() {
        let mut m = Sdk86::new(0x800);
        m.bus.mem[0x100..0x104].copy_from_slice(&[0x40, 0x40, 0xCC, 0x90]);
        // ST 100 , , ,
        keys(&mut m, &hexkeys("3100,,,"));
        assert_eq!(m.cpu.regs[AX], 2);
        assert_eq!(m.cpu.ip, 0x103, "INT 3 is stepped over");
        keys(&mut m, &[Exec]);
        // EB REG AX(=2) + 1FE , -> address 0200
        keys(&mut m, &[Hex(0), Reg, Hex(0), Plus]);
        keys(&mut m, &hexkeys("1FE,77."));
        assert_eq!(m.bus.mem[0x200], 0x77);
    }

    #[test]
    fn intr_key_stops_a_program() {
        let mut m = Sdk86::new(0x800);
        m.bus.mem[0x100..0x102].copy_from_slice(&[0xEB, 0xFE]); // JMP $
        keys(&mut m, &hexkeys("2100."));
        m.run(10_000);
        assert!(!m.in_monitor());
        m.key(Intr);
        m.run(100);
        assert!(m.in_monitor());
        assert_eq!(m.cpu.ip, 0x100);
    }

    #[test]
    fn ports_and_move() {
        let mut m = Sdk86::new(0x800);
        // OB FFF8 , 5A .
        keys(&mut m, &hexkeys("5FFF8,5A."));
        assert_eq!(m.bus.ppi[0], 0x5A);
        // IB FFF8 , shows 5A
        keys(&mut m, &hexkeys("4FFF8,"));
        assert_eq!(&m.digits()[6..8], &[glyph('5'), glyph('A') | 0x80]);
        keys(&mut m, &[Exec]);
        // MV 300 , 302 , 400 .
        m.bus.mem[0x300..0x303].copy_from_slice(b"abc");
        keys(&mut m, &hexkeys("6300,302,400."));
        assert_eq!(&m.bus.mem[0x400..0x403], b"abc");
    }

    #[test]
    fn keys_go_to_the_8279_while_running() {
        let mut m = Sdk86::new(0x800);
        m.bus.mem[0x100..0x102].copy_from_slice(&[0xEB, 0xFE]);
        keys(&mut m, &hexkeys("2100."));
        m.key(Hex(7));
        m.key(Exec);
        assert_eq!(m.bus.kbd.fifo, [0x07, 0x10]);
    }

    #[test]
    fn unknown_rom_call_returns_to_monitor() {
        let mut m = Sdk86::new(0x800);
        // JMP FE00:0000
        m.bus.mem[0x100..0x105].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xFE]);
        keys(&mut m, &hexkeys("2100."));
        m.run(100);
        assert!(m.in_monitor());
        assert!(m.message.is_some());
        assert!(ROM_BASE <= m.cpu.pc());
    }
}
