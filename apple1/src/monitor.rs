//! The built-in monitor, standing in for the 256-byte Woz Monitor PROM
//! (not included). It takes the same commands and prints the same way:
//!
//!   0200            examine a location        -> `0200: A9`
//!   0200.020F       examine a range, 8 a line
//!   0200: A9 00     store bytes from 0200
//!   0200R           run from 0200 (R alone runs from the last address)
//!
//! Several commands can share a line (`0200.0207 0300`). `_` rubs out the
//! last character and ESC cancels the line.
//!
//! The command loop is written in Rust and runs whenever the PC is in
//! $FF00-$FFDB. The routines programs call are real 6502 code at the usual
//! addresses: PRBYTE ($FFDC), PRHEX ($FFE5) and ECHO ($FFEF). Programs
//! return with `JMP $FF1F` (GETLINE) or `JMP $FF00` (RESET).

use crate::machine::{Apple1, AppleBus};
use std::collections::VecDeque;

pub const RESET: u16 = 0xFF00;
pub const ESCAPE: u16 = 0xFF1A;
pub const GETLINE: u16 = 0xFF1F;
pub const PRBYTE: u16 = 0xFFDC;
pub const PRHEX: u16 = 0xFFE5;
pub const ECHO: u16 = 0xFFEF;
/// Where the PC rests while the monitor waits for a line.
const IDLE: u16 = 0xFF29;
/// Emulated cycles each pass of the monitor takes.
const PASS_CYCLES: u64 = 40;

const CR: u8 = 0x0D;
const ESC: u8 = 0x1B;

/// True for addresses the Rust command loop handles.
pub fn owns(pc: u16) -> bool {
    (RESET..PRBYTE).contains(&pc)
}

/// The PROM image: the output routines and the vectors (NMI $0F00,
/// RESET $FF00, IRQ $0000, as on the Apple-1). The command loop area is
/// empty, since it never runs as 6502 code.
pub fn rom_image() -> [u8; 256] {
    let mut r = [0u8; 256];
    let code: [(u16, &[u8]); 3] = [
        // PRBYTE: PHA, LSR x4, JSR PRHEX, PLA, then fall into PRHEX
        (
            PRBYTE,
            &[0x48, 0x4A, 0x4A, 0x4A, 0x4A, 0x20, 0xE5, 0xFF, 0x68],
        ),
        // PRHEX: AND #$0F, ORA #$B0, CMP #$BA, BCC ECHO, ADC #$06
        (
            PRHEX,
            &[0x29, 0x0F, 0x09, 0xB0, 0xC9, 0xBA, 0x90, 0x02, 0x69, 0x06],
        ),
        // ECHO: BIT DSP, BMI ECHO, STA DSP, RTS
        (
            ECHO,
            &[0x2C, 0x12, 0xD0, 0x30, 0xFB, 0x8D, 0x12, 0xD0, 0x60],
        ),
    ];
    for (at, bytes) in code {
        let i = (at & 0xFF) as usize;
        r[i..i + bytes.len()].copy_from_slice(bytes);
    }
    r[0xFA..].copy_from_slice(&[0x00, 0x0F, 0x00, 0xFF, 0x00, 0x00]);
    r
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Examine,
    Block,
    Store,
}

#[derive(Default)]
pub struct Monitor {
    pub active: bool,
    line: Vec<u8>,
    out: VecDeque<u8>,
    /// The examine address (`R` runs from here).
    pub xam: u16,
    /// Where the next stored byte goes.
    st: u16,
    run_at: Option<u16>,
}

impl Monitor {
    fn print(&mut self, s: &str) {
        self.out.extend(s.bytes());
    }

    /// Run a finished line.
    fn execute(&mut self, bus: &mut AppleBus, line: &[u8]) {
        let mut mode = Mode::Examine;
        let mut i = 0;
        while i < line.len() {
            let c = line[i];
            match c {
                // spaces, commas and the like separate items
                _ if c < b'.' => i += 1,
                b'.' => {
                    mode = Mode::Block;
                    i += 1;
                }
                b':' => {
                    mode = Mode::Store;
                    i += 1;
                }
                b'R' => {
                    self.run_at = Some(self.xam);
                    return;
                }
                _ => {
                    let mut value: u16 = 0;
                    let mut digits = 0;
                    while let Some(d) = line.get(i).and_then(|&c| (c as char).to_digit(16)) {
                        value = value << 4 | d as u16;
                        digits += 1;
                        i += 1;
                    }
                    if digits == 0 {
                        self.print("\\\r");
                        return;
                    }
                    match mode {
                        Mode::Store => {
                            bus.poke(self.st, value as u8);
                            self.st = self.st.wrapping_add(1);
                        }
                        Mode::Examine => {
                            self.st = value;
                            self.xam = value;
                            self.print(&format!("\r{:04X}: {:02X}", value, bus.peek(value)));
                            mode = Mode::Examine;
                        }
                        Mode::Block => {
                            while self.xam < value {
                                self.xam += 1;
                                if self.xam & 7 == 0 {
                                    self.print(&format!("\r{:04X}:", self.xam));
                                }
                                self.print(&format!(" {:02X}", bus.peek(self.xam)));
                            }
                            mode = Mode::Examine;
                        }
                    }
                }
            }
        }
        self.out.push_back(CR);
    }
}

