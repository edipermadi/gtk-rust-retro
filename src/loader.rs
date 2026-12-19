//! Loading programs (KIM paper tape, Intel HEX, raw binary) and ROM images.

use crate::kim::Kim;
use std::path::{Path, PathBuf};

/// Default load address for raw binaries.
pub const DEFAULT_BIN_ADDR: u16 = 0x0200;

#[derive(Debug, Clone, Copy)]
pub struct Loaded {
    pub start: u16,
    pub bytes: usize,
}

fn hex_byte(s: &str, i: usize) -> Result<u8, String> {
    s.get(i..i + 2)
        .and_then(|h| u8::from_str_radix(h, 16).ok())
        .ok_or_else(|| format!("bad hex at column {}", i + 1))
}

/// KIM-1 paper tape: `;NNAAAADD..DDCCCC`, terminated by a `;00` record.
pub fn parse_paper_tape(text: &str) -> Result<Vec<(u16, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        let Some(rec) = line.strip_prefix(';') else {
            continue;
        };
        let err = |e: String| format!("line {}: {e}", n + 1);
        let count = hex_byte(rec, 0).map_err(err)? as usize;
        if count == 0 {
            break;
        }
        let hi = hex_byte(rec, 2).map_err(err)?;
        let lo = hex_byte(rec, 4).map_err(err)?;
        let mut sum = count as u16 + hi as u16 + lo as u16;
        let mut data = Vec::with_capacity(count);
        for i in 0..count {
            let b = hex_byte(rec, 6 + i * 2).map_err(err)?;
            sum = sum.wrapping_add(b as u16);
            data.push(b);
        }
        let c = 6 + count * 2;
        let check = ((hex_byte(rec, c).map_err(err)? as u16) << 8)
            | hex_byte(rec, c + 2).map_err(err)? as u16;
        if check != sum {
            return Err(err(format!("checksum {check:04X}, expected {sum:04X}")));
        }
        out.push((((hi as u16) << 8) | lo as u16, data));
    }
    Ok(out)
}

/// Intel HEX (data and EOF records).
pub fn parse_intel_hex(text: &str) -> Result<Vec<(u16, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        let Some(rec) = line.strip_prefix(':') else {
            continue;
        };
        let err = |e: String| format!("line {}: {e}", n + 1);
        let len = rec.len() / 2;
        let bytes: Vec<u8> = (0..len)
            .map(|i| hex_byte(rec, i * 2))
            .collect::<Result<_, _>>()
            .map_err(err)?;
        if bytes.len() < 5 || bytes.len() != bytes[0] as usize + 5 {
            return Err(err("bad record length".into()));
        }
        if bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
            return Err(err("bad checksum".into()));
        }
        let addr = ((bytes[1] as u16) << 8) | bytes[2] as u16;
        match bytes[3] {
            0x00 => out.push((addr, bytes[4..4 + bytes[0] as usize].to_vec())),
            0x01 => break,
            _ => {}
        }
    }
    Ok(out)
}

/// Split `name@0300` into the path and an explicit load address.
pub fn split_address(arg: &str) -> (PathBuf, Option<u16>) {
    if let Some((p, a)) = arg.rsplit_once('@')
        && let Ok(addr) = u16::from_str_radix(a.trim_start_matches('$'), 16)
    {
        return (PathBuf::from(p), Some(addr));
    }
    (PathBuf::from(arg), None)
}

