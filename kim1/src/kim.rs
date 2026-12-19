//! The KIM-1 machine: memory map, 6530 RRIOTs, keypad matrix, LED display,
//! and either the original monitor ROM or a built-in (high level) monitor.
//!
//! Memory map (only A0-A12 are decoded, so the 8K repeats through 64K):
//!   $0000-$03FF  1K RAM
//!   $0400-$13FF  optional expansion RAM (K1-K4)
//!   $1700-$173F  6530-003 I/O + timer (user ports)
//!   $1740-$177F  6530-002 I/O + timer (keypad / display / TTY)
//!   $1780-$17FF  6530 RAM (128 bytes)
//!   $1800-$1BFF  6530-003 ROM (cassette)
//!   $1C00-$1FFF  6530-002 ROM (monitor, vectors at $1FFA)

use crate::cpu::{Bus, Cpu};
use crate::riot::Riot;
use std::collections::VecDeque;

/// Key codes as returned by the monitor's GETKEY routine.
pub const KEY_AD: u8 = 0x10;
pub const KEY_DA: u8 = 0x11;
pub const KEY_PLUS: u8 = 0x12;
pub const KEY_GO: u8 = 0x13;
pub const KEY_PC: u8 = 0x14;
pub const NO_KEY: u8 = 0x15;

/// Minimum time a key is held, so even a quick mouse click is seen
/// by the monitor's debounce logic (in CPU cycles = microseconds).
const MIN_KEY_HOLD: u64 = 60_000;

/// Standard 7-segment hex font (bit 0 = segment a ... bit 6 = segment g).
pub const SEGMENT_FONT: [u8; 16] = [
    0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F, 0x77, 0x7C, 0x39, 0x5E, 0x79, 0x71,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Keypad matrix key, code 0..=0x14 (0-F, AD, DA, +, GO, PC).
    Pad(u8),
    /// ST: wired to the NMI line.
    Stop,
    /// RS: wired to the RESET line.
    Reset,
}

/// Which port A bit a keypad column drives. Within each row the lowest key
/// code is on PA6 and the highest on PA0 (the monitor shifts left to find it).
fn key_bit(code: u8) -> u8 {
    1 << (6 - (code % 7))
}

/// Accumulates how long each segment of each digit was lit, so a
/// multiplexed display can be rendered with realistic brightness.
#[derive(Clone, Debug, Default)]
pub struct Display {
    cur_digit: Option<usize>,
    cur_segs: u8,
    since: u64,
    acc: [[u64; 7]; 6],
    frame_start: u64,
}

impl Display {
    fn set(&mut self, now: u64, digit: Option<usize>, segs: u8) {
        self.flush(now);
        self.cur_digit = digit;
        self.cur_segs = segs;
    }

    fn flush(&mut self, now: u64) {
        if let Some(d) = self.cur_digit {
            let dt = now.saturating_sub(self.since);
            for s in 0..7 {
                if self.cur_segs & (1 << s) != 0 {
                    self.acc[d][s] += dt;
                }
            }
        }
        self.since = now;
    }

    /// Credit `cycles` of on-time to a digit (used by the built-in monitor).
    fn add(&mut self, digit: usize, segs: u8, cycles: u64) {
        for s in 0..7 {
            if segs & (1 << s) != 0 {
                self.acc[digit][s] += cycles;
            }
        }
    }

    /// Finish a frame and return per-segment brightness 0.0..=1.0.
    fn end_frame(&mut self, now: u64) -> [[f32; 7]; 6] {
        self.flush(now);
        let span = now.saturating_sub(self.frame_start).max(1) as f32;
        let mut out = [[0.0; 7]; 6];
        for d in 0..6 {
            for s in 0..7 {
                // A digit scanned 1/6 of the time counts as fully bright.
                let duty = (self.acc[d][s] as f32 / span * 6.0).min(1.0);
                out[d][s] = if duty < 0.05 { 0.0 } else { 0.35 + 0.65 * duty };
                self.acc[d][s] = 0;
            }
        }
        self.frame_start = now;
        out
    }
}

pub struct KimBus {
    pub mem: Vec<u8>,
    pub riot002: Riot,
    pub riot003: Riot,
    pub keys: [bool; 21],
    pub display: Display,
    pub expanded_ram: bool,
    now: u64,
}

