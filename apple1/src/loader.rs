//! Loading programs: Woz Monitor hex text, Intel HEX or raw binary.
//!
//! Hex text is how Apple-1 programs are usually shared: the lines you
//! would type at the monitor, such as
//!
//!   0280: A9 00 85 30
//!   : 20 EF FF          (continues where the last line ended)
//!   280R                (where to start)

use crate::machine::Apple1;
use std::path::{Path, PathBuf};

/// Where raw binaries load unless told otherwise.
pub const DEFAULT_ADDR: u16 = 0x0280;

#[derive(Debug, Clone, Copy)]
pub struct Loaded {
    pub start: u16,
    pub bytes: usize,
}

/// Data records as (address, bytes).
pub type Records = Vec<(u16, Vec<u8>)>;

fn hex_byte(s: &str, i: usize) -> Result<u8, String> {
    s.get(i..i + 2)
        .and_then(|h| u8::from_str_radix(h, 16).ok())
        .ok_or_else(|| format!("bad hex at column {}", i + 1))
}

/// Intel HEX data and EOF records, and a type 03 start address.
pub fn parse_intel_hex(text: &str) -> Result<(Records, Option<u16>), String> {
    let mut out = Vec::new();
    let mut start = None;
    for (n, line) in text.lines().enumerate() {
        let Some(rec) = line.trim().strip_prefix(':') else {
            continue;
        };
        let err = |e: String| format!("line {}: {e}", n + 1);
        let bytes: Vec<u8> = (0..rec.len() / 2)
            .map(|i| hex_byte(rec, i * 2))
            .collect::<Result<_, _>>()
            .map_err(err)?;
        if bytes.len() < 5 || bytes.len() != bytes[0] as usize + 5 {
            return Err(err("bad record length".into()));
        }
        if bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
            return Err(err("bad checksum".into()));
        }
        let addr = u16::from_be_bytes([bytes[1], bytes[2]]);
        let data = &bytes[4..4 + bytes[0] as usize];
        match bytes[3] {
            0x00 => out.push((addr, data.to_vec())),
            0x01 => break,
            0x03 if data.len() == 4 => start = Some(u16::from_be_bytes([data[2], data[3]])),
            _ => {}
        }
    }
    Ok((out, start))
}

fn hex_word(s: &str) -> Option<u16> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 4)
        .then(|| u16::from_str_radix(s, 16).ok())
        .flatten()
}

/// Woz Monitor text: `ADDR: BYTES`, `: BYTES` and `ADDRR`. Lines
/// starting with `;` or `#`, and blank lines, are skipped.
pub fn parse_woz_text(text: &str) -> Result<(Records, Option<u16>), String> {
    let mut out: Records = Vec::new();
    let mut start = None;
    let mut at: Option<u16> = None;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        let err = |e: &str| format!("line {}: {e}", n + 1);
        if let Some(run) = line.strip_suffix(['R', 'r'])
            && let Some(a) = hex_word(run)
        {
            start = Some(a);
            continue;
        }
        let (addr, bytes) = match line.split_once(':') {
            Some((a, b)) if a.trim().is_empty() => (at.ok_or_else(|| err("no address yet"))?, b),
            Some((a, b)) => (hex_word(a).ok_or_else(|| err("bad address"))?, b),
            None => return Err(err("expected ADDR: BYTES")),
        };
        let data: Vec<u8> = bytes
            .split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).map_err(|_| err(&format!("bad byte {b}"))))
            .collect::<Result<_, _>>()?;
        at = Some(addr.wrapping_add(data.len() as u16));
        match out.last_mut() {
            Some((a, d)) if a.wrapping_add(d.len() as u16) == addr => d.extend(data),
            _ => out.push((addr, data)),
        }
    }
    Ok((out, start))
}

/// Split `name@0280` into the path and an explicit load address.
pub fn split_address(arg: &str) -> (PathBuf, Option<u16>) {
    if let Some((p, a)) = arg.rsplit_once('@')
        && let Ok(addr) = u16::from_str_radix(a.trim_start_matches('$'), 16)
    {
        return (PathBuf::from(p), Some(addr));
    }
    (PathBuf::from(arg), None)
}

