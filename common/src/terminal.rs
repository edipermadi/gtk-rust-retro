//! A glass teletype: an 80x24 screen fed by the serial port.

use gtk::{cairo, gdk};

pub const COLS: usize = 80;
pub const ROWS: usize = 24;

pub struct Screen {
    cells: Vec<u8>,
    pub cx: usize,
    pub cy: usize,
    pub bell: bool,
}

impl Default for Screen {
    fn default() -> Self {
        Screen {
            cells: vec![b' '; COLS * ROWS],
            cx: 0,
            cy: 0,
            bell: false,
        }
    }
}

impl Screen {
    pub fn row(&self, r: usize) -> &[u8] {
        &self.cells[r * COLS..(r + 1) * COLS]
    }

    fn line_feed(&mut self) {
        if self.cy + 1 < ROWS {
            self.cy += 1;
        } else {
            self.cells.copy_within(COLS.., 0);
            self.cells[(ROWS - 1) * COLS..].fill(b' ');
        }
    }

    /// The screen as text, trailing blanks trimmed, one line per row.
    pub fn text(&self) -> String {
        let mut rows: Vec<String> = (0..ROWS)
            .map(|r| {
                let line: String = self.row(r).iter().map(|&b| b as char).collect();
                line.trim_end().to_string()
            })
            .collect();
        while rows.last().is_some_and(|r| r.is_empty()) {
            rows.pop();
        }
        rows.join("\n")
    }

    pub fn put(&mut self, b: u8) {
        match b & 0x7F {
            0x07 => self.bell = true,
            0x08 => self.cx = self.cx.saturating_sub(1),
            0x09 => self.cx = ((self.cx / 8 + 1) * 8).min(COLS - 1),
            0x0A => self.line_feed(),
            0x0C => *self = Screen::default(),
            0x0D => self.cx = 0,
            c @ 0x20..=0x7E => {
                if self.cx >= COLS {
                    self.cx = 0;
                    self.line_feed();
                }
                self.cells[self.cy * COLS + self.cx] = c;
                self.cx += 1;
            }
            _ => {}
        }
    }
}

const FONT_SIZE: f64 = 14.0;
const PAD: f64 = 10.0;

fn font(cr: &cairo::Context) {
    cr.select_font_face(
        "Monospace",
        cairo::FontSlant::Normal,
        cairo::FontWeight::Normal,
    );
    cr.set_font_size(FONT_SIZE);
}

/// Width and height of one character cell.
pub fn cell_size() -> (f64, f64) {
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1).unwrap();
    let cr = cairo::Context::new(&surface).unwrap();
    font(&cr);
    let w = cr.text_extents("M").map(|e| e.x_advance()).unwrap_or(8.5);
    (w.ceil(), (FONT_SIZE * 1.3).ceil())
}

pub fn size() -> (i32, i32) {
    let (w, h) = cell_size();
    (
        (w * COLS as f64 + 2.0 * PAD) as i32,
        (h * ROWS as f64 + 2.0 * PAD) as i32,
    )
}

pub fn draw(cr: &cairo::Context, s: &Screen, focused: bool) {
    cr.set_source_rgb(0.03, 0.06, 0.04);
    cr.paint().ok();
    let (cw, ch) = cell_size();
    font(cr);
    cr.set_source_rgb(0.45, 1.0, 0.55);
    for r in 0..ROWS {
        let line = String::from_utf8_lossy(s.row(r));
        let line = line.trim_end();
        if !line.is_empty() {
            cr.move_to(PAD, PAD + r as f64 * ch + FONT_SIZE);
            cr.show_text(line).ok();
        }
    }
    // cursor
    let x = PAD + s.cx.min(COLS - 1) as f64 * cw;
    let y = PAD + s.cy as f64 * ch;
    if focused {
        cr.rectangle(x, y + ch - 3.0, cw, 2.0);
    } else {
        cr.set_line_width(1.0);
        cr.rectangle(x + 0.5, y + 1.5, cw - 1.0, ch - 3.0);
        cr.stroke().ok();
        return;
    }
    cr.fill().ok();
}

/// The byte a key press sends down the serial line.
pub fn key_byte(key: gdk::Key, mods: gdk::ModifierType, upper: bool) -> Option<u8> {
    use gdk::Key as K;
    let b = match key {
        K::Return | K::KP_Enter => 0x0D,
        K::BackSpace => 0x08,
        K::Tab => 0x09,
        K::Escape => 0x1B,
        K::Delete | K::KP_Delete => 0x7F,
        _ => {
            let c = key.to_unicode()?;
            if !c.is_ascii() {
                return None;
            }
            let c = c as u8;
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                match c.to_ascii_uppercase() {
                    c @ b'@'..=b'_' => c & 0x1F,
                    _ => return None,
                }
            } else if upper {
                c.to_ascii_uppercase()
            } else {
                c
            }
        }
    };
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_and_scrolls() {
        let mut s = Screen::default();
        for b in b"AB\x08C\r\n" {
            s.put(*b);
        }
        assert_eq!(&s.row(0)[..3], b"AC ");
        assert_eq!((s.cx, s.cy), (0, 1));
        for i in 0..ROWS {
            s.put(b'0' + (i % 10) as u8);
            s.put(b'\n');
            s.put(b'\r');
        }
        // "AC" and the first digit scrolled away
        assert_eq!(s.row(0)[0], b'1');
        assert_eq!(s.row(ROWS - 1)[0], b' ');
    }

    #[test]
    fn wraps_long_lines() {
        let mut s = Screen::default();
        for _ in 0..COLS + 1 {
            s.put(b'x');
        }
        assert_eq!((s.cx, s.cy), (1, 1));
    }

    #[test]
    fn keys() {
        let none = gdk::ModifierType::empty();
        assert_eq!(key_byte(gdk::Key::a, none, true), Some(b'A'));
        assert_eq!(key_byte(gdk::Key::a, none, false), Some(b'a'));
        assert_eq!(
            key_byte(gdk::Key::c, gdk::ModifierType::CONTROL_MASK, true),
            Some(3)
        );
        assert_eq!(key_byte(gdk::Key::Return, none, true), Some(13));
    }
}