impl KimBus {
    fn new() -> Self {
        KimBus {
            mem: vec![0; 0x2000],
            riot002: Riot::default(),
            riot003: Riot::default(),
            keys: [false; 21],
            display: Display::default(),
            expanded_ram: false,
            now: 0,
        }
    }

    /// 74145 decoder output selected by PB1-PB4 of the 6530-002.
    fn decoder(&self) -> u8 {
        (self.riot002.pb_pins(0xFF) >> 1) & 0x0F
    }

    /// External levels on the 6530-002 port A pins.
    fn pa002_input(&self) -> u8 {
        let row = self.decoder();
        let mut v = 0xFF; // PA7 = TTY in (idle mark), PA0 high on row 3 = keypad mode
        if row <= 2 {
            for col in 0..7 {
                let code = row * 7 + col;
                if self.keys[code as usize] {
                    v &= !key_bit(code);
                }
            }
        }
        v
    }

    fn update_display(&mut self) {
        let dec = self.decoder();
        let digit = if (4..=9).contains(&dec) {
            Some((dec - 4) as usize)
        } else {
            None
        };
        let segs = self.riot002.pa & self.riot002.padd & 0x7F;
        self.display.set(self.now, digit, segs);
    }

    pub fn tick(&mut self, cycles: u32) {
        self.riot002.tick(cycles);
        self.riot003.tick(cycles);
    }

    /// Only the 6530-003 timer interrupt is wired to IRQ (the usual jumper).
    pub fn irq(&self) -> bool {
        self.riot003.irq()
    }

    pub fn peek(&self, addr: u16) -> u8 {
        self.mem[(addr & 0x1FFF) as usize]
    }

    /// Write straight into RAM or ROM (used by loaders and the monitor).
    pub fn poke(&mut self, addr: u16, value: u8) {
        self.mem[(addr & 0x1FFF) as usize] = value;
    }

    pub fn is_ram(&self, a: u16) -> bool {
        a < 0x0400 || (0x1780..0x1800).contains(&a) || (self.expanded_ram && a < 0x1400)
    }

    pub fn any_key(&self) -> u8 {
        // Mimics AK: column bits of every pressed key, any row.
        let mut v = 0;
        for code in 0..21u8 {
            if self.keys[code as usize] {
                v |= key_bit(code);
            }
        }
        v
    }

    pub fn current_key(&self) -> u8 {
        (0..21u8).find(|&c| self.keys[c as usize]).unwrap_or(NO_KEY)
    }
}

impl Bus for KimBus {
    fn read(&mut self, addr: u16) -> u8 {
        let a = addr & 0x1FFF;
        match a {
            0x1700..=0x173F => self.riot003.read(a, 0xFF, 0xFF),
            0x1740..=0x177F => {
                let pa_in = self.pa002_input();
                self.riot002.read(a, pa_in, 0xFF)
            }
            0x1800..=0x1FFF => self.mem[a as usize],
            _ if self.is_ram(a) => self.mem[a as usize],
            _ => (a >> 8) as u8, // open bus
        }
    }

    fn write(&mut self, addr: u16, value: u8) {
        let a = addr & 0x1FFF;
        match a {
            0x1700..=0x173F => self.riot003.write(a, value),
            0x1740..=0x177F => {
                self.riot002.write(a, value);
                if a & 0x04 == 0 {
                    self.update_display();
                }
            }
            _ if self.is_ram(a) => self.mem[a as usize] = value,
            _ => {}
        }
    }
}

// Zero page locations used by the monitor.
pub const PCL: u16 = 0xEF;
pub const PCH: u16 = 0xF0;
pub const PREG: u16 = 0xF1;
pub const SPUSER: u16 = 0xF2;
pub const ACC: u16 = 0xF3;
pub const YREG: u16 = 0xF4;
pub const XREG: u16 = 0xF5;
pub const INH: u16 = 0xF9;
pub const POINTL: u16 = 0xFA;
pub const POINTH: u16 = 0xFB;

// Monitor entry points supported by the built-in monitor.
const SAVE: u16 = 0x1C00;
const NMI_STUB: u16 = 0x1C1C;
const IRQ_STUB: u16 = 0x1C1F;
const RESET: u16 = 0x1C22;
const START: u16 = 0x1C4F;
const PRTPNT: u16 = 0x1E1E;
const CRLF: u16 = 0x1E2F;
const PRTBYT: u16 = 0x1E3B;
const GETCH: u16 = 0x1E5A;
const OUTSP: u16 = 0x1E9E;
const OUTCH: u16 = 0x1EA0;
const AK: u16 = 0x1EFE;
const SCAND: u16 = 0x1F19;
const SCANDS: u16 = 0x1F1F;
const KEYIN: u16 = 0x1F40;
const GETKEY: u16 = 0x1F6A;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryMode {
    Address,
    Data,
}

