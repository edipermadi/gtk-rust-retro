//! KIM-1 names the assembler knows without being told, and the
//! disassembler shows in place of addresses.

use std::collections::BTreeMap;

/// Monitor routines, monitor variables, I/O and vectors.
pub const KIM: [(&str, u16); 31] = [
    // monitor routines (all supported by the built-in monitor)
    ("SAVE", 0x1C00),
    ("RESET", 0x1C22),
    ("START", 0x1C4F),
    ("PRTPNT", 0x1E1E),
    ("CRLF", 0x1E2F),
    ("PRTBYT", 0x1E3B),
    ("GETCH", 0x1E5A),
    ("OUTSP", 0x1E9E),
    ("OUTCH", 0x1EA0),
    ("AK", 0x1EFE),
    ("SCAND", 0x1F19),
    ("SCANDS", 0x1F1F),
    ("KEYIN", 0x1F40),
    ("GETKEY", 0x1F6A),
    // monitor variables in zero page
    ("PCL", 0xEF),
    ("PCH", 0xF0),
    ("PREG", 0xF1),
    ("SPUSER", 0xF2),
    ("ACC", 0xF3),
    ("YREG", 0xF4),
    ("XREG", 0xF5),
    ("INH", 0xF9),
    ("POINTL", 0xFA),
    ("POINTH", 0xFB),
    // the 6530-002's ports, which drive the display and keypad
    ("SAD", 0x1740),
    ("PADD", 0x1741),
    ("SBD", 0x1742),
    ("PBDD", 0x1743),
    // interrupt vectors in RAM
    ("NMIV", 0x17FA),
    ("RSTV", 0x17FC),
    ("IRQV", 0x17FE),
];

/// The address of a predefined name.
pub fn lookup(name: &str) -> Option<u16> {
    KIM.iter().find(|(n, _)| *n == name).map(|s| s.1)
}

/// Names for addresses: a program's own symbols first, then the KIM's.
#[derive(Clone, Debug, Default)]
pub struct Names {
    program: BTreeMap<u16, String>,
}

impl Names {
    /// Remember a program's labels (pass `Assembly::labels`, so `=`
    /// constants don't name addresses).
    pub fn set_program(&mut self, symbols: &BTreeMap<String, u16>) {
        self.program.clear();
        for (n, &v) in symbols {
            self.program.entry(v).or_insert_with(|| n.clone());
        }
    }

    pub fn name(&self, addr: u16) -> Option<String> {
        if let Some(n) = self.program.get(&addr) {
            return Some(n.clone());
        }
        KIM.iter()
            .find(|(_, a)| *a == addr)
            .map(|(n, _)| n.to_string())
    }

    /// The address of a name, the program's first.
    pub fn lookup(&self, name: &str) -> Option<u16> {
        self.program
            .iter()
            .find(|(_, n)| n.as_str() == name)
            .map(|(a, _)| *a)
            .or_else(|| lookup(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_both_ways() {
        let mut n = Names::default();
        assert_eq!(n.name(0x1F1F).as_deref(), Some("SCANDS"));
        assert_eq!(n.lookup("POINTL"), Some(0xFA));
        let mut prog = BTreeMap::new();
        prog.insert("loop".to_string(), 0x0205);
        n.set_program(&prog);
        assert_eq!(n.name(0x0205).as_deref(), Some("loop"));
        assert_eq!(n.lookup("loop"), Some(0x0205));
        let mut seen = std::collections::HashSet::new();
        assert!(KIM.iter().all(|(n, _)| seen.insert(*n)), "unique names");
    }
}
