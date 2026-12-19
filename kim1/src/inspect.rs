//! The register and memory views.
//!
//! While the monitor has control, the program's registers are the ones it
//! saved in zero page (`$EF`–`$F5`): GO loads them back from there. So the
//! register view shows those then, and the live CPU while a program runs.

use crate::kim::{ACC, Kim, PCH, PCL, PREG, SPUSER, XREG, YREG};
use crate::symbols::Names;
use gtk::glib::markup_escape_text;
use std::time::{Duration, Instant};

pub const MEM_ROWS: usize = 24;
pub const MEM_COLS: usize = 8;
const PAGE: u16 = (MEM_ROWS * MEM_COLS) as u16;
/// Only A0–A12 are decoded, so there's 8K to look at.
const MEM_END: u16 = 0x1FFF;
const TOP_MAX: u16 = MEM_END + 1 - PAGE;
/// Where the bytes start in a dump line, and the ASCII column.
const HEX_COL: usize = 6;
const ASCII_COL: usize = HEX_COL + MEM_COLS * 3 + 1;

// colours, for the panels' dark background
const DIM: &str = "#5d7a5a";
const LABEL: &str = "#8fa88a";
const VALUE: &str = "#b8e0b0";
const HOT: &str = "#ffd479";
const FLAG_ON: &str = "#8fd0ff";
const FLAG_OFF: &str = "#4a5e48";
const CURSOR_BG: &str = "#2f4a6e";
const POINT_BG: &str = "#2c4128";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Regs {
    pub pc: u16,
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub p: u8,
}

impl Regs {
    /// The program's registers: saved in zero page while the monitor has
    /// control, the CPU's own while it runs.
    pub fn of(kim: &Kim) -> Regs {
        if kim.in_monitor() {
            let b = &kim.bus;
            Regs {
                pc: b.peek(PCL) as u16 | ((b.peek(PCH) as u16) << 8),
                a: b.peek(ACC),
                x: b.peek(XREG),
                y: b.peek(YREG),
                sp: b.peek(SPUSER),
                p: b.peek(PREG),
            }
        } else {
            let c = &kim.cpu;
            Regs {
                pc: c.pc,
                a: c.a,
                x: c.x,
                y: c.y,
                sp: c.sp,
                p: c.p,
            }
        }
    }
}

/// Remembers the registers at each stop, so that after a step (or a run)
/// the view can mark what changed.
#[derive(Default)]
pub struct RegTrack {
    stop: Option<Regs>,
    before: Option<Regs>,
}

impl RegTrack {
    /// Call every frame: the registers to show, and while stopped, those
    /// of the stop before.
    pub fn update(&mut self, kim: &Kim) -> (Regs, Option<Regs>) {
        let r = Regs::of(kim);
        if !kim.in_monitor() {
            return (r, None);
        }
        if self.stop != Some(r) {
            self.before = self.stop;
            self.stop = Some(r);
        }
        (r, self.before)
    }
}

fn span(colour: &str, bold: bool, text: &str) -> String {
    let weight = if bold { " weight=\"bold\"" } else { "" };
    format!(
        "<span foreground=\"{colour}\"{weight}>{}</span>",
        markup_escape_text(text)
    )
}