/// State of the built-in monitor used when no ROM image is available.
#[derive(Debug)]
struct Hle {
    /// True while the monitor owns the machine (CPU not running user code).
    active: bool,
    mode: EntryMode,
}

pub struct Kim {
    pub cpu: Cpu,
    pub bus: KimBus,
    hle: Option<Hle>,
    pub sst: bool,
    release_at: [Option<u64>; 21],
    pressed_at: [u64; 21],
    /// Characters printed via the TTY routines (built-in monitor only).
    pub tty_out: String,
    pub tty_in: VecDeque<u8>,
    /// A note for the user (e.g. unsupported ROM call).
    pub message: Option<String>,
}

impl Kim {
    /// `rom`: contents of $1800-$1FFF (2K) for the original monitor, or
    /// `None` to use the built-in monitor.
    pub fn new(rom: Option<Vec<u8>>, expanded_ram: bool) -> Self {
        let mut bus = KimBus::new();
        bus.expanded_ram = expanded_ram;
        let hle = match rom {
            Some(rom) => {
                let n = rom.len().min(0x800);
                bus.mem[0x1800..0x1800 + n].copy_from_slice(&rom[..n]);
                None
            }
            None => {
                Self::install_stubs(&mut bus);
                Some(Hle {
                    active: false, // the reset vector enters the monitor
                    mode: EntryMode::Address,
                })
            }
        };
        // Point NMI (ST key) and IRQ (BRK) at the monitor, as every KIM
        // owner does first thing after power-on.
        for (a, v) in [
            (0x17FA, 0x00),
            (0x17FB, 0x1C),
            (0x17FE, 0x00),
            (0x17FF, 0x1C),
        ] {
            bus.mem[a] = v;
        }
        let mut kim = Kim {
            cpu: Cpu::new(),
            bus,
            hle,
            sst: false,
            release_at: [None; 21],
            pressed_at: [0; 21],
            tty_out: String::new(),
            tty_in: VecDeque::new(),
            message: None,
        };
        kim.bus.poke(POINTH, 0x02);
        kim.bus.poke(POINTL, 0x00);
        kim.reset();
        kim.run(100); // let the reset code settle
        kim
    }

    /// The parts of the monitor ROM the built-in monitor still executes:
    /// the NMI/IRQ indirect jumps and the hardware vectors.
    fn install_stubs(bus: &mut KimBus) {
        bus.mem[0x1800..0x2000].fill(0x00);
        let stub = |bus: &mut KimBus, at: usize, bytes: &[u8]| {
            bus.mem[at..at + bytes.len()].copy_from_slice(bytes);
        };
        stub(bus, NMI_STUB as usize, &[0x6C, 0xFA, 0x17]); // JMP ($17FA)
        stub(bus, IRQ_STUB as usize, &[0x6C, 0xFE, 0x17]); // JMP ($17FE)
        stub(bus, 0x1FFA, &[0x1C, 0x1C, 0x22, 0x1C, 0x1F, 0x1C]);
    }

    pub fn uses_rom(&self) -> bool {
        self.hle.is_none()
    }

    pub fn in_monitor(&self) -> bool {
        match &self.hle {
            Some(h) => h.active,
            None => (self.cpu.pc & 0x1FFF) >= 0x1800,
        }
    }

    pub fn entry_mode(&self) -> Option<EntryMode> {
        self.hle.as_ref().map(|h| h.mode)
    }

    pub fn reset(&mut self) {
        self.cpu.reset(&mut self.bus);
    }

    pub fn point(&self) -> u16 {
        self.bus.peek(POINTL) as u16 | ((self.bus.peek(POINTH) as u16) << 8)
    }

    pub fn set_point(&mut self, a: u16) {
        self.bus.poke(POINTL, a as u8);
        self.bus.poke(POINTH, (a >> 8) as u8);
    }