/// Read a program into (records, start) by its format.
fn read(path: &Path, addr: Option<u16>) -> Result<(Records, Option<u16>), String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = || String::from_utf8_lossy(&data).into_owned();
    let first = data.iter().find(|b| !b.is_ascii_whitespace()).copied();
    match ext.as_str() {
        "hex" | "ihx" if first == Some(b':') => parse_intel_hex(&text()),
        "bin" | "rom" | "o" | "obj" => Ok((vec![(addr.unwrap_or(DEFAULT_ADDR), data)], None)),
        _ if first == Some(b':') => parse_intel_hex(&text()),
        _ if std::str::from_utf8(&data).is_ok() => parse_woz_text(&text()),
        _ => Ok((vec![(addr.unwrap_or(DEFAULT_ADDR), data)], None)),
    }
}

/// Load a program into RAM. The monitor's examine address is set to its
/// start, so `R` alone runs it.
pub fn load_program(m: &mut Apple1, path: &Path, addr: Option<u16>) -> Result<Loaded, String> {
    let (records, entry) = read(path, addr)?;
    if records.iter().all(|(_, d)| d.is_empty()) {
        return Err(format!("{}: no data", path.display()));
    }
    let mut bytes = 0;
    for (a, d) in &records {
        for i in 0..d.len() {
            let at = a.wrapping_add(i as u16);
            if !m.bus.is_ram(at) {
                return Err(format!(
                    "{}: byte at {at:04X} is outside RAM (try a larger --ram)",
                    path.display()
                ));
            }
        }
        for (i, b) in d.iter().enumerate() {
            m.bus.poke(a.wrapping_add(i as u16), *b);
        }
        bytes += d.len();
    }
    let start = addr.or(entry).unwrap_or(records[0].0);
    m.set_start(start);
    Ok(Loaded { start, bytes })
}

/// A 256-byte monitor PROM image.
pub fn read_rom(path: &Path) -> Result<[u8; 256], String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    data.try_into()
        .map_err(|d: Vec<u8>| format!("{}: {} bytes, a PROM image is 256", path.display(), d.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn woz_text() {
        let (r, s) = parse_woz_text("; comment\n0280: A9 00\n: 85 30\n\n300: EA\n280R\n").unwrap();
        assert_eq!(
            r,
            vec![(0x280, vec![0xA9, 0, 0x85, 0x30]), (0x300, vec![0xEA])]
        );
        assert_eq!(s, Some(0x280));
        assert!(parse_woz_text(": 00").is_err());
        assert!(parse_woz_text("0280: ZZ").is_err());
    }

    #[test]
    fn intel_hex() {
        let (r, s) = parse_intel_hex(":0202800060EA32\n:00000001FF\n").unwrap();
        assert_eq!(r, vec![(0x280, vec![0x60, 0xEA])]);
        assert_eq!(s, None);
    }

    fn example(name: &str) -> Apple1 {
        let mut m = Apple1::new(4, None);
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        load_program(&mut m, &p, None).unwrap();
        m
    }

    #[test]
    fn hello_example() {
        let mut m = example("hello.txt");
        m.run(100_000);
        m.type_key(b'R');
        m.type_key(b'\r');
        m.run(60 * crate::machine::CHAR_CYCLES);
        let t = m.bus.screen.text();
        assert_eq!(t, "\\\nR\nHELLO, WORLD!");
        assert!(m.in_monitor());
    }

    #[test]
    fn charset_example_prints_every_glyph() {
        let mut m = example("charset.txt");
        m.run(100_000);
        m.type_key(b'R');
        m.type_key(b'\r');
        m.run(140 * crate::machine::CHAR_CYCLES);
        let t = m.bus.screen.text();
        // the display wraps at 40 columns, so join the rows
        let flat: String = t.lines().collect();
        assert!(
            flat.contains(" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_ !"),
            "{t:?}"
        );
    }
}
