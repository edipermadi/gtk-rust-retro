//! Loading programs: Intel HEX (with 8086 segment records) or raw binary.

use crate::machine::Sdk86;
use std::path::{Path, PathBuf};

/// Where raw binaries load unless told otherwise.
pub const DEFAULT_START: (u16, u16) = (0x0000, 0x0100);

#[derive(Debug, Clone, Copy)]
pub struct Loaded {
    pub start: (u16, u16),
    pub bytes: usize,
}

/// A parsed program: (physical address, bytes) records and the start
/// address from a type 03 record, if any.
pub struct Image {
    pub records: Vec<(u32, Vec<u8>)>,
    pub start: Option<(u16, u16)>,
}

fn hex_byte(s: &str, i: usize) -> Result<u8, String> {
    s.get(i..i + 2)
        .and_then(|h| u8::from_str_radix(h, 16).ok())
        .ok_or_else(|| format!("bad hex at column {}", i + 1))
}

/// Intel HEX: data (00), EOF (01), extended segment (02), start segment
/// (03) and extended linear (04) records.
pub fn parse_intel_hex(text: &str) -> Result<Image, String> {
    let mut image = Image {
        records: Vec::new(),
        start: None,
    };
    let mut base = 0u32;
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
        let addr = u16::from_be_bytes([bytes[1], bytes[2]]) as u32;
        let data = &bytes[4..4 + bytes[0] as usize];
        let word = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
        match (bytes[3], data.len()) {
            (0x00, _) => image
                .records
                .push(((base + addr) & 0xF_FFFF, data.to_vec())),
            (0x01, _) => break,
            (0x02, 2) => base = (word(0) as u32) << 4,
            (0x03, 4) => image.start = Some((word(0), word(2))),
            (0x04, 2) => base = (word(0) as u32) << 16,
            _ => {}
        }
    }
    Ok(image)
}

/// Parse `SEG:OFF` or `OFF` (hex).
pub fn parse_seg_off(s: &str) -> Option<(u16, u16)> {
    let s = s.trim_start_matches('$');
    match s.split_once(':') {
        Some((seg, off)) => Some((
            u16::from_str_radix(seg, 16).ok()?,
            u16::from_str_radix(off, 16).ok()?,
        )),
        None => Some((0, u16::from_str_radix(s, 16).ok()?)),
    }
}

/// Split `name@0000:0100` into the path and an explicit load address.
pub fn split_address(arg: &str) -> (PathBuf, Option<(u16, u16)>) {
    if let Some((p, a)) = arg.rsplit_once('@')
        && let Some(addr) = parse_seg_off(a)
    {
        return (PathBuf::from(p), Some(addr));
    }
    (PathBuf::from(arg), None)
}

/// Load a program and set CS:IP to its start.
pub fn load_program(m: &mut Sdk86, path: &Path, at: Option<(u16, u16)>) -> Result<Loaded, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let first = data.iter().find(|b| !b.is_ascii_whitespace()).copied();
    let (records, entry) = if ext == "hex" || ext == "ihx" || (first == Some(b':') && ext != "bin")
    {
        let image = parse_intel_hex(&String::from_utf8_lossy(&data))?;
        (image.records, image.start)
    } else {
        let start = at.unwrap_or(DEFAULT_START);
        let a = crate::cpu::phys(start.0, start.1);
        (vec![(a, data)], Some(start))
    };
    if records.is_empty() {
        return Err(format!("{}: no data records", path.display()));
    }
    let mut bytes = 0;
    for (a, d) in &records {
        let end = *a as usize + d.len();
        if end > m.bus.ram_size {
            return Err(format!(
                "{}: needs RAM up to {:05X} ({}K installed)",
                path.display(),
                end - 1,
                m.bus.ram_size / 1024
            ));
        }
        for (i, b) in d.iter().enumerate() {
            m.bus.poke(a + i as u32, *b);
        }
        bytes += d.len();
    }
    let start = at.or(entry).unwrap_or_else(|| {
        let a = records[0].0;
        ((a >> 4) as u16 & 0xF000, (a & 0xFFFF) as u16)
    });
    m.set_start(start.0, start.1);
    Ok(Loaded { start, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Key;

    #[test]
    fn intel_hex_segments() {
        let text = ":020000020010EC\n:02000000B80046\n:0400000300100020C9\n:00000001FF\n";
        let img = parse_intel_hex(text).unwrap();
        assert_eq!(img.records, vec![(0x100, vec![0xB8, 0x00])]);
        assert_eq!(img.start, Some((0x0010, 0x0020)));
        assert!(parse_intel_hex(":02000000B80047\n").is_err());
    }

    #[test]
    fn address_suffix() {
        assert_eq!(
            split_address("p.bin@0010:0100"),
            (PathBuf::from("p.bin"), Some((0x10, 0x100)))
        );
        assert_eq!(
            split_address("p.bin@200"),
            (PathBuf::from("p.bin"), Some((0, 0x200)))
        );
    }

    fn example(name: &str) -> Sdk86 {
        let mut m = Sdk86::new(0x800);
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        let l = load_program(&mut m, &p, None).unwrap();
        assert_eq!(l.start, (0, 0x100));
        m.key(Key::Hex(2)); // GO
        m.key(Key::Exec);
        m
    }

    #[test]
    fn counter_example_counts_on_the_display() {
        let mut m = example("counter.hex");
        m.run(2_457_600); // one second
        assert!(!m.in_monitor(), "{:?}", m.message);
        let d = m.digits();
        assert_eq!(&d[..4], &[0; 4], "address field blank");
        assert_eq!(&d[4..6], &[0x3F, 0x3F], "{d:02X?}"); // "00.."
        assert_ne!(d[7], 0x3F, "counting: {d:02X?}");
    }

    #[test]
    fn hello_example_greets_and_echoes() {
        let mut m = example("hello.hex");
        m.run(100_000);
        m.bus.rx.extend(b"hi\r");
        m.run(100_000);
        let out = String::from_utf8_lossy(&m.bus.tx);
        assert!(out.contains("SDK-86"), "{out:?}");
        assert!(out.ends_with("hi\r\n"), "{out:?}");
        assert_eq!(&m.digits()[..5], &[0x76, 0x79, 0x38, 0x38, 0x3F]); // HELLO
    }
}
