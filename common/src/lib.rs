//! Parts shared by the machines in this workspace.

/// 6502 assembler and disassembler.
pub mod asm6502;
/// TCP control port for debugging (`--debug PORT`).
pub mod debug;
/// Intel 8080 CPU core (IMSAI 8080, Altair 8800).
pub mod i8080;
/// MOS 6502 CPU core (KIM-1, Apple-1).
pub mod mos6502;
/// 80x24 glass-teletype terminal for serial ports.
pub mod terminal;
/// A guided tour of a window's parts.
pub mod tour;

/// Tooltip markup: the part's name in bold, then what it does. Both are
/// plain text (escaped here).
pub fn tip(name: &str, text: &str) -> String {
    format!(
        "<b>{}</b>\n{}",
        gtk::glib::markup_escape_text(name),
        gtk::glib::markup_escape_text(text)
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn tip_is_valid_markup() {
        let t = super::tip("A & <B>", "Stops at \\ and says \"hi\" < 3");
        let (_, plain, _) = gtk::pango::parse_markup(&t, '\0').expect(&t);
        assert_eq!(plain, "A & <B>\nStops at \\ and says \"hi\" < 3");
        assert!(t.starts_with("<b>A &amp; &lt;B&gt;</b>\n"));
    }
}