/// Two lines: `PC 0210  A 10  X 00  Y 00  SP FF`, then P with its flags,
/// lit when set. Values that differ from `before` are highlighted.
pub fn regs_markup(r: Regs, before: Option<Regs>) -> String {
    let changed = |now: u16, then: Option<u16>| then.is_some_and(|t| t != now);
    let field = |name: &str, value: String, hot: bool| {
        format!(
            "{} {}",
            span(LABEL, false, name),
            span(if hot { HOT } else { VALUE }, hot, &value)
        )
    };
    let b = before;
    let line1 = [
        field(
            "PC",
            format!("{:04X}", r.pc),
            changed(r.pc, b.map(|b| b.pc)),
        ),
        field(
            "A",
            format!("{:02X}", r.a),
            changed(r.a.into(), b.map(|b| b.a.into())),
        ),
        field(
            "X",
            format!("{:02X}", r.x),
            changed(r.x.into(), b.map(|b| b.x.into())),
        ),
        field(
            "Y",
            format!("{:02X}", r.y),
            changed(r.y.into(), b.map(|b| b.y.into())),
        ),
        field(
            "SP",
            format!("{:02X}", r.sp),
            changed(r.sp.into(), b.map(|b| b.sp.into())),
        ),
    ]
    .join("  ");
    let mut flags = String::new();
    for (bit, name) in (0..8).rev().zip("NV-BDIZC".chars()) {
        let on = r.p & (1 << bit) != 0;
        let was = b.map(|b| b.p & (1 << bit) != 0);
        let colour = match (on, was.is_some_and(|w| w != on)) {
            (_, true) => HOT,
            (true, false) => FLAG_ON,
            (false, false) => FLAG_OFF,
        };
        flags += &span(colour, on, &name.to_string());
    }
    let line2 = format!(
        "{}  {}",
        field(
            "P ",
            format!("{:02X}", r.p),
            changed(r.p.into(), b.map(|b| b.p.into()))
        ),
        flags
    );
    format!("{line1}\n{line2}")
}

/// What `a` holds for the memory view: RAM and ROM, but not the RIOT
/// chips' registers (reading those clears flags) or addresses with
/// nothing fitted.
pub fn readable(kim: &Kim, a: u16) -> Option<u8> {
    let a = a & MEM_END;
    if kim.bus.is_ram(a) || a >= 0x1800 {
        Some(kim.bus.peek(a))
    } else {
        None
    }
}

/// What's at `a`, for the line under the dump.
pub fn region(kim: &Kim, a: u16) -> &'static str {
    match a & MEM_END {
        0x0000..=0x00FF => "RAM, zero page",
        0x0100..=0x01FF => "RAM, the stack",
        0x0200..=0x03FF => "RAM",
        0x0400..=0x13FF if kim.bus.expanded_ram => "expansion RAM",
        0x1700..=0x173F => "6530-003 I/O and timer (not shown: reading changes it)",
        0x1740..=0x177F => "6530-002 I/O: display and keypad (not shown)",
        0x1780..=0x17BF => "6530-003 RAM",
        0x17C0..=0x17FF => "6530-002 RAM",
        0x1800..=0x1FFF => "monitor ROM",
        _ => "nothing fitted",
    }
}

/// Something done in the memory view.
#[derive(Clone, Copy, Debug)]
pub enum MemAct {
    /// Move the cursor by this many bytes.
    Move(i32),
    /// A hex digit typed at the cursor.
    Digit(u8),
    /// Drop a half-typed byte.
    Cancel,
    /// Drop the cursor and follow the monitor's address.
    Follow,
    /// A click on this line and column of the dump.
    Click(usize, usize),
    /// Show this address, with the cursor on it.
    Goto(u16),
}

pub struct MemView {
    /// The first address shown.
    pub top: u16,
    pub cursor: Option<u16>,
    /// The first digit of a byte being typed.
    pub pending: Option<u8>,
    /// Keep the monitor's address in view while it has control.
    pub follow: bool,
    seen_top: u16,
    seen: Vec<Option<u8>>,
    changed: Vec<Option<Instant>>,
    running: bool,
    run_started: Option<Instant>,
}

impl Default for MemView {
    fn default() -> Self {
        MemView {
            top: 0x0200,
            cursor: None,
            pending: None,
            follow: true,
            seen_top: 0x0200,
            seen: Vec::new(),
            changed: Vec::new(),
            running: false,
            run_started: None,
        }
    }
}