    pub fn key_down(&mut self, key: Key) {
        match key {
            Key::Stop => self.cpu.nmi(),
            Key::Reset => {
                self.message = None;
                self.reset();
            }
            Key::Pad(code) => {
                let i = code as usize;
                if i < 21 && !self.bus.keys[i] {
                    self.bus.keys[i] = true;
                    self.pressed_at[i] = self.cpu.cycles;
                    self.release_at[i] = None;
                    if self.hle.as_ref().is_some_and(|h| h.active) {
                        self.hle_key(code);
                    }
                }
            }
        }
    }

    pub fn key_up(&mut self, key: Key) {
        if let Key::Pad(code) = key {
            let i = code as usize;
            if i < 21 && self.bus.keys[i] {
                self.release_at[i] = Some(self.pressed_at[i] + MIN_KEY_HOLD);
            }
        }
    }

    fn process_releases(&mut self) {
        let now = self.cpu.cycles;
        for i in 0..21 {
            if let Some(t) = self.release_at[i]
                && now >= t
            {
                self.bus.keys[i] = false;
                self.release_at[i] = None;
            }
        }
    }

    /// Run for (at least) `budget` CPU cycles.
    pub fn run(&mut self, budget: u64) {
        let target = self.cpu.cycles + budget;
        while self.cpu.cycles < target {
            self.process_releases();
            if self.hle.as_ref().is_some_and(|h| h.active) {
                // The built-in monitor is idle: just let time pass.
                self.cpu.clear_nmi();
                let n = (target - self.cpu.cycles).min(1000);
                self.cpu.cycles += n;
                self.bus.tick(n as u32);
                continue;
            }
            let pc = self.cpu.pc & 0x1FFF;
            if self.hle.is_some() && pc >= 0x1800 && pc != NMI_STUB && pc != IRQ_STUB {
                self.hle_trap(pc);
                continue;
            }
            let user_code = pc < 0x1C00 && !self.cpu.interrupt_pending();
            self.bus.now = self.cpu.cycles;
            let c = self.cpu.step(&mut self.bus);
            self.bus.tick(c);
            self.cpu.irq_line = self.bus.irq();
            if self.sst && user_code && !self.cpu.jammed {
                self.cpu.nmi();
            }
            if self.cpu.jammed {
                self.message = Some(format!("CPU jammed at ${:04X} (press RS)", self.cpu.pc));
                self.cpu.cycles = target;
            }
        }
        self.process_releases();
    }

    /// Per-segment brightness for the six digits since the last call.
    pub fn display_frame(&mut self) -> [[f32; 7]; 6] {
        let now = self.cpu.cycles;
        let mut frame = self.bus.display.end_frame(now);
        if self.hle.as_ref().is_some_and(|h| h.active) {
            let digits = self.monitor_digits();
            for (d, segs) in digits.iter().enumerate() {
                for s in 0..7 {
                    frame[d][s] = if segs & (1 << s) != 0 { 1.0 } else { 0.0 };
                }
            }
        }
        frame
    }

    fn monitor_digits(&self) -> [u8; 6] {
        let p = self.point();
        let data = self.bus.peek(p);
        let nib = |v: u8| SEGMENT_FONT[(v & 0x0F) as usize];
        [
            nib((p >> 12) as u8),
            nib((p >> 8) as u8),
            nib((p >> 4) as u8),
            nib(p as u8),
            nib(data >> 4),
            nib(data),
        ]
    }

    // ---------------------------------------------------------------
    // Built-in monitor
    // ---------------------------------------------------------------

    fn hle_key(&mut self, code: u8) {
        let Some(mode) = self.entry_mode() else {
            return;
        };
        let p = self.point();
        match code {
            0x00..=0x0F => match mode {
                EntryMode::Address => self.set_point((p << 4) | code as u16),
                EntryMode::Data => {
                    let v = (self.bus.peek(p) << 4) | code;
                    self.bus.write(p, v);
                }
            },
            KEY_AD | KEY_DA => {
                if let Some(h) = self.hle.as_mut() {
                    h.mode = if code == KEY_AD {
                        EntryMode::Address
                    } else {
                        EntryMode::Data
                    };
                }
            }
            KEY_PLUS => self.set_point(p.wrapping_add(1)),
            KEY_PC => {
                let pc = self.bus.peek(PCL) as u16 | ((self.bus.peek(PCH) as u16) << 8);
                self.set_point(pc);
            }
            KEY_GO => self.hle_go(),
            _ => {}
        }
    }

