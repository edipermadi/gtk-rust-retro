//! A two-pass 6502 assembler and a disassembler (documented opcodes).
//!
//! Source syntax, close to most 6502 assemblers of the era:
//!
//! ```text
//!         *= $0200            ; or .ORG $0200 / ORG $0200
//! COUNT   = $10               ; or COUNT EQU $10
//! start:  LDX #COUNT          ; labels take an optional colon
//! loop    LDA msg,X
//!         JSR OUTCH
//!         DEX
//!         BNE loop
//!         RTS
//! msg     .BYTE "HI", $0D, 0  ; also .WORD, .TEXT, .DS n
//!         .END start          ; optional; names the start address
//! ```
//!
//! Numbers are `$hex`, `%binary`, decimal or `'c'`. Expressions take
//! `+ - * / & | ^`, unary `-`, `<` (low byte), `>` (high byte), `*` (the
//! current address) and brackets `[ ]` or `( )`. Mnemonics, directives
//! and registers are case-insensitive; labels are not. A label at the
//! start of a line needs no colon. Zero-page addressing is used whenever
//! the operand is known to fit in pass 1.

use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Imp,
    Acc,
    Imm,
    Zp,
    ZpX,
    ZpY,
    Abs,
    AbsX,
    AbsY,
    Ind,
    IndX,
    IndY,
    Rel,
}

impl Mode {
    /// Operand bytes after the opcode.
    pub fn operand_len(self) -> u16 {
        match self {
            Mode::Imp | Mode::Acc => 0,
            Mode::Abs | Mode::AbsX | Mode::AbsY | Mode::Ind => 2,
            _ => 1,
        }
    }
}

use Mode::*;

#[rustfmt::skip]
const OPS: [(&str, Mode, u8); 151] = [
    ("ADC",Imm,0x69),("ADC",Zp,0x65),("ADC",ZpX,0x75),("ADC",Abs,0x6D),("ADC",AbsX,0x7D),("ADC",AbsY,0x79),("ADC",IndX,0x61),("ADC",IndY,0x71),
    ("AND",Imm,0x29),("AND",Zp,0x25),("AND",ZpX,0x35),("AND",Abs,0x2D),("AND",AbsX,0x3D),("AND",AbsY,0x39),("AND",IndX,0x21),("AND",IndY,0x31),
    ("ASL",Acc,0x0A),("ASL",Zp,0x06),("ASL",ZpX,0x16),("ASL",Abs,0x0E),("ASL",AbsX,0x1E),
    ("BCC",Rel,0x90),("BCS",Rel,0xB0),("BEQ",Rel,0xF0),("BMI",Rel,0x30),
    ("BNE",Rel,0xD0),("BPL",Rel,0x10),("BVC",Rel,0x50),("BVS",Rel,0x70),
    ("BIT",Zp,0x24),("BIT",Abs,0x2C),
    ("BRK",Imp,0x00),("CLC",Imp,0x18),("CLD",Imp,0xD8),("CLI",Imp,0x58),("CLV",Imp,0xB8),
    ("CMP",Imm,0xC9),("CMP",Zp,0xC5),("CMP",ZpX,0xD5),("CMP",Abs,0xCD),("CMP",AbsX,0xDD),("CMP",AbsY,0xD9),("CMP",IndX,0xC1),("CMP",IndY,0xD1),
    ("CPX",Imm,0xE0),("CPX",Zp,0xE4),("CPX",Abs,0xEC),
    ("CPY",Imm,0xC0),("CPY",Zp,0xC4),("CPY",Abs,0xCC),
    ("DEC",Zp,0xC6),("DEC",ZpX,0xD6),("DEC",Abs,0xCE),("DEC",AbsX,0xDE),
    ("DEX",Imp,0xCA),("DEY",Imp,0x88),
    ("EOR",Imm,0x49),("EOR",Zp,0x45),("EOR",ZpX,0x55),("EOR",Abs,0x4D),("EOR",AbsX,0x5D),("EOR",AbsY,0x59),("EOR",IndX,0x41),("EOR",IndY,0x51),
    ("INC",Zp,0xE6),("INC",ZpX,0xF6),("INC",Abs,0xEE),("INC",AbsX,0xFE),
    ("INX",Imp,0xE8),("INY",Imp,0xC8),
    ("JMP",Abs,0x4C),("JMP",Ind,0x6C),("JSR",Abs,0x20),
    ("LDA",Imm,0xA9),("LDA",Zp,0xA5),("LDA",ZpX,0xB5),("LDA",Abs,0xAD),("LDA",AbsX,0xBD),("LDA",AbsY,0xB9),("LDA",IndX,0xA1),("LDA",IndY,0xB1),
    ("LDX",Imm,0xA2),("LDX",Zp,0xA6),("LDX",ZpY,0xB6),("LDX",Abs,0xAE),("LDX",AbsY,0xBE),
    ("LDY",Imm,0xA0),("LDY",Zp,0xA4),("LDY",ZpX,0xB4),("LDY",Abs,0xAC),("LDY",AbsX,0xBC),
    ("LSR",Acc,0x4A),("LSR",Zp,0x46),("LSR",ZpX,0x56),("LSR",Abs,0x4E),("LSR",AbsX,0x5E),
    ("NOP",Imp,0xEA),
    ("ORA",Imm,0x09),("ORA",Zp,0x05),("ORA",ZpX,0x15),("ORA",Abs,0x0D),("ORA",AbsX,0x1D),("ORA",AbsY,0x19),("ORA",IndX,0x01),("ORA",IndY,0x11),
    ("PHA",Imp,0x48),("PHP",Imp,0x08),("PLA",Imp,0x68),("PLP",Imp,0x28),
    ("ROL",Acc,0x2A),("ROL",Zp,0x26),("ROL",ZpX,0x36),("ROL",Abs,0x2E),("ROL",AbsX,0x3E),
    ("ROR",Acc,0x6A),("ROR",Zp,0x66),("ROR",ZpX,0x76),("ROR",Abs,0x6E),("ROR",AbsX,0x7E),
    ("RTI",Imp,0x40),("RTS",Imp,0x60),
    ("SBC",Imm,0xE9),("SBC",Zp,0xE5),("SBC",ZpX,0xF5),("SBC",Abs,0xED),("SBC",AbsX,0xFD),("SBC",AbsY,0xF9),("SBC",IndX,0xE1),("SBC",IndY,0xF1),
    ("SEC",Imp,0x38),("SED",Imp,0xF8),("SEI",Imp,0x78),
    ("STA",Zp,0x85),("STA",ZpX,0x95),("STA",Abs,0x8D),("STA",AbsX,0x9D),("STA",AbsY,0x99),("STA",IndX,0x81),("STA",IndY,0x91),
    ("STX",Zp,0x86),("STX",ZpY,0x96),("STX",Abs,0x8E),
    ("STY",Zp,0x84),("STY",ZpX,0x94),("STY",Abs,0x8C),
    ("TAX",Imp,0xAA),("TAY",Imp,0xA8),("TSX",Imp,0xBA),("TXA",Imp,0x8A),("TXS",Imp,0x9A),("TYA",Imp,0x98),
];