impl MemView {
    /// Call every frame: follows the monitor's address and notes which
    /// shown bytes changed.
    pub fn update(&mut self, kim: &Kim, now: Instant) {
        let running = !kim.in_monitor();
        if running && !self.running {
            self.run_started = Some(now);
        }
        self.running = running;
        if self.follow && !running {
            self.show(kim.point());
        }
        let fresh = self.seen_top != self.top || self.seen.len() != PAGE as usize;
        if fresh {
            self.seen_top = self.top;
            self.changed = vec![None; PAGE as usize];
        }
        let bytes: Vec<Option<u8>> = (0..PAGE).map(|i| readable(kim, self.top + i)).collect();
        if !fresh {
            for (i, b) in bytes.iter().enumerate() {
                if *b != self.seen[i] {
                    self.changed[i] = Some(now);
                }
            }
        }
        self.seen = bytes;
    }

    /// Changed lately: in the last second while running; while stopped,
    /// since the program last started.
    fn hot(&self, i: usize, now: Instant) -> bool {
        match self.changed.get(i).copied().flatten() {
            None => false,
            Some(t) if self.running => now.duration_since(t) < Duration::from_secs(1),
            Some(t) => self.run_started.is_some_and(|r| t >= r),
        }
    }

    /// Scroll as little as shows `a`.
    pub fn show(&mut self, a: u16) {
        let a = a & MEM_END;
        let row = a & !(MEM_COLS as u16 - 1);
        if a < self.top {
            self.top = row;
        } else if a >= self.top + PAGE {
            self.top = row + MEM_COLS as u16 - PAGE;
        }
        self.top = self.top.min(TOP_MAX);
    }

    fn set_cursor(&mut self, a: u16) {
        let a = a & MEM_END;
        self.cursor = Some(a);
        self.pending = None;
        self.follow = false;
        self.show(a);
    }

    /// Drop the cursor and follow the monitor's address again.
    pub fn act_follow(&mut self) {
        self.cursor = None;
        self.pending = None;
        self.follow = true;
    }

    /// Do `act`; an error says why a byte couldn't be changed.
    pub fn act(&mut self, kim: &mut Kim, act: MemAct) -> Result<(), String> {
        match act {
            MemAct::Move(by) => {
                let from = self.cursor.unwrap_or(self.top) as i32;
                self.set_cursor((from + by).clamp(0, MEM_END as i32) as u16);
            }
            MemAct::Goto(a) => {
                // a jump puts the address on the top line
                self.set_cursor(a);
                self.top = (a & MEM_END & !(MEM_COLS as u16 - 1)).min(TOP_MAX);
            }
            MemAct::Click(line, col) => {
                if let Some(i) = hit(line, col) {
                    self.set_cursor(self.top + i as u16);
                }
            }
            MemAct::Cancel => self.pending = None,
            MemAct::Follow => self.act_follow(),
            MemAct::Digit(d) => {
                let Some(c) = self.cursor else {
                    return Err("click a byte first".into());
                };
                if !kim.bus.is_ram(c) {
                    self.pending = None;
                    return Err(format!("{c:04X} can't be changed: {}", region(kim, c)));
                }
                match self.pending.take() {
                    None => self.pending = Some(d & 0x0F),
                    Some(h) => {
                        kim.bus.poke(c, (h << 4) | (d & 0x0F));
                        // a change typed here isn't news
                        if let Some(i) = c.checked_sub(self.top).map(usize::from)
                            && i < self.seen.len()
                        {
                            self.seen[i] = readable(kim, c);
                        }
                        self.set_cursor((c + 1).min(MEM_END));
                    }
                }
            }
        }
        Ok(())
    }