    fn hle_go(&mut self) {
        self.message = None;
        let b = &self.bus;
        self.cpu.sp = b.peek(SPUSER);
        self.cpu.a = b.peek(ACC);
        self.cpu.x = b.peek(XREG);
        self.cpu.y = b.peek(YREG);
        self.cpu.p = b.peek(PREG) | crate::cpu::FLAG_U;
        self.cpu.pc = self.point();
        if let Some(h) = self.hle.as_mut() {
            h.active = false;
        }
    }

    fn enter_monitor(&mut self) {
        if let Some(h) = self.hle.as_mut() {
            h.active = true;
            h.mode = EntryMode::Address;
        }
    }

    fn rts_with_a(&mut self, a: u8, cycles: u64) {
        self.cpu.a = a;
        self.cpu.set_flags_from(a);
        self.cpu.do_rts(&mut self.bus);
        self.spend(cycles);
    }

    fn spend(&mut self, cycles: u64) {
        self.cpu.cycles += cycles;
        self.bus.tick(cycles as u32);
        self.cpu.irq_line = self.bus.irq();
    }

    fn tty_print(&mut self, s: &str) {
        self.tty_out.push_str(s);
        // 300 baud-ish pacing keeps programs from flooding the window.
        self.spend(1000 * s.len() as u64);
    }

    fn scan_display(&mut self) {
        let b = [
            self.bus.peek(POINTH),
            self.bus.peek(POINTL),
            self.bus.peek(INH),
        ];
        // One pass of the real SCANDS takes ~4 ms, each digit lit ~640 us.
        for (i, v) in b.iter().enumerate() {
            self.bus
                .display
                .add(i * 2, SEGMENT_FONT[(v >> 4) as usize], 640);
            self.bus
                .display
                .add(i * 2 + 1, SEGMENT_FONT[(v & 0x0F) as usize], 640);
        }
    }

