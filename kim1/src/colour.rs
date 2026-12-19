//! Syntax colouring for the Code panel (Pango markup) and the command
//! line tools (ANSI escapes).

use retro_common::asm6502::{Tok, highlight_listing};
use std::io::IsTerminal;

/// Where the source starts in the Code panel's lines: after the `>`
/// column.
pub const PANEL_SRC: usize = 17;
/// Where the source starts in an assembler listing or `--disassemble`.
pub const LISTING_SRC: usize = 16;

/// The panel's colours, for its dark green-black background.
fn panel(t: Tok) -> (&'static str, &'static str) {
    // (colour, extra attributes)
    match t {
        Tok::Plain => ("#b8e0b0", ""),
        Tok::Marker => ("#ffffff", " weight=\"bold\""),
        Tok::Address => ("#8fa88a", ""),
        Tok::Bytes => ("#68806a", ""),
        Tok::Label => ("#f5c66b", " weight=\"bold\""),
        Tok::Mnemonic => ("#8fd0ff", " weight=\"bold\""),
        Tok::Directive => ("#d7a6ff", ""),
        Tok::Number => ("#ffb38a", ""),
        Tok::Text => ("#e8e08a", ""),
        Tok::Symbol => ("#8fe8c8", ""),
        Tok::Register => ("#ff93a8", ""),
        Tok::Comment => ("#6f8a6a", " style=\"italic\""),
    }
}

/// Pango markup for one panel line. A bar lights the `current`
/// instruction (the PC's) and the one `picked` with the cursor.
pub fn markup(line: &str, current: bool, picked: bool) -> String {
    let mut out = String::new();
    for (t, s) in highlight_listing(line, PANEL_SRC) {
        let (fg, attrs) = panel(t);
        let s = gtk::glib::markup_escape_text(s);
        out += &format!("<span foreground=\"{fg}\"{attrs}>{s}</span>");
    }
    let bar = match (picked, current) {
        (true, _) => Some("#2f4a6e"),
        (false, true) => Some("#2c4128"),
        _ => None,
    };
    if let Some(bg) = bar {
        // pad so the bar runs the width of the panel
        let pad = 44usize.saturating_sub(line.chars().count());
        out = format!("<span background=\"{bg}\">{out}{}</span>", " ".repeat(pad));
    }
    out
}

fn ansi(t: Tok) -> &'static str {
    match t {
        Tok::Plain | Tok::Marker => "",
        Tok::Address => "37",
        Tok::Bytes => "90",
        Tok::Label => "1;33",
        Tok::Mnemonic => "1;36",
        Tok::Directive => "35",
        Tok::Number => "33",
        Tok::Text => "32",
        Tok::Symbol => "36",
        Tok::Register => "31",
        Tok::Comment => "3;90",
    }
}

/// Colour the command line's output? Only on a terminal, and not when
/// `NO_COLOR` is set (<https://no-color.org>).
pub fn terminal() -> bool {
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
}

/// One line with ANSI colours, the source starting at `src_col`.
pub fn ansi_line(line: &str, src_col: usize) -> String {
    let mut out = String::new();
    for (t, s) in highlight_listing(line, src_col) {
        match ansi(t) {
            "" => out += s,
            code => out += &format!("\x1b[{code}m{s}\x1b[0m"),
        }
    }
    out
}

/// A single piece in one kind's colour.
pub fn ansi_piece(t: Tok, s: &str) -> String {
    match ansi(t) {
        "" => s.to_string(),
        code => format!("\x1b[{code}m{s}\x1b[0m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_escapes_and_marks() {
        let m = markup(">0200  A9 3C     LDA #'<'", true, false);
        assert!(m.starts_with("<span background="), "{m}");
        assert!(m.contains("&lt;"), "{m}");
        assert!(!m.contains("'<'"), "{m}");
        assert!(gtk::pango::parse_markup(&m, '\0').is_ok(), "{m}");
        let plain = gtk::pango::parse_markup(&m, '\0').unwrap().1;
        assert!(plain.starts_with(">0200  A9 3C     LDA #'<'"));
    }

    #[test]
    fn ansi_wraps_pieces() {
        let s = ansi_line("0200  A9 00     LDA #$00", LISTING_SRC);
        assert!(s.contains("\x1b[1;36mLDA\x1b[0m"), "{s:?}");
        assert!(s.contains("\x1b[33m#$00\x1b[0m"), "{s:?}");
    }
}