/// The mnemonic and mode of every documented opcode.
pub fn decode(op: u8) -> Option<(&'static str, Mode)> {
    static TABLE: OnceLock<[Option<(&'static str, Mode)>; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [None; 256];
        for (m, mode, code) in OPS {
            t[code as usize] = Some((m, mode));
        }
        t
    })[op as usize]
}

fn opcode(mnemonic: &str, mode: Mode) -> Option<u8> {
    OPS.iter()
        .find(|(m, md, _)| *m == mnemonic && *md == mode)
        .map(|o| o.2)
}

fn is_mnemonic(s: &str) -> bool {
    OPS.iter().any(|(m, _, _)| *m == s)
}

// ---------------------------------------------------------------- disassembler

/// One disassembled instruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub addr: u16,
    pub bytes: Vec<u8>,
    /// e.g. `LDA #$00` or `JSR SCANDS`.
    pub text: String,
}

impl Line {
    /// `0200  A9 00     LDA #$00`
    pub fn format(&self) -> String {
        let hex: Vec<String> = self.bytes.iter().map(|b| format!("{b:02X}")).collect();
        format!("{:04X}  {:<9} {}", self.addr, hex.join(" "), self.text)
    }
}

/// Disassemble the instruction at `addr`. `name` gives a symbol for an
/// address, if there is one. Unknown opcodes become `.BYTE $xx`.
pub fn disassemble(
    read: &mut dyn FnMut(u16) -> u8,
    addr: u16,
    name: &dyn Fn(u16) -> Option<String>,
) -> Line {
    let op = read(addr);
    let Some((m, mode)) = decode(op) else {
        return Line {
            addr,
            bytes: vec![op],
            text: format!(".BYTE ${op:02X}"),
        };
    };
    let bytes: Vec<u8> = (0..=mode.operand_len())
        .map(|i| read(addr.wrapping_add(i)))
        .collect();
    let b1 = *bytes.get(1).unwrap_or(&0);
    let word = u16::from_le_bytes([b1, *bytes.get(2).unwrap_or(&0)]);
    let zp = |v: u8| name(v as u16).unwrap_or_else(|| format!("${v:02X}"));
    let abs = |v: u16| name(v).unwrap_or_else(|| format!("${v:04X}"));
    let operand = match mode {
        Imp => String::new(),
        Acc => "A".into(),
        Imm => format!("#${b1:02X}"),
        Zp => zp(b1),
        ZpX => format!("{},X", zp(b1)),
        ZpY => format!("{},Y", zp(b1)),
        Abs => abs(word),
        AbsX => format!("{},X", abs(word)),
        AbsY => format!("{},Y", abs(word)),
        Ind => format!("({})", abs(word)),
        IndX => format!("({},X)", zp(b1)),
        IndY => format!("({}),Y", zp(b1)),
        Rel => abs(addr.wrapping_add(2).wrapping_add(b1 as i8 as u16)),
    };
    let text = if operand.is_empty() {
        m.to_string()
    } else {
        format!("{m} {operand}")
    };
    Line { addr, bytes, text }
}

/// `count` instructions from `addr`.
pub fn disassemble_range(
    read: &mut dyn FnMut(u16) -> u8,
    mut addr: u16,
    count: usize,
    name: &dyn Fn(u16) -> Option<String>,
) -> Vec<Line> {
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let l = disassemble(read, addr, name);
        addr = addr.wrapping_add(l.bytes.len() as u16);
        out.push(l);
    }
    out
}

// ---------------------------------------------------------------- assembler

/// The result of assembling a source file.
#[derive(Clone, Debug, Default)]
pub struct Assembly {
    /// Code and data as (address, bytes), in source order.
    pub chunks: Vec<(u16, Vec<u8>)>,
    /// Address, bytes and source of every line.
    pub listing: String,
    /// Symbols the source defined (not the predefined ones).
    pub symbols: BTreeMap<String, u16>,
    /// The symbols that label code or data (not `=` constants).
    pub labels: BTreeMap<String, u16>,
    /// From `.END label`, else the first address assembled.
    pub start: Option<u16>,
}

impl Assembly {
    pub fn bytes(&self) -> usize {
        self.chunks.iter().map(|c| c.1.len()).sum()
    }
}

/// Split off a comment, minding quotes.
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, ';') => return &line[..i],
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
    }
    line
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_' || f == '.' || f == '@')
        && c.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '@')
}

fn directive(s: &str) -> Option<&'static str> {
    let u = s.trim_start_matches('.').to_ascii_uppercase();
    Some(match u.as_str() {
        "ORG" => "ORG",
        "BYTE" | "DB" | "DFB" | "FCB" | "BYT" => "BYTE",
        "WORD" | "DW" | "FDB" | "ADDR" => "WORD",
        "TEXT" | "ASC" | "ASCII" => "TEXT",
        "DS" | "RES" | "BLKB" | "RMB" => "DS",
        "END" => "END",
        "EQU" => "EQU",
        _ => return None,
    })
}