    fn hle_trap(&mut self, pc: u16) {
        match pc {
            SAVE => {
                // Entered from the NMI/IRQ stubs with P, PCL, PCH on the stack.
                let a = self.cpu.a;
                self.bus.poke(ACC, a);
                let p = self.cpu.pull(&mut self.bus);
                self.bus.poke(PREG, p);
                let lo = self.cpu.pull(&mut self.bus);
                let hi = self.cpu.pull(&mut self.bus);
                self.bus.poke(PCL, lo);
                self.bus.poke(PCH, hi);
                self.bus.poke(POINTL, lo);
                self.bus.poke(POINTH, hi);
                self.bus.poke(YREG, self.cpu.y);
                self.bus.poke(XREG, self.cpu.x);
                self.bus.poke(SPUSER, self.cpu.sp);
                self.enter_monitor();
            }
            RESET => {
                // INITS: keypad port as input, PB0-PB5 outputs, decoder idle.
                self.bus.riot002.padd = 0x00;
                self.bus.riot002.pbdd = 0x3F;
                self.bus.riot002.pb = 0x07;
                self.cpu.sp = 0xFF;
                self.bus.poke(SPUSER, 0xFF);
                self.enter_monitor();
            }
            START => self.enter_monitor(),
            SCAND | SCANDS => {
                if pc == SCAND {
                    let v = self.bus.peek(self.point());
                    self.bus.poke(INH, v);
                }
                self.scan_display();
                let k = self.bus.any_key();
                self.rts_with_a(k, 4000);
            }
            AK | KEYIN => {
                let k = self.bus.any_key();
                self.rts_with_a(k, 60);
            }
            GETKEY => {
                let k = self.bus.current_key();
                self.rts_with_a(k, 200);
            }
            OUTCH => {
                let c = (self.cpu.a & 0x7F) as char;
                self.tty_print(&c.to_string());
                self.cpu.y = 0xFF;
                self.cpu.do_rts(&mut self.bus);
            }
            OUTSP => {
                self.tty_print(" ");
                self.cpu.do_rts(&mut self.bus);
            }
            CRLF => {
                self.tty_print("\n");
                self.cpu.do_rts(&mut self.bus);
            }
            PRTBYT => {
                let s = format!("{:02X}", self.cpu.a);
                self.tty_print(&s);
                self.cpu.do_rts(&mut self.bus);
            }
            PRTPNT => {
                let s = format!("{:04X}", self.point());
                self.tty_print(&s);
                self.cpu.do_rts(&mut self.bus);
            }
            GETCH => match self.tty_in.pop_front() {
                Some(c) => {
                    // The real GETCH echoes the character it receives.
                    let c = c & 0x7F;
                    self.tty_print(&(c as char).to_string());
                    self.cpu.y = 0xFF;
                    self.rts_with_a(c, 0);
                }
                None => self.spend(1000), // keep waiting for a character
            },
            _ => {
                self.message = Some(format!(
                    "ROM routine ${pc:04X} needs the original monitor ROM"
                ));
                // Report where the program called from, then stop.
                self.bus.poke(PCL, self.cpu.pc as u8);
                self.bus.poke(PCH, (self.cpu.pc >> 8) as u8);
                self.set_point(self.cpu.pc);
                self.enter_monitor();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(kim: &mut Kim, at: u16, bytes: &[u8]) {
        for (i, b) in bytes.iter().enumerate() {
            kim.bus.poke(at + i as u16, *b);
        }
    }

    fn press(kim: &mut Kim, code: u8) {
        kim.key_down(Key::Pad(code));
        kim.key_up(Key::Pad(code));
        kim.run(100_000);
    }

    #[test]
    fn keypad_entry() {
        let mut kim = Kim::new(None, false);
        kim.run(1000);
        assert!(kim.in_monitor());
        for k in [KEY_AD, 0, 3, 0, 0, KEY_DA, 0xA, 9, KEY_PLUS, 4, 2] {
            press(&mut kim, k);
        }
        assert_eq!(kim.bus.peek(0x0300), 0xA9);
        assert_eq!(kim.bus.peek(0x0301), 0x42);
        assert_eq!(kim.point(), 0x0301);
        let f = kim.display_frame();
        // Rightmost digit shows "2": segments a, b, d, e, g.
        assert_eq!(
            f[5].map(|b| b > 0.5),
            [true, true, false, true, true, false, true]
        );
    }

    #[test]
    fn go_runs_until_brk() {
        let mut kim = Kim::new(None, false);
        // LDA #$42; STA $10; BRK
        load(&mut kim, 0x0200, &[0xA9, 0x42, 0x85, 0x10, 0x00, 0x00]);
        kim.set_point(0x0200);
        press(&mut kim, KEY_GO);
        assert!(kim.in_monitor());
        assert_eq!(kim.bus.peek(0x10), 0x42);
        assert_eq!(kim.bus.peek(ACC), 0x42);
        assert_eq!(kim.point(), 0x0206); // BRK pushes its address + 2
    }

    #[test]
    fn stop_key_returns_to_monitor() {
        let mut kim = Kim::new(None, false);
        load(&mut kim, 0x0200, &[0x4C, 0x00, 0x02]); // JMP $0200
        kim.set_point(0x0200);
        press(&mut kim, KEY_GO);
        assert!(!kim.in_monitor());
        kim.key_down(Key::Stop);
        kim.run(1000);
        assert!(kim.in_monitor());
        assert_eq!(kim.point(), 0x0200);
    }

    #[test]
    fn single_step() {
        let mut kim = Kim::new(None, false);
        load(&mut kim, 0x0200, &[0xE8, 0xE8, 0xE8]); // INX x3
        kim.set_point(0x0200);
        kim.sst = true;
        press(&mut kim, KEY_GO);
        assert_eq!(kim.point(), 0x0201);
        press(&mut kim, KEY_GO);
        assert_eq!(kim.point(), 0x0202);
        assert_eq!(kim.bus.peek(XREG), 2);
    }

    #[test]
    fn port_driven_display() {
        let mut kim = Kim::new(None, false);
        // Light digit 0 with "1" forever: LDA #$7F STA PADD; LDA #$06 STA SAD;
        // LDA #$09 STA SBD; JMP *
        load(
            &mut kim,
            0x0200,
            &[
                0xA9, 0x7F, 0x8D, 0x41, 0x17, 0xA9, 0x06, 0x8D, 0x40, 0x17, 0xA9, 0x09, 0x8D, 0x42,
                0x17, 0x4C, 0x0F, 0x02,
            ],
        );
        kim.set_point(0x0200);
        press(&mut kim, KEY_GO);
        kim.display_frame();
        kim.run(16_000);
        let f = kim.display_frame();
        assert!(f[0][1] > 0.9 && f[0][2] > 0.9);
        assert_eq!(f[0][0], 0.0);
        assert_eq!(f[1][1], 0.0);
    }
}