/// Load a program into memory and point the monitor at its first byte.
pub fn load_program(kim: &mut Kim, path: &Path, addr: Option<u16>) -> Result<Loaded, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let first = data.iter().find(|b| !b.is_ascii_whitespace()).copied();
    let records = if ext == "ptp" || ext == "pap" || (first == Some(b';') && ext != "bin") {
        parse_paper_tape(&String::from_utf8_lossy(&data))?
    } else if ext == "hex" || ext == "ihx" || (first == Some(b':') && ext != "bin") {
        parse_intel_hex(&String::from_utf8_lossy(&data))?
    } else {
        // Raw binary: address from argument, or from a "name@0300.bin" file name.
        let from_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.rsplit_once('@'))
            .and_then(|(_, a)| u16::from_str_radix(a, 16).ok());
        vec![(addr.or(from_name).unwrap_or(DEFAULT_BIN_ADDR), data)]
    };
    if records.is_empty() {
        return Err(format!("{}: no data records", path.display()));
    }
    let mut bytes = 0;
    for (a, d) in &records {
        for (i, b) in d.iter().enumerate() {
            kim.bus.poke(a.wrapping_add(i as u16), *b);
        }
        bytes += d.len();
    }
    let start = addr.unwrap_or(records[0].0);
    kim.set_point(start);
    Ok(Loaded { start, bytes })
}

/// Look for the monitor ROM. Accepts a 2K image of $1800-$1FFF
/// (`kim1.bin` / `kim.bin`), or `6530-002.bin` ($1C00) with an optional
/// `6530-003.bin` ($1800). Returns the 2K image and where it came from.
pub fn find_rom(extra_dir: Option<&Path>) -> Option<(Vec<u8>, PathBuf)> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = extra_dir {
        dirs.push(d.to_path_buf());
    }
    dirs.push(PathBuf::from("roms"));
    if let Some(d) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(d).join("kim1"));
    } else if let Some(h) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(h).join(".local/share/kim1"));
    }
    for dir in dirs {
        for name in ["kim1.bin", "kim.bin"] {
            if let Ok(d) = std::fs::read(dir.join(name))
                && d.len() == 0x800
            {
                return Some((d, dir.join(name)));
            }
        }
        if let Ok(d002) = std::fs::read(dir.join("6530-002.bin"))
            && d002.len() == 0x400
        {
            let mut rom = vec![0u8; 0x800];
            if let Ok(d003) = std::fs::read(dir.join("6530-003.bin"))
                && d003.len() == 0x400
            {
                rom[..0x400].copy_from_slice(&d003);
            }
            rom[0x400..].copy_from_slice(&d002);
            return Some((rom, dir));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_tape() {
        // 2 bytes A9 01 at $0200: sum = 02+02+00+A9+01 = $00AE
        let r = parse_paper_tape(";020200A90100AE\n;0000010001\n").unwrap();
        assert_eq!(r, vec![(0x0200, vec![0xA9, 0x01])]);
        assert!(parse_paper_tape(";020200A90100AF\n").is_err());
    }

    #[test]
    fn intel_hex() {
        let r = parse_intel_hex(":02020000A90152\n:00000001FF\n").unwrap();
        assert_eq!(r, vec![(0x0200, vec![0xA9, 0x01])]);
    }

    #[test]
    fn address_suffix() {
        assert_eq!(
            split_address("game.bin@0300"),
            (PathBuf::from("game.bin"), Some(0x0300))
        );
        assert_eq!(split_address("game.bin"), (PathBuf::from("game.bin"), None));
    }
}

#[cfg(test)]
mod example_tests {
    use super::*;
    use crate::kim::{KEY_GO, Key};

    #[test]
    fn counter_example_counts() {
        let mut kim = Kim::new(None, false);
        let recs = parse_paper_tape(include_str!("../examples/counter.ptp")).unwrap();
        for (a, d) in recs {
            for (i, b) in d.iter().enumerate() {
                kim.bus.poke(a + i as u16, *b);
            }
        }
        kim.set_point(0x0200);
        kim.key_down(Key::Pad(KEY_GO));
        kim.key_up(Key::Pad(KEY_GO));
        kim.run(1_000_000); // one second
        assert!(!kim.in_monitor(), "{:?}", kim.message);
        let count = kim.bus.peek(0xF9);
        assert!((0x10..0x20).contains(&count), "count {count:02X}");
        let f = kim.display_frame();
        assert!(f[0][0] > 0.5); // leading "0" is lit
    }
}