    /// The dump as plain text, 8 bytes a line with ASCII.
    pub fn text(&self, kim: &Kim) -> String {
        (0..MEM_ROWS)
            .map(|r| {
                let at = self.top + (r * MEM_COLS) as u16;
                let bytes: Vec<Option<u8>> = (0..MEM_COLS as u16)
                    .map(|i| readable(kim, at + i))
                    .collect();
                let hex: Vec<String> = bytes
                    .iter()
                    .map(|b| b.map_or("--".into(), |b| format!("{b:02X}")))
                    .collect();
                let ascii: String = bytes.iter().map(|b| ascii(*b)).collect();
                format!("{at:04X}  {}  {ascii}", hex.join(" "))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The dump, coloured: zero bytes dim, changed bytes bright, the
    /// cursor's byte in blue and the monitor's address (`point`) in green.
    pub fn markup(&self, kim: &Kim, point: Option<u16>, now: Instant) -> String {
        let mut out = Vec::new();
        for r in 0..MEM_ROWS {
            let at = self.top + (r * MEM_COLS) as u16;
            let mut hex = Vec::new();
            let mut asc = String::new();
            for c in 0..MEM_COLS {
                let a = at + c as u16;
                let i = r * MEM_COLS + c;
                let b = readable(kim, a);
                let hot = self.hot(i, now);
                let text = match (self.cursor == Some(a), self.pending, b) {
                    (true, Some(h), _) => format!("{h:X}_"),
                    (_, _, Some(b)) => format!("{b:02X}"),
                    (_, _, None) => "--".into(),
                };
                let colour = match b {
                    _ if hot => HOT,
                    None | Some(0) => DIM,
                    _ => VALUE,
                };
                let mut cell = span(colour, hot, &text);
                let mut ch = span(if hot { HOT } else { DIM }, false, &ascii(b).to_string());
                let bg = if self.cursor == Some(a) {
                    Some(CURSOR_BG)
                } else if point == Some(a) {
                    Some(POINT_BG)
                } else {
                    None
                };
                if let Some(bg) = bg {
                    cell = format!("<span background=\"{bg}\">{cell}</span>");
                    ch = format!("<span background=\"{bg}\">{ch}</span>");
                }
                hex.push(cell);
                asc += &ch;
            }
            out.push(format!(
                "{}  {}  {asc}",
                span(LABEL, false, &format!("{at:04X}")),
                hex.join(" ")
            ));
        }
        out.join("\n")
    }

    /// The line under the dump: the byte at the cursor (or the monitor's
    /// address), its name and what's there.
    pub fn info(&self, kim: &Kim, names: &Names) -> String {
        let a = self.cursor.unwrap_or_else(|| kim.point() & MEM_END);
        let name = names.name(a).map(|n| format!("  {n}")).unwrap_or_default();
        let value = match readable(kim, a) {
            Some(b) => format!("  {b:02X} = {b}"),
            None => String::new(),
        };
        format!("{a:04X}{name}{value}  ({})", region(kim, a))
    }
}

fn ascii(b: Option<u8>) -> char {
    match b {
        Some(b @ 0x20..=0x7E) => b as char,
        Some(_) => '.',
        None => ' ',
    }
}

/// Which byte of the page a click on `line` and character `col` of the
/// dump falls on: in the hex or the ASCII column.
pub fn hit(line: usize, col: usize) -> Option<usize> {
    if line >= MEM_ROWS {
        return None;
    }
    let i = if (HEX_COL..HEX_COL + MEM_COLS * 3 - 1).contains(&col) {
        (col - HEX_COL) / 3
    } else if (ASCII_COL..ASCII_COL + MEM_COLS).contains(&col) {
        col - ASCII_COL
    } else {
        return None;
    };
    Some(line * MEM_COLS + i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kim::Key;

    fn kim() -> Kim {
        Kim::new(None, false)
    }

    #[test]
    fn dump_lines_line_up_with_clicks() {
        let mut k = kim();
        k.bus.poke(0x0200, 0x41);
        k.bus.poke(0x0207, 0xFF);
        let v = MemView::default();
        let t = v.text(&k);
        let first = t.lines().next().unwrap();
        assert_eq!(first, "0200  41 00 00 00 00 00 00 FF  A.......");
        assert_eq!(t.lines().count(), MEM_ROWS);
        // the byte under each click is the one printed there
        assert_eq!(&first[HEX_COL..HEX_COL + 2], "41");
        assert_eq!(hit(0, HEX_COL), Some(0));
        assert_eq!(hit(0, HEX_COL + 1), Some(0));
        assert_eq!(hit(0, HEX_COL + 7 * 3), Some(7));
        assert_eq!(&first[HEX_COL + 21..HEX_COL + 23], "FF");
        assert_eq!(hit(0, ASCII_COL), Some(0));
        assert_eq!(&first[ASCII_COL..ASCII_COL + 1], "A");
        assert_eq!(hit(2, ASCII_COL + 7), Some(23));
        assert_eq!(hit(0, 0), None);
        assert_eq!(hit(0, ASCII_COL + 8), None);
        assert_eq!(hit(MEM_ROWS, HEX_COL), None);
        let m = v.markup(&k, Some(0x0200), Instant::now());
        let (_, plain, _) = gtk::pango::parse_markup(&m, '\0').unwrap();
        assert_eq!(plain, t);
    }

    #[test]
    fn typing_bytes() {
        let mut k = kim();
        let mut v = MemView::default();
        assert!(v.act(&mut k, MemAct::Digit(1)).is_err(), "no cursor yet");
        v.act(&mut k, MemAct::Click(1, HEX_COL + 3)).unwrap(); // 0209
        assert_eq!(v.cursor, Some(0x0209));
        assert!(!v.follow);
        v.act(&mut k, MemAct::Digit(0xA)).unwrap();
        assert!(v.text(&k).contains("0208  00 00"));
        let m = v.markup(&k, None, Instant::now());
        assert!(m.contains("A_"), "half a byte shows");
        v.act(&mut k, MemAct::Digit(9)).unwrap();
        assert_eq!(k.bus.peek(0x0209), 0xA9);
        assert_eq!(v.cursor, Some(0x020A), "on to the next byte");
        // Esc drops half a byte
        v.act(&mut k, MemAct::Digit(5)).unwrap();
        v.act(&mut k, MemAct::Cancel).unwrap();
        v.act(&mut k, MemAct::Digit(0)).unwrap();
        v.act(&mut k, MemAct::Digit(1)).unwrap();
        assert_eq!(k.bus.peek(0x020A), 0x01);
        // ROM and I/O can't be changed
        v.act(&mut k, MemAct::Goto(0x1C00)).unwrap();
        let before = k.bus.peek(0x1C00);
        v.act(&mut k, MemAct::Digit(1)).unwrap_err();
        assert_eq!(k.bus.peek(0x1C00), before);
        v.act(&mut k, MemAct::Goto(0x1704)).unwrap();
        assert!(
            v.act(&mut k, MemAct::Digit(1))
                .unwrap_err()
                .contains("6530-003")
        );
    }

    #[test]
    fn moving_and_scrolling() {
        let mut k = kim();
        let mut v = MemView::default();
        v.act(&mut k, MemAct::Goto(0x0200)).unwrap();
        v.act(&mut k, MemAct::Move(-1)).unwrap();
        assert_eq!((v.cursor, v.top), (Some(0x01FF), 0x01F8));
        v.act(&mut k, MemAct::Move(PAGE as i32)).unwrap();
        assert_eq!(v.cursor, Some(0x02BF));
        assert_eq!(v.top, 0x02B8 + 8 - PAGE, "a line at a time");
        v.act(&mut k, MemAct::Goto(0)).unwrap();
        v.act(&mut k, MemAct::Move(-8)).unwrap();
        assert_eq!((v.cursor, v.top), (Some(0), 0));
        v.act(&mut k, MemAct::Goto(0x1FFE)).unwrap();
        v.act(&mut k, MemAct::Move(8)).unwrap();
        assert_eq!((v.cursor, v.top), (Some(0x1FFF), TOP_MAX));
        assert!(v.text(&k).lines().last().unwrap().starts_with("1FF8"));
        v.act(&mut k, MemAct::Goto(0x0300)).unwrap();
        assert_eq!(v.top, 0x0300, "a jump goes to the top line");
        // I/O shows as --
        v.act(&mut k, MemAct::Goto(0x1700)).unwrap();
        assert!(v.text(&k).contains("1700  -- --"));
    }

    #[test]
    fn follows_the_monitor_and_marks_changes() {
        let mut k = kim();
        let mut v = MemView::default();
        let t0 = Instant::now();
        k.set_point(0x0280);
        v.update(&k, t0);
        assert!(v.top <= 0x0280 && 0x0280 < v.top + PAGE);
        // a change seen while stopped stays marked
        k.bus.poke(0x0280, 7);
        v.update(&k, t0);
        let i = (0x0280 - v.top) as usize;
        // nothing has run yet, so nothing counts as news
        assert!(!v.hot(i, t0));
        // run a program that stores to 0280, then stop it
        for (n, b) in [0xEE, 0x80, 0x02, 0x4C, 0x00, 0x02].iter().enumerate() {
            k.bus.poke(0x0200 + n as u16, *b); // INC $0280; JMP $0200
        }
        k.set_point(0x0200);
        k.key_down(Key::Pad(crate::kim::KEY_GO));
        k.key_up(Key::Pad(crate::kim::KEY_GO));
        k.run(2000);
        let t1 = t0 + Duration::from_millis(100);
        v.update(&k, t1);
        assert!(!k.in_monitor());
        k.run(2000);
        v.update(&k, t1);
        assert!(v.hot(i, t1), "changed while running");
        assert!(
            !v.hot(i, t1 + Duration::from_secs(2)),
            "fades while running"
        );
        k.key_down(Key::Stop);
        k.key_up(Key::Stop);
        k.run(2000);
        v.update(&k, t1);
        assert!(k.in_monitor());
        assert!(
            v.hot(i, t1 + Duration::from_secs(5)),
            "stays marked once stopped"
        );
    }

    #[test]
    fn registers_while_stopped_and_stepping() {
        let mut k = kim();
        let mut t = RegTrack::default();
        // the saved registers are what the view shows in the monitor
        k.bus.poke(ACC, 0x42);
        k.bus.poke(PCL, 0x34);
        k.bus.poke(PCH, 0x02);
        let (r, before) = t.update(&k);
        assert_eq!((r.a, r.pc, before), (0x42, 0x0234, None));
        k.bus.poke(ACC, 0x43);
        let (r, before) = t.update(&k);
        assert_eq!(r.a, 0x43);
        assert_eq!(before.unwrap().a, 0x42);
        let m = regs_markup(r, before);
        let (_, plain, _) = gtk::pango::parse_markup(&m, '\0').unwrap();
        assert_eq!(
            plain,
            format!(
                "PC 0234  A 43  X {:02X}  Y {:02X}  SP {:02X}\nP  {:02X}  NV-BDIZC",
                r.x, r.y, r.sp, r.p
            )
        );
        assert!(m.contains(&format!(
            "<span foreground=\"{HOT}\" weight=\"bold\">43</span>"
        )));
        assert!(!m.contains(&format!("<span foreground=\"{HOT}\" weight=\"bold\">0234")));
    }

    #[test]
    fn info_names_the_byte() {
        let mut k = kim();
        let mut v = MemView::default();
        let names = Names::default();
        v.act(&mut k, MemAct::Goto(0x00FA)).unwrap();
        k.bus.poke(0x00FA, 0x10);
        assert_eq!(
            v.info(&k, &names),
            "00FA  POINTL  10 = 16  (RAM, zero page)"
        );
        v.act(&mut k, MemAct::Goto(0x1742)).unwrap();
        assert!(v.info(&k, &names).starts_with("1742  SBD  (6530-002"));
    }
}