/// A source line taken apart.
#[derive(Debug, Default)]
struct Stmt {
    label: Option<String>,
    /// Upper-case mnemonic or directive name.
    op: Option<String>,
    operand: String,
}

fn parse_stmt(raw: &str) -> Result<Stmt, String> {
    let line = strip_comment(raw).trim_end();
    let mut st = Stmt::default();
    if line.trim().is_empty() {
        return Ok(st);
    }
    let t = line.trim_start();
    // `*= expr` and `* = expr`
    if let Some(rest) = t.strip_prefix('*')
        && let Some(e) = rest.trim_start().strip_prefix('=')
    {
        st.op = Some("ORG".into());
        st.operand = e.trim().to_string();
        return Ok(st);
    }
    let starts_in_col0 = !line.starts_with([' ', '\t']);
    let (first, rest) = split_word(t);
    let mut rest = rest;
    // `NAME=expr` with no spaces
    if let Some((name, e)) = first.split_once('=')
        && is_ident(name)
    {
        st.label = Some(name.to_string());
        st.op = Some("EQU".into());
        st.operand = format!("{e}{rest}").trim().to_string();
        return Ok(st);
    }
    let upper = first.to_ascii_uppercase();
    let label = if let Some(l) = first.strip_suffix(':') {
        Some(l)
    } else if starts_in_col0 && !is_mnemonic(&upper) && directive(first).is_none() {
        Some(first)
    } else {
        None
    };
    let op_word = match label {
        Some(l) => {
            if !is_ident(l) {
                return Err(format!("bad label {l}"));
            }
            st.label = Some(l.to_string());
            let (w, r) = split_word(rest);
            rest = r;
            w
        }
        None => first,
    };
    if op_word.is_empty() {
        return Ok(st);
    }
    if op_word == "=" {
        st.op = Some("EQU".into());
    } else if let Some(e) = op_word.strip_prefix('=') {
        st.op = Some("EQU".into());
        st.operand = format!("{e} {rest}").trim().to_string();
        return Ok(st);
    } else if let Some(d) = directive(op_word) {
        st.op = Some(d.into());
    } else {
        let u = op_word.to_ascii_uppercase();
        if !is_mnemonic(&u) {
            return Err(format!("unknown instruction {op_word}"));
        }
        st.op = Some(u);
    }
    st.operand = rest.trim().to_string();
    Ok(st)
}

fn split_word(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find([' ', '\t']) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

/// Values known so far. `None` from `eval` means "not defined yet".
struct Ctx<'a> {
    symbols: &'a BTreeMap<String, u16>,
    predefined: &'a dyn Fn(&str) -> Option<u16>,
    pc: u16,
    /// In the final pass every symbol must exist.
    last_pass: bool,
}

impl Ctx<'_> {
    fn lookup(&self, name: &str) -> Result<Option<i64>, String> {
        if let Some(v) = self.symbols.get(name) {
            return Ok(Some(*v as i64));
        }
        if let Some(v) = (self.predefined)(name) {
            return Ok(Some(v as i64));
        }
        if self.last_pass {
            Err(format!("undefined symbol {name}"))
        } else {
            Ok(None)
        }
    }

    fn eval(&self, s: &str) -> Result<Option<i64>, String> {
        let mut p = Parser {
            s: s.as_bytes(),
            i: 0,
            ctx: self,
        };
        let v = p.expr(0)?;
        p.skip_ws();
        if p.i != p.s.len() {
            return Err(format!("unexpected {} in {s}", &s[p.i..]));
        }
        Ok(v)
    }
}

struct Parser<'a, 'c> {
    s: &'a [u8],
    i: usize,
    ctx: &'a Ctx<'c>,
}