impl Apple1 {
    /// One pass of the built-in monitor: send output, then take a key.
    pub(crate) fn monitor_step(&mut self) {
        let Apple1 {
            cpu,
            bus,
            mon,
            message,
        } = self;
        let mon = mon.as_mut().expect("built-in monitor");
        cpu.cycles += PASS_CYCLES;
        if !mon.active || cpu.pc != IDLE {
            // entered from a reset or a jump
            mon.active = true;
            mon.line.clear();
            mon.run_at = None;
            match cpu.pc {
                RESET => {
                    // what the PROM's start does: set up the PIA
                    bus.pia.ddrb = 0x7F;
                    bus.pia.kbdcr = 0x27;
                    bus.pia.dspcr = 0x27;
                    cpu.p &= !(retro_common::mos6502::FLAG_D);
                    mon.print("\\\r");
                }
                ESCAPE => mon.print("\\\r"),
                GETLINE => mon.out.push_back(CR),
                pc => {
                    *message = Some(format!("jumped into the monitor at {pc:04X}"));
                    mon.print("\\\r");
                }
            }
            cpu.pc = IDLE;
            return;
        }
        if let Some(&c) = mon.out.front() {
            if !bus.pia.busy {
                bus.send(c | 0x80);
                mon.out.pop_front();
            }
            return;
        }
        if let Some(a) = mon.run_at.take() {
            mon.active = false;
            *message = None;
            cpu.pc = a;
            return;
        }
        let Some(k) = bus.take_key() else { return };
        let c = k & 0x7F;
        mon.out.push_back(c); // every key is echoed
        match c {
            CR => {
                let line = std::mem::take(&mut mon.line);
                mon.execute(bus, &line);
            }
            b'_' => {
                if mon.line.pop().is_none() {
                    mon.out.push_back(CR);
                }
            }
            ESC => {
                mon.line.clear();
                mon.print("\\\r");
            }
            _ => {
                mon.line.push(c);
                if mon.line.len() > 127 {
                    mon.line.clear();
                    mon.print("\\\r");
                }
            }
        }
    }

    /// What the built-in monitor is doing, for the status line.
    pub fn monitor_status(&self) -> &'static str {
        match &self.mon {
            Some(m) if m.run_at.is_some() => "starting the program",
            Some(m) if !m.out.is_empty() => "printing",
            Some(m) if !m.line.is_empty() => "reading a line",
            _ => "ready",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boot() -> Apple1 {
        let mut m = Apple1::new(4, None);
        m.run(200_000);
        m
    }

    fn enter(m: &mut Apple1, s: &str) {
        for b in s.bytes() {
            m.type_key(b);
        }
        // long enough for the echo and the output at 60 characters/s
        m.run(((s.len() as u64 + 120) * 2) * crate::machine::CHAR_CYCLES);
    }

    #[test]
    fn signs_on_with_a_backslash() {
        let m = boot();
        assert_eq!(m.bus.screen.text(), "\\");
        assert!(m.in_monitor());
    }

    #[test]
    fn store_and_examine() {
        let mut m = boot();
        enter(&mut m, "300: A9 01 02 03 04 05 06 07 08 09\r");
        assert_eq!(m.bus.peek(0x300), 0xA9);
        assert_eq!(m.bus.peek(0x309), 0x09);
        enter(&mut m, "300.309\r");
        enter(&mut m, "302\r");
        assert_eq!(
            m.bus.screen.text(),
            "\\\n300: A9 01 02 03 04 05 06 07 08 09\n\n0300: 00\n300.309\n\n\
             0300: A9 01 02 03 04 05 06 07\n0308: 08 09\n302\n\n0302: 02"
        );
    }

    #[test]
    fn rubout_escape_and_bad_input() {
        let mut m = boot();
        enter(&mut m, "3O_00\r");
        assert!(m.bus.screen.text().ends_with("3O_00\n\n0300: 00"));
        enter(&mut m, "12\x1b");
        assert!(m.bus.screen.text().ends_with("12\\"));
        enter(&mut m, "XYZ\r");
        assert!(m.bus.screen.text().ends_with("XYZ\n\\"));
    }

    #[test]
    fn runs_a_program_that_calls_the_prom_routines() {
        let mut m = boot();
        // LDA #$5A; JSR PRBYTE; LDA #'!'; JSR ECHO; JMP GETLINE
        enter(
            &mut m,
            "280: A9 5A 20 DC FF A9 21 20 EF FF 4C 1F FF\r280R\r",
        );
        let text = m.bus.screen.text();
        // the program prints right after what the monitor printed
        assert!(text.ends_with("280R\n\n0280: A95A!"), "{text:?}");
        assert!(m.in_monitor());
        // and it reads keys again
        enter(&mut m, "282\r");
        assert!(m.bus.screen.text().ends_with("\n0282: 20"));
    }

    #[test]
    fn unknown_entry_points_are_reported() {
        let mut m = boot();
        enter(&mut m, "280: 4C 50 FF\r280R\r");
        assert_eq!(
            m.message.as_deref(),
            Some("jumped into the monitor at FF50")
        );
        assert!(m.bus.screen.text().ends_with("\\"));
    }
}
