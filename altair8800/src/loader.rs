//! Loading programs: Intel HEX or raw binary.

use crate::machine::Altair;
use std::path::{Path, PathBuf};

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

/// Data records as (address, bytes).
pub type Records = Vec<(u16, Vec<u8>)>;

/// Intel HEX data and EOF records. Returns the records and, if present,
/// the start address from a type 03 record.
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

/// Split `name@0100` into the path and an explicit load address.
pub fn split_address(arg: &str) -> (PathBuf, Option<u16>) {
    if let Some((p, a)) = arg.rsplit_once('@')
        && let Ok(addr) = u16::from_str_radix(a.trim_start_matches('$'), 16)
    {
        return (PathBuf::from(p), Some(addr));
    }
    (PathBuf::from(arg), None)
}

/// Load a program into memory and set the CPU's PC to its start.
pub fn load_program(m: &mut Altair, path: &Path, addr: Option<u16>) -> Result<Loaded, String> {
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
        // Raw binary: address from the argument or a "name@0100.bin" file name.
        let from_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.rsplit_once('@'))
            .and_then(|(_, a)| u16::from_str_radix(a, 16).ok());
        (vec![(addr.or(from_name).unwrap_or(0), data)], None)
    };
    if records.is_empty() {
        return Err(format!("{}: no data records", path.display()));
    }
    let mut bytes = 0;
    for (a, d) in &records {
        if *a as usize + d.len() > m.bus.ram_size {
            return Err(format!(
                "{}: needs RAM up to ${:04X}",
                path.display(),
                *a as usize + d.len() - 1
            ));
        }
        for (i, b) in d.iter().enumerate() {
            m.bus.load(a.wrapping_add(i as u16), *b);
        }
        bytes += d.len();
    }
    let start = addr.or(entry).unwrap_or(records[0].0);
    m.set_pc(start);
    Ok(Loaded { start, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel_hex() {
        let (r, s) =
            parse_intel_hex(":020100003E01BE\n:0400000300000100F8\n:00000001FF\n").unwrap();
        assert_eq!(r, vec![(0x0100, vec![0x3E, 0x01])]);
        assert_eq!(s, Some(0x0100));
        assert!(parse_intel_hex(":020100003E01BF\n").is_err());
    }

    #[test]
    fn address_suffix() {
        assert_eq!(
            split_address("prog.bin@0100"),
            (PathBuf::from("prog.bin"), Some(0x0100))
        );
        assert_eq!(split_address("prog.bin"), (PathBuf::from("prog.bin"), None));
    }

    fn example(name: &str) -> Altair {
        let mut m = Altair::new(0x10000);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        load_program(&mut m, &path, None).unwrap();
        m.start();
        m
    }

    #[test]
    fn lights_example_moves_a_bit_on_the_address_lights() {
        let mut m = example("lights.hex");
        let mut brightest = Vec::new();
        for _ in 0..60 {
            m.run(50_000);
            let p = m.panel();
            let (bit, _) = p.addr[8..]
                .iter()
                .enumerate()
                .fold(
                    (0, 0.0),
                    |best, (i, &l)| if l > best.1 { (i + 8, l) } else { best },
                );
            if brightest.last() != Some(&bit) {
                brightest.push(bit);
            }
        }
        assert!(brightest.len() >= 4, "{brightest:?}");
        assert!(
            brightest.windows(2).all(|w| w[1] == w[0] + 1 || w[1] == 8),
            "{brightest:?}"
        );
    }

    #[test]
    fn echo_example_echoes_on_the_2sio() {
        let mut m = example("echo.hex");
        m.bus.rx.extend(b"hi\r");
        m.run(200_000);
        let out = String::from_utf8_lossy(&m.bus.tx);
        assert!(out.contains("ALTAIR"), "{out:?}");
        assert!(out.ends_with("hi\r\n"), "{out:?}");
    }
}
