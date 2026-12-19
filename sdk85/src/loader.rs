//! Loading programs: Intel HEX or raw binary.

use crate::machine::Sdk85;
use std::path::{Path, PathBuf};

/// Where raw binaries load: the start of the 8155 RAM.
pub const DEFAULT_ADDR: u16 = 0x2000;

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

/// Split `name@2000` into the path and an explicit load address.
pub fn split_address(arg: &str) -> (PathBuf, Option<u16>) {
    if let Some((p, a)) = arg.rsplit_once('@')
        && let Ok(addr) = u16::from_str_radix(a.trim_start_matches('$'), 16)
    {
        return (PathBuf::from(p), Some(addr));
    }
    (PathBuf::from(arg), None)
}

/// Load a program into RAM and set PC to its start.
pub fn load_program(m: &mut Sdk85, path: &Path, addr: Option<u16>) -> Result<Loaded, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let first = data.iter().find(|b| !b.is_ascii_whitespace()).copied();
    let (records, entry) = if ext == "hex" || ext == "ihx" || (first == Some(b':') && ext != "bin")
    {
        parse_intel_hex(&String::from_utf8_lossy(&data))?
    } else {
        (vec![(addr.unwrap_or(DEFAULT_ADDR), data)], None)
    };
    if records.is_empty() {
        return Err(format!("{}: no data records", path.display()));
    }
    let mut bytes = 0;
    for (a, d) in &records {
        for i in 0..d.len() {
            let at = a.wrapping_add(i as u16);
            if !m.bus.is_ram(at) {
                return Err(format!(
                    "{}: byte at {at:04X} is outside RAM (2000-20FF, or 2800-28FF with --expand)",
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Key;

    #[test]
    fn intel_hex() {
        let (r, s) =
            parse_intel_hex(":0220000076C99F\n:0400000300002000D9\n:00000001FF\n").unwrap();
        assert_eq!(r, vec![(0x2000, vec![0x76, 0xC9])]);
        assert_eq!(s, Some(0x2000));
    }

    #[test]
    fn rejects_programs_outside_ram() {
        let mut m = Sdk85::new(false);
        let dir = std::env::temp_dir().join(format!("sdk85-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("big.bin");
        std::fs::write(&p, vec![0u8; 0x101]).unwrap();
        assert!(load_program(&mut m, &p, None).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    fn example(name: &str) -> Sdk85 {
        let mut m = Sdk85::new(false);
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        let l = load_program(&mut m, &p, None).unwrap();
        assert_eq!(l.start, 0x2000);
        m.key(Key::Go);
        m.key(Key::Exec);
        m
    }

    #[test]
    fn counter_example() {
        let mut m = example("counter.hex");
        m.run(3_072_000);
        assert!(!m.in_monitor(), "{:?}", m.message);
        let d = m.digits();
        assert_eq!(
            &d[..4],
            &[0x7F, 0x3F, 0x7F, 0x6D],
            "8085 in the address field"
        );
        assert_eq!(d[4], 0x3F);
        assert!(d[5] != 0x3F && d[5] != 0, "counting: {d:02X?}");
    }

    #[test]
    fn keys_example() {
        let mut m = example("keys.hex");
        m.run(10_000);
        m.key(Key::Hex(0xA));
        m.run(10_000);
        m.key(Key::Next);
        m.run(10_000);
        let d = m.digits();
        assert_eq!(&d[..4], &[0x3F, 0x3F, 0x3F, 0x5B], "two keys");
        assert_eq!(&d[4..], &[0x06, 0x06], "NEXT is 11");
    }

    #[test]
    fn spin_example_drives_the_8279_and_sod() {
        let mut m = example("spin.hex");
        let mut seen = Vec::new();
        let mut sod = false;
        for _ in 0..30 {
            m.run(100_000);
            sod |= m.cpu.sod;
            if seen.last() != Some(&m.digits()[0]) {
                seen.push(m.digits()[0]);
            }
        }
        assert!(seen.len() >= 6, "{seen:02X?}");
        assert!(m.digits().iter().all(|&d| d == m.digits()[0]));
        assert!(sod);
    }
}
