//! The Apple-1 terminal section: 40x24 upper-case characters, a
//! blinking `@` cursor, CR as the only control code, and scrolling.

use gtk::cairo;

pub const COLS: usize = 40;
pub const ROWS: usize = 24;

const CELL_W: f64 = 14.0;
const CELL_H: f64 = 21.0;
const PAD: f64 = 18.0;

pub struct Screen {
    cells: [[u8; COLS]; ROWS],
    pub cx: usize,
    pub cy: usize,
}

impl Default for Screen {
    fn default() -> Self {
        Screen {
            cells: [[b' '; COLS]; ROWS],
            cx: 0,
            cy: 0,
        }
    }
}

impl Screen {
    /// The CLEAR SCREEN key.
    pub fn clear(&mut self) {
        *self = Screen::default();
    }

    fn new_line(&mut self) {
        self.cx = 0;
        if self.cy + 1 < ROWS {
            self.cy += 1;
        } else {
            self.cells.rotate_left(1);
            self.cells[ROWS - 1] = [b' '; COLS];
        }
    }

    /// Show a character sent to the display (bit 7 is ignored).
    pub fn put(&mut self, c: u8) {
        let c = c & 0x7F;
        match c {
            0x0D => self.new_line(),
            0x00..=0x1F | 0x7F => {}
            _ => {
                // The character generator has 64 glyphs: lower case shows
                // as upper case.
                let c = if c >= 0x60 { c - 0x20 } else { c };
                self.cells[self.cy][self.cx] = c;
                self.cx += 1;
                if self.cx == COLS {
                    self.new_line();
                }
            }
        }
    }

    #[cfg(test)]
    pub fn row(&self, r: usize) -> &[u8] {
        &self.cells[r]
    }

    /// The screen as text, trailing blanks trimmed.
    pub fn text(&self) -> String {
        let mut rows: Vec<String> = self
            .cells
            .iter()
            .map(|r| String::from_utf8_lossy(r).trim_end().to_string())
            .collect();
        while rows.last().is_some_and(|r| r.is_empty()) {
            rows.pop();
        }
        rows.join("\n")
    }
}

pub fn size() -> (i32, i32) {
    (
        (CELL_W * COLS as f64 + 2.0 * PAD) as i32,
        (CELL_H * ROWS as f64 + 2.0 * PAD) as i32,
    )
}

/// Draw the screen; `cursor_on` is the blink phase.
pub fn draw(cr: &cairo::Context, s: &Screen, cursor_on: bool) {
    cr.set_source_rgb(0.02, 0.03, 0.025);
    cr.paint().ok();
    cr.select_font_face(
        "Monospace",
        cairo::FontSlant::Normal,
        cairo::FontWeight::Bold,
    );
    cr.set_font_size(19.0);
    let ascent = cr.font_extents().map(|e| e.ascent()).unwrap_or(15.0);
    let baseline = (CELL_H - ascent) / 2.0 + ascent - 1.0;
    let glyph = |cr: &cairo::Context, c: u8, col: usize, row: usize| {
        let mut buf = [0u8; 4];
        let t = (c as char).encode_utf8(&mut buf);
        let x = PAD + col as f64 * CELL_W;
        let y = PAD + row as f64 * CELL_H + baseline;
        // centre the glyph in its cell
        let w = cr.text_extents(t).map(|e| e.x_advance()).unwrap_or(CELL_W);
        cr.move_to(x + (CELL_W - w) / 2.0, y);
        cr.show_text(t).ok();
    };
    // phosphor glow, then the characters
    for (alpha, dx) in [(0.18, 0.8), (1.0, 0.0)] {
        cr.set_source_rgba(0.78, 0.95, 0.82, alpha);
        cr.save().ok();
        cr.translate(dx, 0.0);
        for (r, row) in s.cells.iter().enumerate() {
            for (c, &ch) in row.iter().enumerate() {
                if ch != b' ' {
                    glyph(cr, ch, c, r);
                }
            }
        }
        if cursor_on {
            glyph(cr, b'@', s.cx, s.cy);
        }
        cr.restore().ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_scrolls_and_ignores_controls() {
        let mut s = Screen::default();
        for b in b"hi\x07\x0D" {
            s.put(*b);
        }
        assert_eq!(s.row(0)[..2], *b"HI");
        assert_eq!((s.cx, s.cy), (0, 1));
        for _ in 0..COLS {
            s.put(b'X');
        }
        assert_eq!((s.cx, s.cy), (0, 2));
        for _ in 0..30 {
            s.put(0x8D);
        }
        assert_eq!(s.cy, ROWS - 1);
        assert_eq!(s.text(), "");
    }
}