impl Parser<'_, '_> {
    fn skip_ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.s.get(self.i).copied()
    }

    /// Precedence climbing: | ^ & + - * /
    fn expr(&mut self, min: u8) -> Result<Option<i64>, String> {
        let mut lhs = self.unary()?;
        while let Some(op) = self.peek() {
            let prec = match op {
                b'|' => 1,
                b'^' => 2,
                b'&' => 3,
                b'+' | b'-' => 4,
                b'*' | b'/' => 5,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.i += 1;
            let rhs = self.expr(prec + 1)?;
            lhs = match (lhs, rhs) {
                (Some(a), Some(b)) => Some(match op {
                    b'|' => a | b,
                    b'^' => a ^ b,
                    b'&' => a & b,
                    b'+' => a + b,
                    b'-' => a - b,
                    b'*' => a * b,
                    _ if b == 0 => return Err("division by zero".into()),
                    _ => a / b,
                }),
                _ => None,
            };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Option<i64>, String> {
        match self.peek() {
            Some(b'-') => {
                self.i += 1;
                Ok(self.unary()?.map(|v| -v))
            }
            Some(b'<') => {
                self.i += 1;
                Ok(self.unary()?.map(|v| v & 0xFF))
            }
            Some(b'>') => {
                self.i += 1;
                Ok(self.unary()?.map(|v| (v >> 8) & 0xFF))
            }
            Some(open @ (b'(' | b'[')) => {
                self.i += 1;
                let v = self.expr(0)?;
                let close = if open == b'(' { b')' } else { b']' };
                if self.peek() != Some(close) {
                    return Err(format!("missing {}", close as char));
                }
                self.i += 1;
                Ok(v)
            }
            _ => self.atom(),
        }
    }

    fn atom(&mut self) -> Result<Option<i64>, String> {
        let s = self.s;
        let start = self.i;
        let take = |p: &mut Self, f: &dyn Fn(u8) -> bool| {
            let b = p.i;
            while s.get(p.i).is_some_and(|&c| f(c)) {
                p.i += 1;
            }
            std::str::from_utf8(&s[b..p.i]).unwrap_or("")
        };
        let num = |t: &str, radix| {
            i64::from_str_radix(t, radix)
                .map(Some)
                .map_err(|_| format!("bad number {}", String::from_utf8_lossy(&s[start..])))
        };
        match s.get(self.i).copied() {
            Some(b'$') => {
                self.i += 1;
                num(take(self, &|c| c.is_ascii_hexdigit()), 16)
            }
            Some(b'%') => {
                self.i += 1;
                num(take(self, &|c| c == b'0' || c == b'1'), 2)
            }
            Some(b'\'') => {
                let c = *s.get(self.i + 1).ok_or("bad character constant")?;
                self.i += 2;
                if s.get(self.i) == Some(&b'\'') {
                    self.i += 1;
                }
                Ok(Some(c as i64))
            }
            Some(b'*') => {
                self.i += 1;
                Ok(Some(self.ctx.pc as i64))
            }
            Some(c) if c.is_ascii_digit() => num(take(self, &|c| c.is_ascii_digit()), 10),
            Some(c) if c.is_ascii_alphabetic() || c == b'_' || c == b'.' || c == b'@' => {
                let name = take(self, &|c| {
                    c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'@'
                });
                self.ctx.lookup(name)
            }
            _ => Err(format!(
                "expected a value at {}",
                String::from_utf8_lossy(&s[start..]).trim()
            )),
        }
    }
}

/// How an operand is written, before choosing zero page or absolute.
#[derive(Debug, PartialEq, Eq)]
enum Shape<'a> {
    None,
    Acc,
    Imm(&'a str),
    Plain(&'a str),
    X(&'a str),
    Y(&'a str),
    Ind(&'a str),
    IndX(&'a str),
    IndY(&'a str),
}

fn shape(op: &str, jmp: bool) -> Shape<'_> {
    let s = op.trim();
    let u = s.to_ascii_uppercase();
    if s.is_empty() {
        return Shape::None;
    }
    if u == "A" {
        return Shape::Acc;
    }
    if let Some(e) = s.strip_prefix('#') {
        return Shape::Imm(e.trim());
    }
    let strip_suffix = |suf: &str| {
        u.ends_with(suf)
            .then(|| s[..s.len() - suf.len()].trim_end())
    };
    if s.starts_with('(') {
        if let Some(inner) = strip_suffix(",Y").and_then(|t| t.strip_suffix(')')) {
            return Shape::IndY(inner[1..].trim());
        }
        let compact: String = u.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.ends_with(",X)") {
            let close = s.rfind(')').unwrap_or(s.len());
            let comma = s[..close].rfind(',').unwrap_or(close);
            return Shape::IndX(s[1..comma].trim());
        }
        if jmp && s.ends_with(')') {
            return Shape::Ind(s[1..s.len() - 1].trim());
        }
    }
    if let Some(e) = strip_suffix(",X") {
        return Shape::X(e.trim());
    }
    if let Some(e) = strip_suffix(",Y") {
        return Shape::Y(e.trim());
    }
    Shape::Plain(s)
}

/// Bytes for one instruction. `zp_hint` is the pass-1 choice: Some(true)
/// for zero page, Some(false) for absolute, None to decide now.
fn encode(
    m: &str,
    operand: &str,
    ctx: &Ctx,
    zp_hint: Option<bool>,
) -> Result<(Vec<u8>, bool), String> {
    let sh = shape(operand, m == "JMP");
    let val = |e: &str| ctx.eval(e);
    let fits = |v: Option<i64>| v.is_some_and(|v| (0..=0xFF).contains(&v));
    let pick = |zp_mode: Mode, abs_mode: Mode, v: Option<i64>| -> Option<(Mode, bool)> {
        let zp_ok = opcode(m, zp_mode).is_some();
        let want_zp = zp_hint.unwrap_or(fits(v)) && zp_ok;
        if want_zp {
            Some((zp_mode, true))
        } else if opcode(m, abs_mode).is_some() {
            Some((abs_mode, false))
        } else if zp_ok {
            Some((zp_mode, true))
        } else {
            None
        }
    };
    let (mode, v, zp) = match sh {
        Shape::None if opcode(m, Imp).is_some() => (Imp, None, false),
        Shape::None | Shape::Acc if opcode(m, Acc).is_some() => (Acc, None, false),
        Shape::Imm(e) => (Imm, val(e)?, false),
        Shape::Plain(e) if opcode(m, Rel).is_some() => (Rel, val(e)?, false),
        Shape::Plain(e) => {
            let v = val(e)?;
            let (md, zp) = pick(Zp, Abs, v).ok_or("no such addressing mode")?;
            (md, v, zp)
        }
        Shape::X(e) => {
            let v = val(e)?;
            let (md, zp) = pick(ZpX, AbsX, v).ok_or("no such addressing mode")?;
            (md, v, zp)
        }
        Shape::Y(e) => {
            let v = val(e)?;
            let (md, zp) = pick(ZpY, AbsY, v).ok_or("no such addressing mode")?;
            (md, v, zp)
        }
        Shape::Ind(e) => (Ind, val(e)?, false),
        Shape::IndX(e) => (IndX, val(e)?, true),
        Shape::IndY(e) => (IndY, val(e)?, true),
        _ => return Err(format!("{m} takes an operand")),
    };
    let code = opcode(m, mode).ok_or_else(|| format!("{m} has no {mode:?} addressing mode"))?;
    let mut out = vec![code];
    let v = v.unwrap_or(0);
    match mode {
        Imp | Acc => {}
        Imm => {
            if ctx.last_pass && !(-128..=255).contains(&v) {
                return Err(format!("immediate value {v} doesn't fit a byte"));
            }
            out.push(v as u8);
        }
        Rel => {
            let off = v - (ctx.pc as i64 + 2);
            if ctx.last_pass && !(-128..=127).contains(&off) {
                return Err(format!("branch out of range ({off} bytes)"));
            }
            out.push(off as u8);
        }
        Zp | ZpX | ZpY | IndX | IndY => {
            if ctx.last_pass && !(0..=0xFF).contains(&v) {
                return Err(format!("${v:X} isn't a zero-page address"));
            }
            out.push(v as u8);
        }
        Abs | AbsX | AbsY | Ind => {
            if ctx.last_pass && !(-0x8000..=0xFFFF).contains(&v) {
                return Err(format!("${v:X} isn't a 16-bit address"));
            }
            out.extend((v as u16).to_le_bytes());
        }
    }
    Ok((out, zp))
}

/// Comma-separated items, minding quotes.
fn split_items(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut quote = None;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (None, '"') => quote = Some(c),
            (None, '\'') if s[i + 1..].chars().nth(1) == Some('\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, ',') => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out.retain(|i| !i.is_empty());
    out
}

fn data_bytes(op: &str, operand: &str, ctx: &Ctx) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for item in split_items(operand) {
        if let Some(text) = item.strip_prefix('"') {
            let text = text.strip_suffix('"').ok_or("unterminated string")?;
            if op == "WORD" {
                return Err("strings go in .BYTE or .TEXT".into());
            }
            out.extend(text.bytes());
            continue;
        }
        let v = ctx.eval(item)?.unwrap_or(0);
        if op == "WORD" {
            out.extend((v as u16).to_le_bytes());
        } else {
            if ctx.last_pass && !(-128..=255).contains(&v) {
                return Err(format!("{item} doesn't fit a byte"));
            }
            out.push(v as u8);
        }
    }
    Ok(out)
}

/// What one statement does, applied by `assemble` once the context's
/// borrow of the symbol table has ended.
#[derive(Default)]
struct Effects {
    equ: Option<(String, u16)>,
    /// A new address (ORG, DS).
    jump: Option<u16>,
    /// From END: the start address, if it named one.
    end: Option<Option<u16>>,
    zp: Option<bool>,
    out: Vec<u8>,
}

fn exec(st: &Stmt, ctx: &Ctx, zp_hint: Option<bool>) -> Result<Effects, String> {
    let mut fx = Effects::default();
    match st.op.as_deref() {
        None => {}
        Some("EQU") => {
            let name = st.label.as_ref().ok_or("= needs a name")?;
            match ctx.eval(&st.operand)? {
                Some(v) => fx.equ = Some((name.clone(), v as u16)),
                None if ctx.last_pass => return Err(format!("can't work out {name}")),
                None => {}
            }
        }
        Some("ORG") => {
            let v = ctx
                .eval(&st.operand)?
                .ok_or("ORG needs a value known in pass 1")?;
            fx.jump = Some(v as u16);
        }
        Some("END") => {
            fx.end = Some(if st.operand.is_empty() {
                None
            } else {
                ctx.eval(&st.operand)?.map(|v| v as u16)
            });
        }
        Some("DS") => {
            let v = ctx
                .eval(&st.operand)?
                .ok_or("DS needs a size known in pass 1")?;
            fx.jump = Some(ctx.pc.wrapping_add(v as u16));
        }
        Some("WORD") => fx.out = data_bytes("WORD", &st.operand, ctx)?,
        Some("BYTE" | "TEXT") => fx.out = data_bytes("BYTE", &st.operand, ctx)?,
        Some(m) => {
            let (bytes, zp) = encode(m, &st.operand, ctx, zp_hint)?;
            fx.zp = Some(zp);
            fx.out = bytes;
        }
    }
    Ok(fx)
}

/// Assemble a whole source. `predefined` names addresses the source may
/// use without defining (the machine's monitor routines, for example);
/// the source's own definitions win. Errors carry line numbers.
pub fn assemble(
    src: &str,
    predefined: &dyn Fn(&str) -> Option<u16>,
) -> Result<Assembly, Vec<String>> {
    let lines: Vec<&str> = src.lines().collect();
    let mut stmts = Vec::with_capacity(lines.len());
    let mut errors = Vec::new();
    for (n, l) in lines.iter().enumerate() {
        match parse_stmt(l) {
            Ok(s) => stmts.push(s),
            Err(e) => {
                errors.push(format!("line {}: {e}", n + 1));
                stmts.push(Stmt::default());
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut symbols = BTreeMap::new();
    let mut zp_hints: Vec<Option<bool>> = vec![None; stmts.len()];
    let mut twice = std::collections::BTreeSet::new();
    let mut result = Assembly::default();
    for pass in 1..=2 {
        let last_pass = pass == 2;
        let mut pc: u16 = 0;
        let mut chunk: Option<(u16, Vec<u8>)> = None;
        let mut listing = String::new();
        let mut start = None;
        let mut first_addr = None;
        for (n, st) in stmts.iter().enumerate() {
            let err = |e: String| format!("line {}: {e}", n + 1);
            let line_pc = pc;
            let mut out = Vec::new();
            let op = st.op.as_deref();
            // labels (equates are handled with their value below)
            if let Some(l) = &st.label
                && op != Some("EQU")
            {
                if !last_pass && symbols.contains_key(l) {
                    errors.push(err(format!("{l} is defined twice")));
                    twice.insert(l.clone());
                }
                if last_pass && !twice.contains(l) && symbols.get(l) != Some(&pc) {
                    errors.push(err(format!("{l} moved between passes")));
                }
                symbols.insert(l.clone(), pc);
                result.labels.insert(l.clone(), pc);
            }
            let ctx = Ctx {
                symbols: &symbols,
                predefined,
                pc,
                last_pass,
            };
            let r = exec(st, &ctx, zp_hints[n]);
            match r {
                Ok(fx) => {
                    if let Some((name, v)) = fx.equ {
                        symbols.insert(name, v);
                    }
                    if let Some(zp) = fx.zp {
                        zp_hints[n] = Some(zp);
                    }
                    if let Some(s) = fx.end {
                        start = s;
                    }
                    if let Some(new_pc) = fx.jump {
                        pc = new_pc;
                        if let Some(c) = chunk.take()
                            && !c.1.is_empty()
                        {
                            result.chunks.push(c);
                        }
                    }
                    out = fx.out;
                }
                Err(e) => {
                    if last_pass || !e.contains("undefined") {
                        errors.push(err(e));
                    }
                }
            }
            if !out.is_empty() {
                first_addr.get_or_insert(line_pc);
                match &mut chunk {
                    Some((a, d)) if a.wrapping_add(d.len() as u16) == line_pc => d.extend(&out),
                    _ => {
                        if let Some(c) = chunk.take()
                            && !c.1.is_empty()
                        {
                            result.chunks.push(c);
                        }
                        chunk = Some((line_pc, out.clone()));
                    }
                }
                pc = pc.wrapping_add(out.len() as u16);
            }
            if last_pass {
                let src = lines[n];
                let mut hex = out.chunks(3);
                let first: Vec<String> = hex
                    .next()
                    .unwrap_or(&[])
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect();
                let addr = if out.is_empty() && op != Some("ORG") && st.label.is_none() {
                    "    ".to_string()
                } else if op == Some("EQU") {
                    st.label
                        .as_ref()
                        .and_then(|l| symbols.get(l))
                        .map(|v| format!("{v:04X}"))
                        .unwrap_or_default()
                } else if op == Some("ORG") {
                    format!("{pc:04X}")
                } else {
                    format!("{line_pc:04X}")
                };
                listing += format!("{addr}  {:<9} {src}\n", first.join(" ")).trim_end();
                listing.push('\n');
                for (i, more) in hex.enumerate() {
                    let h: Vec<String> = more.iter().map(|b| format!("{b:02X}")).collect();
                    listing += &format!(
                        "{:04X}  {}\n",
                        line_pc.wrapping_add(3 * (i as u16 + 1)),
                        h.join(" ")
                    );
                }
            }
            if op == Some("END") {
                break;
            }
        }
        if let Some(c) = chunk.take()
            && !c.1.is_empty()
        {
            result.chunks.push(c);
        }
        if last_pass && !errors.is_empty() {
            // pass 1 and pass 2 may both report a line: once each, in order
            let line_no = |e: &String| {
                e.strip_prefix("line ")
                    .and_then(|r| r.split(':').next())
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0)
            };
            // the first complaint about a line is the useful one
            errors.sort_by_key(line_no);
            errors.dedup_by_key(|e| line_no(e));
            return Err(errors);
        }
        if last_pass {
            result.listing = listing;
            result.start = start.or(first_addr);
        } else {
            result.chunks.clear();
        }
    }
    result.symbols = symbols;
    Ok(result)
}

/// Assemble one instruction at `pc` (for a line assembler). `name`
/// resolves symbols.
pub fn assemble_line(
    line: &str,
    pc: u16,
    name: &dyn Fn(&str) -> Option<u16>,
) -> Result<Vec<u8>, String> {
    let st = parse_stmt(&format!(" {line}"))?;
    let symbols = BTreeMap::new();
    let ctx = Ctx {
        symbols: &symbols,
        predefined: name,
        pc,
        last_pass: true,
    };
    match st.op.as_deref() {
        None => Err("nothing to assemble".into()),
        Some("BYTE") | Some("TEXT") => data_bytes("BYTE", &st.operand, &ctx),
        Some("WORD") => data_bytes("WORD", &st.operand, &ctx),
        Some("ORG" | "EQU" | "END" | "DS") => Err("directives need a source file".into()),
        Some(m) => encode(m, &st.operand, &ctx, None).map(|r| r.0),
    }
}

// ---------------------------------------------------------------------------
// Syntax colouring

/// What a piece of a line is, for syntax colouring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    /// Spaces and punctuation.
    Plain,
    /// The `>` that marks the current instruction.
    Marker,
    /// A listing's address column.
    Address,
    /// A listing's byte column.
    Bytes,
    Label,
    Mnemonic,
    /// `.BYTE`, `EQU`, `*=` and the like.
    Directive,
    /// Numbers, with `#` for immediate.
    Number,
    /// Strings and character constants.
    Text,
    /// A name used in an operand.
    Symbol,
    /// `A`, `X` or `Y` in an operand.
    Register,
    Comment,
}

/// Split one line of source into pieces to colour. The pieces put
/// together give back the line.
pub fn highlight(line: &str) -> Vec<(Tok, &str)> {
    let mut out: Vec<(Tok, &str)> = Vec::new();
    let b = line.as_bytes();
    let mut i = 0;
    let mut seen_op = false;
    let mut first_word = true;
    while i < b.len() {
        let c = b[i];
        let start = i;
        let tok = match c {
            b' ' | b'\t' => {
                while i < b.len() && matches!(b[i], b' ' | b'\t') {
                    i += 1;
                }
                Tok::Plain
            }
            b';' => {
                i = b.len();
                Tok::Comment
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += 1;
                }
                i = (i + 1).min(b.len());
                Tok::Text
            }
            b'\'' => {
                // 'c' or 'c
                i += 1;
                if i < b.len() {
                    i += line[i..].chars().next().map_or(1, char::len_utf8);
                }
                if i < b.len() && b[i] == b'\'' {
                    i += 1;
                }
                Tok::Text
            }
            b'#' => {
                i += 1;
                Tok::Number
            }
            b'$' | b'%' | b'0'..=b'9' => {
                i += 1;
                while i < b.len() && b[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                Tok::Number
            }
            b'*' | b'=' if !seen_op => {
                // `*=`, `* =` or `NAME = ...`
                i += 1;
                seen_op = c == b'=';
                Tok::Directive
            }
            _ if c.is_ascii_alphabetic() || c == b'_' || c == b'.' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.')
                {
                    i += 1;
                }
                let word = &line[start..i];
                let colon = i < b.len() && b[i] == b':';
                let t = if seen_op {
                    if matches!(word.to_ascii_uppercase().as_str(), "A" | "X" | "Y") {
                        Tok::Register
                    } else {
                        Tok::Symbol
                    }
                } else if colon || (first_word && start == 0 && !is_word_op(word)) {
                    i += colon as usize;
                    Tok::Label
                } else if is_mnemonic(&word.to_ascii_uppercase()) {
                    seen_op = true;
                    Tok::Mnemonic
                } else if directive(word).is_some() {
                    seen_op = true;
                    Tok::Directive
                } else {
                    // a name before `=` or `EQU`
                    Tok::Label
                };
                first_word = false;
                t
            }
            _ => {
                i += line[i..].chars().next().map_or(1, char::len_utf8);
                Tok::Plain
            }
        };
        match out.last_mut() {
            // pieces are next to each other, so a run of one kind joins up
            Some((t, s)) if *t == tok && tok != Tok::Label => *s = &line[start - s.len()..i],
            _ => out.push((tok, &line[start..i])),
        }
    }
    out
}

fn is_word_op(word: &str) -> bool {
    is_mnemonic(&word.to_ascii_uppercase()) || directive(word).is_some()
}

/// Colour a listing line: the address, the bytes, then from column
/// `src_col` the source. A `>` before the address is a [`Tok::Marker`].
pub fn highlight_listing(line: &str, src_col: usize) -> Vec<(Tok, &str)> {
    let mut out: Vec<(Tok, &str)> = Vec::new();
    let mut split = src_col.min(line.len());
    while !line.is_char_boundary(split) {
        split -= 1;
    }
    let (head, src) = line.split_at(split);
    let mut i = 0;
    let hb = head.as_bytes();
    let mut first = true;
    while i < hb.len() {
        let start = i;
        let tok = if hb[i] == b'>' {
            i += 1;
            Tok::Marker
        } else if hb[i] == b' ' {
            while i < hb.len() && hb[i] == b' ' {
                i += 1;
            }
            Tok::Plain
        } else {
            while i < hb.len() && hb[i] != b' ' {
                i += 1;
            }
            let t = if first { Tok::Address } else { Tok::Bytes };
            first = false;
            t
        };
        match out.last_mut() {
            Some((Tok::Bytes, s)) if tok == Tok::Bytes || (tok == Tok::Plain && i < hb.len()) => {
                // keep "A9 00" as one piece
                *s = &head[start - s.len()..i];
            }
            _ => out.push((tok, &head[start..i])),
        }
    }
    out.extend(highlight(src));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<u16> {
        None
    }

    #[test]
    fn every_opcode_round_trips() {
        // disassemble each documented opcode and assemble the text again
        for (_, mode, code) in OPS {
            let mut mem = [code, 0x12, 0x34];
            if mode == Rel {
                mem[1] = 0xFB;
            }
            let line = disassemble(&mut |a| mem[a as usize - 0x200], 0x200, &|_| None);
            assert_eq!(
                line.bytes.len() as u16,
                mode.operand_len() + 1,
                "{}",
                line.text
            );
            // zero-page forms stay zero page; absolute ones need a value
            // that doesn't fit in a byte, which $3412 is
            let back = assemble_line(&line.text, 0x200, &none).unwrap();
            assert_eq!(back, line.bytes, "{}", line.text);
        }
    }

    #[test]
    fn decodes_and_names() {
        let mem = [0x20, 0x1F, 0x1F, 0xD0, 0xFE, 0x02];
        let names = |a: u16| (a == 0x1F1F).then(|| "SCANDS".to_string());
        let lines = disassemble_range(&mut |a| mem[(a - 0x200) as usize], 0x200, 3, &names);
        assert_eq!(lines[0].format(), "0200  20 1F 1F  JSR SCANDS");
        assert_eq!(lines[1].format(), "0203  D0 FE     BNE $0203");
        assert_eq!(lines[2].format(), "0205  02        .BYTE $02");
    }

    #[test]
    fn a_small_program() {
        let src = "\
; count down on the display
        *= $0200
COUNT   = 10
start:  LDX #COUNT      ; X counts
loop    STX $F9
        JSR SCANDS
        DEX
        BNE loop
        JMP (vector)
vector  .WORD start
msg     .BYTE \"Hi\", $0D, 'x', <start, >start
        .DS 2
after   NOP
        .END start
";
        let scands = |n: &str| (n == "SCANDS").then_some(0x1F1F);
        let a = assemble(src, &scands).unwrap();
        assert_eq!(
            a.chunks,
            vec![
                (
                    0x200,
                    vec![
                        0xA2, 10, 0x86, 0xF9, 0x20, 0x1F, 0x1F, 0xCA, 0xD0, 0xF8, 0x6C, 0x0D, 0x02,
                        0x00, 0x02, b'H', b'i', 0x0D, b'x', 0x00, 0x02
                    ]
                ),
                (0x217, vec![0xEA]),
            ]
        );
        assert_eq!(a.start, Some(0x200));
        assert_eq!(a.symbols["loop"], 0x202);
        assert_eq!(a.symbols["after"], 0x217);
        assert_eq!(a.symbols["COUNT"], 10);
        assert!(!a.labels.contains_key("COUNT") && a.labels["loop"] == 0x202);
        assert!(
            a.listing.contains("0200  A2 0A     start:  LDX #COUNT"),
            "{}",
            a.listing
        );
        assert!(a.listing.contains("020F  48 69 0D  msg"), "{}", a.listing);
        assert!(a.listing.contains("0212  78 00 02"), "{}", a.listing);
    }

    #[test]
    fn forward_references_and_zero_page() {
        // `var` is unknown in pass 1, so its uses stay absolute
        let src = " *=$300\n LDA var\n LDA $10\n LDA $10,X\n LDX $10,Y\n LDA $1234,Y\nvar = $20\n";
        let a = assemble(src, &none).unwrap();
        assert_eq!(
            a.chunks[0].1,
            vec![
                0xAD, 0x20, 0x00, 0xA5, 0x10, 0xB5, 0x10, 0xB6, 0x10, 0xB9, 0x34, 0x12
            ]
        );
    }

    #[test]
    fn indirect_modes_and_expressions() {
        let a = assemble(
            " *=$10\nptr .WORD 0\n LDA (ptr),Y\n STA (ptr,X)\n LDA #[ptr+1]*2\n LDA #-1\n LDA #%1010\n ASL\n ROL A\n",
            &none,
        )
        .unwrap();
        assert_eq!(
            a.chunks[0].1,
            vec![
                0, 0, 0xB1, 0x10, 0x81, 0x10, 0xA9, 0x22, 0xA9, 0xFF, 0xA9, 0x0A, 0x0A, 0x2A
            ]
        );
    }

    #[test]
    fn errors_name_the_line() {
        let e = assemble(" *=$200\n LDA #300\n FOO\n BNE far\n", &none).unwrap_err();
        assert_eq!(e, vec!["line 3: unknown instruction FOO"]);
        let e = assemble(" *=$200\n LDA #300\n BNE far\n", &none).unwrap_err();
        assert_eq!(
            e,
            vec![
                "line 2: immediate value 300 doesn't fit a byte",
                "line 3: undefined symbol far"
            ]
        );
        let e = assemble(" *=$200\nhere BNE there\n .DS 200\nthere RTS\n", &none).unwrap_err();
        assert!(e[0].starts_with("line 2: branch out of range"), "{e:?}");
        let e = assemble("x NOP\nx NOP\n", &none).unwrap_err();
        assert_eq!(e, vec!["line 2: x is defined twice"]);
        // errors from both passes come together, in line order
        let e = assemble(" *=$200\n LDA #300\n JMP (x,Y)\n", &none).unwrap_err();
        assert_eq!(e.len(), 2, "{e:?}");
        assert!(
            e[0].starts_with("line 2:") && e[1].starts_with("line 3: unexpected ,Y"),
            "{e:?}"
        );
    }

    fn kinds<'a>(spans: &[(Tok, &'a str)]) -> Vec<(Tok, &'a str)> {
        spans
            .iter()
            .filter(|(t, _)| *t != Tok::Plain)
            .copied()
            .collect()
    }

    #[test]
    fn highlighting() {
        use Tok::*;
        let line = "loop:  LDA (ptr),Y   ; next \"byte\"";
        let h = highlight(line);
        assert_eq!(h.iter().map(|p| p.1).collect::<String>(), line);
        assert_eq!(
            kinds(&h),
            vec![
                (Label, "loop:"),
                (Mnemonic, "LDA"),
                (Symbol, "ptr"),
                (Register, "Y"),
                (Comment, "; next \"byte\""),
            ]
        );
        assert_eq!(
            kinds(&highlight("DELAY = $E0")),
            vec![(Label, "DELAY"), (Directive, "="), (Number, "$E0")]
        );
        assert_eq!(
            kinds(&highlight("        *= $0200")),
            vec![(Directive, "*="), (Number, "$0200")]
        );
        assert_eq!(
            kinds(&highlight("msg .TEXT \"HI;\",'x',13")),
            vec![
                (Label, "msg"),
                (Directive, ".TEXT"),
                (Text, "\"HI;\""),
                (Text, "'x'"),
                (Number, "13"),
            ]
        );
        assert_eq!(
            kinds(&highlight(" STA *+2,X")),
            vec![(Mnemonic, "STA"), (Number, "2"), (Register, "X")]
        );
        assert_eq!(
            kinds(&highlight(" LDA #<start")),
            vec![(Mnemonic, "LDA"), (Number, "#"), (Symbol, "start")]
        );
        assert_eq!(
            kinds(&highlight("x EQU 5")),
            vec![(Label, "x"), (Directive, "EQU"), (Number, "5")]
        );
        assert_eq!(
            kinds(&highlight_listing(">0200  A9 00     LDA #$00", 17)),
            vec![
                (Marker, ">"),
                (Address, "0200"),
                (Bytes, "A9 00"),
                (Mnemonic, "LDA"),
                (Number, "#$00"),
            ]
        );
        assert_eq!(
            kinds(&highlight_listing("0203", 16)),
            vec![(Address, "0203")]
        );
    }

    #[test]
    fn highlighting_covers_every_line() {
        // every disassembled instruction, and some awkward text
        let none = |_| None;
        for op in 0..=255u8 {
            let mem = [op, 0x34, 0x12];
            let l = disassemble(&mut |a| mem[a as usize % 3], 0, &none).format();
            let h = highlight_listing(&l, 16);
            assert_eq!(h.iter().map(|p| p.1).collect::<String>(), l);
            assert!(
                h.iter()
                    .any(|p| matches!(p.0, Tok::Mnemonic | Tok::Directive)),
                "{l}"
            );
        }
        for s in ["'", "\"", "é ;ü", "a:b", "*", "=", "  'é", "$", "#"] {
            let h = highlight(s);
            assert_eq!(h.iter().map(|p| p.1).collect::<String>(), s);
            let h = highlight_listing(s, 1);
            assert_eq!(h.iter().map(|p| p.1).collect::<String>(), s);
        }
    }

    #[test]
    fn line_assembler() {
        let n = |s: &str| (s == "OUTCH").then_some(0x1EA0);
        assert_eq!(
            assemble_line("jsr OUTCH", 0, &n).unwrap(),
            vec![0x20, 0xA0, 0x1E]
        );
        assert_eq!(
            assemble_line("BEQ $0200", 0x210, &n).unwrap(),
            vec![0xF0, 0xEE]
        );
        assert_eq!(assemble_line(".byte 1,2", 0, &n).unwrap(), vec![1, 2]);
        assert!(assemble_line("STX $1234,X", 0, &n).is_err());
    }
}
