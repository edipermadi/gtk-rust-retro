//! Intel 8086 CPU core: every opcode, including the undocumented aliases
//! (60-6F, C0/C1/C8/C9, D6 SALC, the SETMO shifts, POP CS), with 8086
//! flag behaviour. Cycle counts are approximate: base counts from the
//! data sheet plus effective-address time, without bus or queue effects.

pub trait Bus {
    fn read(&mut self, addr: u32) -> u8;
    fn write(&mut self, addr: u32, v: u8);
    fn input(&mut self, port: u16) -> u8;
    fn output(&mut self, port: u16, v: u8);
}

pub const CF: u16 = 0x0001;
pub const PF: u16 = 0x0004;
pub const AF: u16 = 0x0010;
pub const ZF: u16 = 0x0040;
pub const SF: u16 = 0x0080;
pub const TF: u16 = 0x0100;
pub const IF: u16 = 0x0200;
pub const DF: u16 = 0x0400;
pub const OF: u16 = 0x0800;
/// Bits of FLAGS that exist; the rest read as 1 (12-15, 1) or 0 (3, 5).
const FLAGS_USED: u16 = 0x0FD5;
const FLAGS_FIXED: u16 = 0xF002;

// General registers, in instruction encoding order.
pub const AX: usize = 0;
pub const CX: usize = 1;
pub const DX: usize = 2;
pub const BX: usize = 3;
pub const SP: usize = 4;
pub const BP: usize = 5;
pub const SI: usize = 6;
pub const DI: usize = 7;
// Segment registers, in encoding order.
pub const ES: usize = 0;
pub const CS: usize = 1;
pub const SS: usize = 2;
pub const DS: usize = 3;

pub fn phys(seg: u16, off: u16) -> u32 {
    (((seg as u32) << 4) + off as u32) & 0xF_FFFF
}

/// A decoded ModR/M operand.
#[derive(Clone, Copy, Debug)]
struct Modrm {
    reg: usize,
    rm: usize,
    /// Memory operand: segment register index and offset.
    mem: Option<(usize, u16)>,
    /// Effective address calculation time.
    ea: u32,
}

#[derive(Clone, Debug)]
pub struct Cpu {
    pub regs: [u16; 8],
    pub sregs: [u16; 4],
    pub ip: u16,
    pub flags: u16,
    pub halted: bool,
    nmi_pending: bool,
    /// Interrupts and the trap are held off for one instruction after a
    /// segment register load.
    inhibit: bool,
    seg_override: Option<usize>,
    /// REP prefix: Some(true) for REP/REPE, Some(false) for REPNE.
    rep: Option<bool>,
}

impl Default for Cpu {
    fn default() -> Self {
        let mut c = Cpu {
            regs: [0; 8],
            sregs: [0; 4],
            ip: 0,
            flags: FLAGS_FIXED,
            halted: false,
            nmi_pending: false,
            inhibit: false,
            seg_override: None,
            rep: None,
        };
        c.reset();
        c
    }
}

impl Cpu {
    pub fn new() -> Self {
        Self::default()
    }

    /// RESET: start at FFFF:0000 with interrupts off.
    pub fn reset(&mut self) {
        self.sregs = [0, 0xFFFF, 0, 0];
        self.ip = 0;
        self.flags = FLAGS_FIXED;
        self.halted = false;
        self.nmi_pending = false;
        self.inhibit = false;
    }

    /// Raise the NMI line (taken before the next instruction).
    pub fn nmi(&mut self) {
        self.nmi_pending = true;
    }

    pub fn set_flags(&mut self, v: u16) {
        self.flags = (v & FLAGS_USED) | FLAGS_FIXED;
    }

    /// Physical address of the next instruction.
    pub fn pc(&self) -> u32 {
        phys(self.sregs[CS], self.ip)
    }

    fn flag(&self, f: u16) -> bool {
        self.flags & f != 0
    }

    fn set_flag(&mut self, f: u16, v: bool) {
        if v {
            self.flags |= f;
        } else {
            self.flags &= !f;
        }
    }

    pub fn get8(&self, r: usize) -> u8 {
        if r < 4 {
            self.regs[r] as u8
        } else {
            (self.regs[r - 4] >> 8) as u8
        }
    }

    pub fn set8(&mut self, r: usize, v: u8) {
        if r < 4 {
            self.regs[r] = (self.regs[r] & 0xFF00) | v as u16;
        } else {
            self.regs[r - 4] = (self.regs[r - 4] & 0x00FF) | (v as u16) << 8;
        }
    }

    // ---- memory access

    fn rb<B: Bus>(&self, bus: &mut B, seg: usize, off: u16) -> u8 {
        bus.read(phys(self.sregs[seg], off))
    }

    fn rw<B: Bus>(&self, bus: &mut B, seg: usize, off: u16) -> u16 {
        let lo = self.rb(bus, seg, off);
        let hi = self.rb(bus, seg, off.wrapping_add(1));
        u16::from_le_bytes([lo, hi])
    }

    fn wb<B: Bus>(&self, bus: &mut B, seg: usize, off: u16, v: u8) {
        bus.write(phys(self.sregs[seg], off), v);
    }

    fn ww<B: Bus>(&self, bus: &mut B, seg: usize, off: u16, v: u16) {
        let [lo, hi] = v.to_le_bytes();
        self.wb(bus, seg, off, lo);
        self.wb(bus, seg, off.wrapping_add(1), hi);
    }

    fn fetch8<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let v = self.rb(bus, CS, self.ip);
        self.ip = self.ip.wrapping_add(1);
        v
    }

    fn fetch16<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = self.fetch8(bus);
        let hi = self.fetch8(bus);
        u16::from_le_bytes([lo, hi])
    }

    fn push<B: Bus>(&mut self, bus: &mut B, v: u16) {
        self.regs[SP] = self.regs[SP].wrapping_sub(2);
        self.ww(bus, SS, self.regs[SP], v);
    }

    fn pop<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let v = self.rw(bus, SS, self.regs[SP]);
        self.regs[SP] = self.regs[SP].wrapping_add(2);
        v
    }

    fn data_seg(&self) -> usize {
        self.seg_override.unwrap_or(DS)
    }

    // ---- operands

    fn modrm<B: Bus>(&mut self, bus: &mut B) -> Modrm {
        let b = self.fetch8(bus);
        let (md, reg, rm) = (b >> 6, ((b >> 3) & 7) as usize, (b & 7) as usize);
        if md == 3 {
            return Modrm {
                reg,
                rm,
                mem: None,
                ea: 0,
            };
        }
        let r = &self.regs;
        let (base, seg, mut ea) = match rm {
            0 => (r[BX].wrapping_add(r[SI]), DS, 7),
            1 => (r[BX].wrapping_add(r[DI]), DS, 8),
            2 => (r[BP].wrapping_add(r[SI]), SS, 8),
            3 => (r[BP].wrapping_add(r[DI]), SS, 7),
            4 => (r[SI], DS, 5),
            5 => (r[DI], DS, 5),
            6 if md == 0 => (self.fetch16(bus), DS, 6),
            6 => (r[BP], SS, 5),
            _ => (r[BX], DS, 5),
        };
        let disp = match md {
            1 => self.fetch8(bus) as i8 as u16,
            2 => self.fetch16(bus),
            _ => 0,
        };
        if md != 0 {
            ea += 4;
        }
        let seg = match self.seg_override {
            Some(s) => {
                ea += 2;
                s
            }
            None => seg,
        };
        Modrm {
            reg,
            rm,
            mem: Some((seg, base.wrapping_add(disp))),
            ea,
        }
    }

    fn rm8<B: Bus>(&self, bus: &mut B, m: &Modrm) -> u8 {
        match m.mem {
            Some((s, o)) => self.rb(bus, s, o),
            None => self.get8(m.rm),
        }
    }

    fn rm16<B: Bus>(&self, bus: &mut B, m: &Modrm) -> u16 {
        match m.mem {
            Some((s, o)) => self.rw(bus, s, o),
            None => self.regs[m.rm],
        }
    }

    fn set_rm8<B: Bus>(&mut self, bus: &mut B, m: &Modrm, v: u8) {
        match m.mem {
            Some((s, o)) => self.wb(bus, s, o, v),
            None => self.set8(m.rm, v),
        }
    }

    fn set_rm16<B: Bus>(&mut self, bus: &mut B, m: &Modrm, v: u16) {
        match m.mem {
            Some((s, o)) => self.ww(bus, s, o, v),
            None => self.regs[m.rm] = v,
        }
    }

    fn rm<B: Bus>(&self, bus: &mut B, m: &Modrm, word: bool) -> u16 {
        if word {
            self.rm16(bus, m)
        } else {
            self.rm8(bus, m) as u16
        }
    }

    fn set_rm<B: Bus>(&mut self, bus: &mut B, m: &Modrm, word: bool, v: u16) {
        if word {
            self.set_rm16(bus, m, v)
        } else {
            self.set_rm8(bus, m, v as u8)
        }
    }

    fn reg(&self, r: usize, word: bool) -> u16 {
        if word {
            self.regs[r]
        } else {
            self.get8(r) as u16
        }
    }

    fn set_reg(&mut self, r: usize, word: bool, v: u16) {
        if word {
            self.regs[r] = v;
        } else {
            self.set8(r, v as u8);
        }
    }

    /// Cycles for a ModR/M instruction: `reg` with a register operand,
    /// `mem` plus EA time with a memory one.
    fn cost(m: &Modrm, reg: u32, mem: u32) -> u32 {
        if m.mem.is_some() { mem + m.ea } else { reg }
    }

    // ---- ALU

    fn set_szp(&mut self, v: u16, word: bool) {
        let (v, sign) = if word { (v, 0x8000) } else { (v & 0xFF, 0x80) };
        self.set_flag(ZF, v == 0);
        self.set_flag(SF, v & sign != 0);
        self.set_flag(PF, (v as u8).count_ones().is_multiple_of(2));
    }

    /// ALU operation by its 3-bit code: ADD OR ADC SBB AND SUB XOR CMP.
    fn alu(&mut self, op: u8, a: u16, b: u16, word: bool) -> u16 {
        let (mask, sign) = if word {
            (0xFFFFu32, 0x8000u32)
        } else {
            (0xFF, 0x80)
        };
        let (a, b) = (a as u32 & mask, b as u32 & mask);
        let carry = self.flag(CF) as u32;
        let r = match op {
            0 | 2 => {
                let c = if op == 2 { carry } else { 0 };
                let r = a + b + c;
                self.set_flag(CF, r > mask);
                self.set_flag(OF, (r ^ a) & (r ^ b) & sign != 0);
                self.set_flag(AF, (a ^ b ^ r) & 0x10 != 0);
                r
            }
            3 | 5 | 7 => {
                let c = if op == 3 { carry } else { 0 };
                let r = a.wrapping_sub(b).wrapping_sub(c);
                self.set_flag(CF, a < b + c);
                self.set_flag(OF, (a ^ b) & (a ^ r) & sign != 0);
                self.set_flag(AF, (a ^ b ^ r) & 0x10 != 0);
                r
            }
            _ => {
                let r = match op {
                    1 => a | b,
                    4 => a & b,
                    _ => a ^ b,
                };
                self.flags &= !(CF | OF | AF);
                r
            }
        } & mask;
        self.set_szp(r as u16, word);
        r as u16
    }

    fn inc_dec(&mut self, v: u16, dec: bool, word: bool) -> u16 {
        let c = self.flag(CF);
        let r = self.alu(if dec { 5 } else { 0 }, v, 1, word);
        self.set_flag(CF, c);
        r
    }

    /// Shift/rotate group by its 3-bit code: ROL ROR RCL RCR SHL SHR SETMO SAR.
    fn shift(&mut self, op: usize, v: u16, count: u8, word: bool) -> u16 {
        if count == 0 {
            return v;
        }
        let (mask, msb) = if word {
            (0xFFFFu16, 0x8000u16)
        } else {
            (0xFF, 0x80)
        };
        let mut v = v & mask;
        let mut cf = self.flag(CF);
        let mut of = self.flag(OF);
        for _ in 0..count {
            match op {
                0 => {
                    cf = v & msb != 0;
                    v = ((v << 1) | cf as u16) & mask;
                    of = (v & msb != 0) ^ cf;
                }
                1 => {
                    cf = v & 1 != 0;
                    v = (v >> 1) | if cf { msb } else { 0 };
                    of = (v & msb != 0) ^ (v & (msb >> 1) != 0);
                }
                2 => {
                    let c = cf;
                    cf = v & msb != 0;
                    v = ((v << 1) | c as u16) & mask;
                    of = (v & msb != 0) ^ cf;
                }
                3 => {
                    let c = cf;
                    cf = v & 1 != 0;
                    v = (v >> 1) | if c { msb } else { 0 };
                    of = (v & msb != 0) ^ (v & (msb >> 1) != 0);
                }
                4 => {
                    cf = v & msb != 0;
                    v = (v << 1) & mask;
                    of = (v & msb != 0) ^ cf;
                }
                5 => {
                    cf = v & 1 != 0;
                    of = v & msb != 0;
                    v >>= 1;
                }
                6 => {
                    // SETMO: all ones
                    v = mask;
                    cf = false;
                    of = false;
                }
                _ => {
                    cf = v & 1 != 0;
                    v = (v >> 1) | (v & msb);
                    of = false;
                }
            }
        }
        self.set_flag(CF, cf);
        self.set_flag(OF, of);
        if op >= 4 {
            self.set_szp(v, word);
            self.set_flag(AF, false);
        }
        v
    }

    fn cond(&self, n: u8) -> bool {
        let f = |b| self.flag(b);
        let r = match n >> 1 {
            0 => f(OF),
            1 => f(CF),
            2 => f(ZF),
            3 => f(CF) || f(ZF),
            4 => f(SF),
            5 => f(PF),
            6 => f(SF) != f(OF),
            _ => f(ZF) || f(SF) != f(OF),
        };
        r ^ (n & 1 != 0)
    }

    // ---- interrupts

    pub fn interrupt<B: Bus>(&mut self, bus: &mut B, n: u8) {
        self.push(bus, self.flags);
        self.flags &= !(IF | TF);
        self.push(bus, self.sregs[CS]);
        self.push(bus, self.ip);
        let v = n as u32 * 4;
        self.ip = u16::from_le_bytes([bus.read(v), bus.read(v + 1)]);
        self.sregs[CS] = u16::from_le_bytes([bus.read(v + 2), bus.read(v + 3)]);
        self.halted = false;
    }

    /// Undo an interrupt: pop IP, CS and FLAGS, as IRET would.
    pub fn pop_frame<B: Bus>(&mut self, bus: &mut B) {
        self.ip = self.pop(bus);
        self.sregs[CS] = self.pop(bus);
        let f = self.pop(bus);
        self.set_flags(f);
    }

    /// Execute one instruction (with its prefixes) and return the cycles
    /// it took. Takes a pending NMI first; a halted CPU just waits.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> u32 {
        if self.nmi_pending && !self.inhibit {
            self.nmi_pending = false;
            self.interrupt(bus, 2);
            return 50;
        }
        if self.halted {
            return 4;
        }
        let trap = self.flag(TF) && !self.inhibit;
        self.inhibit = false;
        self.seg_override = None;
        self.rep = None;
        let mut cycles = 0;
        let op = loop {
            let op = self.fetch8(bus);
            match op {
                0x26 | 0x2E | 0x36 | 0x3E => self.seg_override = Some(((op >> 3) & 3) as usize),
                0xF2 | 0xF3 => self.rep = Some(op == 0xF3),
                0xF0 | 0xF1 => {}
                _ => break op,
            }
            cycles += 2;
        };
        cycles += self.execute(bus, op);
        if trap && !self.inhibit {
            self.interrupt(bus, 1);
            cycles += 50;
        }
        cycles
    }

    fn execute<B: Bus>(&mut self, bus: &mut B, op: u8) -> u32 {
        let word = op & 1 == 1;
        match op {
            // ALU group: op rm,r / r,rm / acc,imm
            0x00..=0x3F if op & 7 < 6 => {
                let alu = op >> 3;
                match op & 7 {
                    0..=3 => {
                        let to_reg = op & 2 != 0;
                        let m = self.modrm(bus);
                        let r = self.reg(m.reg, word);
                        let v = self.rm(bus, &m, word);
                        let (a, b) = if to_reg { (r, v) } else { (v, r) };
                        let res = self.alu(alu, a, b, word);
                        if alu != 7 {
                            if to_reg {
                                self.set_reg(m.reg, word, res);
                            } else {
                                self.set_rm(bus, &m, word, res);
                            }
                        }
                        let mem = if to_reg || alu == 7 { 9 } else { 16 };
                        Self::cost(&m, 3, mem)
                    }
                    _ => {
                        let imm = if word {
                            self.fetch16(bus)
                        } else {
                            self.fetch8(bus) as u16
                        };
                        let res = self.alu(alu, self.reg(AX, word), imm, word);
                        if alu != 7 {
                            self.set_reg(AX, word, res);
                        }
                        4
                    }
                }
            }
            0x06 | 0x0E | 0x16 | 0x1E => {
                self.push(bus, self.sregs[(op >> 3) as usize]);
                10
            }
            0x07 | 0x0F | 0x17 | 0x1F => {
                self.sregs[(op >> 3) as usize] = self.pop(bus);
                self.inhibit = true;
                8
            }
            0x27 | 0x2F => {
                let (al, cf, af) = (self.get8(AX), self.flag(CF), self.flag(AF));
                let sub = op == 0x2F;
                let adj = |v: u8, d: u8| {
                    if sub {
                        v.wrapping_sub(d)
                    } else {
                        v.wrapping_add(d)
                    }
                };
                let mut v = al;
                let low = (al & 0x0F) > 9 || af;
                if low {
                    v = adj(v, 6);
                }
                self.set_flag(AF, low);
                let limit = if af { 0x9F } else { 0x99 };
                let high = al > limit || cf;
                if high {
                    v = adj(v, 0x60);
                }
                self.set_flag(CF, high);
                self.set8(AX, v);
                self.set_szp(v as u16, false);
                4
            }
            0x37 | 0x3F => {
                let (al, ah) = (self.get8(AX), self.get8(4));
                let adjust = (al & 0x0F) > 9 || self.flag(AF);
                if adjust {
                    if op == 0x37 {
                        self.set8(AX, al.wrapping_add(6));
                        self.set8(4, ah.wrapping_add(1));
                    } else {
                        self.set8(AX, al.wrapping_sub(6));
                        self.set8(4, ah.wrapping_sub(1));
                    }
                }
                self.set_flag(AF, adjust);
                self.set_flag(CF, adjust);
                let al = self.get8(AX) & 0x0F;
                self.set8(AX, al);
                self.set_szp(al as u16, false);
                8
            }
            0x40..=0x4F => {
                let r = (op & 7) as usize;
                self.regs[r] = self.inc_dec(self.regs[r], op >= 0x48, true);
                2
            }
            0x50..=0x57 => {
                let r = (op & 7) as usize;
                if r == SP {
                    // The 8086 pushes the already decremented SP.
                    self.regs[SP] = self.regs[SP].wrapping_sub(2);
                    self.ww(bus, SS, self.regs[SP], self.regs[SP]);
                } else {
                    self.push(bus, self.regs[r]);
                }
                11
            }
            0x58..=0x5F => {
                let v = self.pop(bus);
                self.regs[(op & 7) as usize] = v;
                8
            }
            0x60..=0x7F => {
                let d = self.fetch8(bus) as i8 as u16;
                if self.cond(op & 0x0F) {
                    self.ip = self.ip.wrapping_add(d);
                    16
                } else {
                    4
                }
            }
            0x80..=0x83 => {
                let m = self.modrm(bus);
                let word = op & 1 == 1;
                let v = self.rm(bus, &m, word);
                let imm = match op {
                    0x81 => self.fetch16(bus),
                    0x83 => self.fetch8(bus) as i8 as u16,
                    _ => self.fetch8(bus) as u16,
                };
                let alu = m.reg as u8;
                let res = self.alu(alu, v, imm, word);
                if alu != 7 {
                    self.set_rm(bus, &m, word, res);
                }
                Self::cost(&m, 4, if alu == 7 { 10 } else { 17 })
            }
            0x84 | 0x85 => {
                let m = self.modrm(bus);
                let v = self.rm(bus, &m, word);
                self.alu(4, v, self.reg(m.reg, word), word);
                Self::cost(&m, 3, 9)
            }
            0x86 | 0x87 => {
                let m = self.modrm(bus);
                let v = self.rm(bus, &m, word);
                let r = self.reg(m.reg, word);
                self.set_rm(bus, &m, word, r);
                self.set_reg(m.reg, word, v);
                Self::cost(&m, 4, 17)
            }
            0x88..=0x8B => {
                let m = self.modrm(bus);
                if op & 2 == 0 {
                    let r = self.reg(m.reg, word);
                    self.set_rm(bus, &m, word, r);
                    Self::cost(&m, 2, 9)
                } else {
                    let v = self.rm(bus, &m, word);
                    self.set_reg(m.reg, word, v);
                    Self::cost(&m, 2, 8)
                }
            }
            0x8C => {
                let m = self.modrm(bus);
                self.set_rm16(bus, &m, self.sregs[m.reg & 3]);
                Self::cost(&m, 2, 9)
            }
            0x8D => {
                let m = self.modrm(bus);
                if let Some((_, off)) = m.mem {
                    self.regs[m.reg] = off;
                }
                2 + m.ea
            }
            0x8E => {
                let m = self.modrm(bus);
                self.sregs[m.reg & 3] = self.rm16(bus, &m);
                self.inhibit = true;
                Self::cost(&m, 2, 8)
            }
            0x8F => {
                let m = self.modrm(bus);
                let v = self.pop(bus);
                self.set_rm16(bus, &m, v);
                Self::cost(&m, 8, 17)
            }
            0x90..=0x97 => {
                self.regs.swap(AX, (op & 7) as usize);
                3
            }
            0x98 => {
                self.regs[AX] = self.get8(AX) as i8 as u16;
                2
            }
            0x99 => {
                self.regs[DX] = if self.regs[AX] & 0x8000 != 0 {
                    0xFFFF
                } else {
                    0
                };
                5
            }
            0x9A => {
                let off = self.fetch16(bus);
                let seg = self.fetch16(bus);
                self.push(bus, self.sregs[CS]);
                self.push(bus, self.ip);
                self.sregs[CS] = seg;
                self.ip = off;
                28
            }
            0x9B => 4,
            0x9C => {
                self.push(bus, self.flags);
                10
            }
            0x9D => {
                let v = self.pop(bus);
                self.set_flags(v);
                8
            }
            0x9E => {
                let ah = self.get8(4) as u16;
                self.set_flags((self.flags & 0xFF00) | ah);
                4
            }
            0x9F => {
                self.set8(4, self.flags as u8);
                4
            }
            0xA0..=0xA3 => {
                let off = self.fetch16(bus);
                let seg = self.data_seg();
                match op {
                    0xA0 => {
                        let v = self.rb(bus, seg, off);
                        self.set8(AX, v);
                    }
                    0xA1 => self.regs[AX] = self.rw(bus, seg, off),
                    0xA2 => self.wb(bus, seg, off, self.get8(AX)),
                    _ => self.ww(bus, seg, off, self.regs[AX]),
                }
                10
            }
            0xA4..=0xA7 | 0xAA..=0xAF => self.string_op(bus, op),
            0xA8 | 0xA9 => {
                let imm = if word {
                    self.fetch16(bus)
                } else {
                    self.fetch8(bus) as u16
                };
                self.alu(4, self.reg(AX, word), imm, word);
                4
            }
            0xB0..=0xB7 => {
                let v = self.fetch8(bus);
                self.set8((op & 7) as usize, v);
                4
            }
            0xB8..=0xBF => {
                self.regs[(op & 7) as usize] = self.fetch16(bus);
                4
            }
            0xC0 | 0xC2 => {
                let n = self.fetch16(bus);
                self.ip = self.pop(bus);
                self.regs[SP] = self.regs[SP].wrapping_add(n);
                20
            }
            0xC1 | 0xC3 => {
                self.ip = self.pop(bus);
                16
            }
            0xC4 | 0xC5 => {
                let m = self.modrm(bus);
                if let Some((s, o)) = m.mem {
                    self.regs[m.reg] = self.rw(bus, s, o);
                    let seg = self.rw(bus, s, o.wrapping_add(2));
                    self.sregs[if op == 0xC4 { ES } else { DS }] = seg;
                }
                16 + m.ea
            }
            0xC6 | 0xC7 => {
                let m = self.modrm(bus);
                let v = if word {
                    self.fetch16(bus)
                } else {
                    self.fetch8(bus) as u16
                };
                self.set_rm(bus, &m, word, v);
                Self::cost(&m, 4, 10)
            }
            0xC8 | 0xCA => {
                let n = self.fetch16(bus);
                self.ip = self.pop(bus);
                self.sregs[CS] = self.pop(bus);
                self.regs[SP] = self.regs[SP].wrapping_add(n);
                25
            }
            0xC9 | 0xCB => {
                self.ip = self.pop(bus);
                self.sregs[CS] = self.pop(bus);
                26
            }
            0xCC => {
                self.interrupt(bus, 3);
                52
            }
            0xCD => {
                let n = self.fetch8(bus);
                self.interrupt(bus, n);
                51
            }
            0xCE => {
                if self.flag(OF) {
                    self.interrupt(bus, 4);
                    53
                } else {
                    4
                }
            }
            0xCF => {
                self.ip = self.pop(bus);
                self.sregs[CS] = self.pop(bus);
                let f = self.pop(bus);
                self.set_flags(f);
                24
            }
            0xD0..=0xD3 => {
                let m = self.modrm(bus);
                let v = self.rm(bus, &m, word);
                let by_cl = op & 2 != 0;
                let count = if by_cl { self.get8(CX) } else { 1 };
                // SETMO by CL does nothing when CL is zero, like every shift.
                let r = self.shift(m.reg, v, count, word);
                if count != 0 {
                    self.set_rm(bus, &m, word, r);
                }
                if by_cl {
                    Self::cost(&m, 8, 20) + 4 * count as u32
                } else {
                    Self::cost(&m, 2, 15)
                }
            }
            0xD4 => {
                let n = self.fetch8(bus);
                if n == 0 {
                    self.interrupt(bus, 0);
                    return 83;
                }
                let al = self.get8(AX);
                self.set8(4, al / n);
                self.set8(AX, al % n);
                self.set_szp((al % n) as u16, false);
                83
            }
            0xD5 => {
                let n = self.fetch8(bus);
                let (al, ah) = (self.get8(AX), self.get8(4));
                let r = self.alu(0, al as u16, ah.wrapping_mul(n) as u16, false);
                self.regs[AX] = r & 0xFF;
                60
            }
            0xD6 => {
                self.set8(AX, if self.flag(CF) { 0xFF } else { 0 });
                4
            }
            0xD7 => {
                let off = self.regs[BX].wrapping_add(self.get8(AX) as u16);
                let v = self.rb(bus, self.data_seg(), off);
                self.set8(AX, v);
                11
            }
            0xD8..=0xDF => {
                // ESC: no coprocessor; the operand is decoded and ignored.
                let m = self.modrm(bus);
                Self::cost(&m, 2, 8)
            }
            0xE0..=0xE3 => {
                let d = self.fetch8(bus) as i8 as u16;
                let take = if op == 0xE3 {
                    self.regs[CX] == 0
                } else {
                    self.regs[CX] = self.regs[CX].wrapping_sub(1);
                    let z = self.flag(ZF);
                    self.regs[CX] != 0
                        && match op {
                            0xE0 => !z,
                            0xE1 => z,
                            _ => true,
                        }
                };
                if take {
                    self.ip = self.ip.wrapping_add(d);
                    17
                } else {
                    5
                }
            }
            0xE4 | 0xE5 | 0xEC | 0xED => {
                let port = if op & 8 != 0 {
                    self.regs[DX]
                } else {
                    self.fetch8(bus) as u16
                };
                if word {
                    let lo = bus.input(port);
                    let hi = bus.input(port.wrapping_add(1));
                    self.regs[AX] = u16::from_le_bytes([lo, hi]);
                } else {
                    let v = bus.input(port);
                    self.set8(AX, v);
                }
                10
            }
            0xE6 | 0xE7 | 0xEE | 0xEF => {
                let port = if op & 8 != 0 {
                    self.regs[DX]
                } else {
                    self.fetch8(bus) as u16
                };
                let [lo, hi] = self.regs[AX].to_le_bytes();
                bus.output(port, lo);
                if word {
                    bus.output(port.wrapping_add(1), hi);
                }
                10
            }
            0xE8 => {
                let d = self.fetch16(bus);
                self.push(bus, self.ip);
                self.ip = self.ip.wrapping_add(d);
                19
            }
            0xE9 => {
                let d = self.fetch16(bus);
                self.ip = self.ip.wrapping_add(d);
                15
            }
            0xEA => {
                let off = self.fetch16(bus);
                self.sregs[CS] = self.fetch16(bus);
                self.ip = off;
                15
            }
            0xEB => {
                let d = self.fetch8(bus) as i8 as u16;
                self.ip = self.ip.wrapping_add(d);
                15
            }
            0xF4 => {
                self.halted = true;
                2
            }
            0xF5 => {
                self.flags ^= CF;
                2
            }
            0xF6 | 0xF7 => self.group3(bus, word),
            0xF8 | 0xF9 => {
                self.set_flag(CF, op == 0xF9);
                2
            }
            0xFA | 0xFB => {
                self.set_flag(IF, op == 0xFB);
                2
            }
            0xFC | 0xFD => {
                self.set_flag(DF, op == 0xFD);
                2
            }
            0xFE | 0xFF => self.group45(bus, word),
            // Prefixes are consumed in `step`.
            _ => 2,
        }
    }

    fn string_op<B: Bus>(&mut self, bus: &mut B, op: u8) -> u32 {
        let word = op & 1 == 1;
        let size = if word { 2u16 } else { 1 };
        let delta = if self.flag(DF) {
            size.wrapping_neg()
        } else {
            size
        };
        let src = self.data_seg();
        let mut cycles = if self.rep.is_some() { 9 } else { 0 };
        loop {
            if self.rep.is_some() && self.regs[CX] == 0 {
                break;
            }
            let (si, di) = (self.regs[SI], self.regs[DI]);
            match op {
                0xA4 | 0xA5 => {
                    if word {
                        let v = self.rw(bus, src, si);
                        self.ww(bus, ES, di, v);
                    } else {
                        let v = self.rb(bus, src, si);
                        self.wb(bus, ES, di, v);
                    }
                    self.regs[SI] = si.wrapping_add(delta);
                    self.regs[DI] = di.wrapping_add(delta);
                    cycles += 17;
                }
                0xA6 | 0xA7 => {
                    let (a, b) = if word {
                        (self.rw(bus, src, si), self.rw(bus, ES, di))
                    } else {
                        (self.rb(bus, src, si) as u16, self.rb(bus, ES, di) as u16)
                    };
                    self.alu(7, a, b, word);
                    self.regs[SI] = si.wrapping_add(delta);
                    self.regs[DI] = di.wrapping_add(delta);
                    cycles += 22;
                }
                0xAA | 0xAB => {
                    if word {
                        self.ww(bus, ES, di, self.regs[AX]);
                    } else {
                        self.wb(bus, ES, di, self.get8(AX));
                    }
                    self.regs[DI] = di.wrapping_add(delta);
                    cycles += 10;
                }
                0xAC | 0xAD => {
                    if word {
                        self.regs[AX] = self.rw(bus, src, si);
                    } else {
                        let v = self.rb(bus, src, si);
                        self.set8(AX, v);
                    }
                    self.regs[SI] = si.wrapping_add(delta);
                    cycles += 12;
                }
                _ => {
                    let b = if word {
                        self.rw(bus, ES, di)
                    } else {
                        self.rb(bus, ES, di) as u16
                    };
                    self.alu(7, self.reg(AX, word), b, word);
                    self.regs[DI] = di.wrapping_add(delta);
                    cycles += 15;
                }
            }
            let Some(repz) = self.rep else { break };
            self.regs[CX] = self.regs[CX].wrapping_sub(1);
            if matches!(op, 0xA6 | 0xA7 | 0xAE | 0xAF) && self.flag(ZF) != repz {
                break;
            }
        }
        cycles
    }

    fn group3<B: Bus>(&mut self, bus: &mut B, word: bool) -> u32 {
        let m = self.modrm(bus);
        let v = self.rm(bus, &m, word);
        match m.reg {
            0 | 1 => {
                let imm = if word {
                    self.fetch16(bus)
                } else {
                    self.fetch8(bus) as u16
                };
                self.alu(4, v, imm, word);
                Self::cost(&m, 5, 11)
            }
            2 => {
                self.set_rm(bus, &m, word, !v);
                Self::cost(&m, 3, 16)
            }
            3 => {
                let r = self.alu(5, 0, v, word);
                self.set_rm(bus, &m, word, r);
                Self::cost(&m, 3, 16)
            }
            4 | 5 => {
                let signed = m.reg == 5;
                let high_used = if word {
                    let r = if signed {
                        (self.regs[AX] as i16 as i32 * v as i16 as i32) as u32
                    } else {
                        self.regs[AX] as u32 * v as u32
                    };
                    self.regs[AX] = r as u16;
                    self.regs[DX] = (r >> 16) as u16;
                    if signed {
                        r as i32 != r as u16 as i16 as i32
                    } else {
                        r > 0xFFFF
                    }
                } else {
                    let r = if signed {
                        (self.get8(AX) as i8 as i16 * v as u8 as i8 as i16) as u16
                    } else {
                        self.get8(AX) as u16 * v
                    };
                    self.regs[AX] = r;
                    if signed {
                        r as i16 != r as u8 as i8 as i16
                    } else {
                        r > 0xFF
                    }
                };
                self.set_flag(CF, high_used);
                self.set_flag(OF, high_used);
                let base = match (word, signed) {
                    (false, false) => 74,
                    (false, true) => 90,
                    (true, false) => 126,
                    (true, true) => 140,
                };
                Self::cost(&m, base, base + 6)
            }
            _ => {
                let signed = m.reg == 7;
                let ok = if word {
                    let n = (self.regs[DX] as u32) << 16 | self.regs[AX] as u32;
                    if signed {
                        let (n, d) = (n as i32, v as i16 as i32);
                        if d == 0 {
                            false
                        } else {
                            let (mut q, r) = (n.wrapping_div(d), n.wrapping_rem(d));
                            if self.rep.is_some() {
                                q = -q; // 8086 quirk: REP negates the quotient
                            }
                            let ok = (-32767..=32767).contains(&q);
                            if ok {
                                self.regs[AX] = q as u16;
                                self.regs[DX] = r as u16;
                            }
                            ok
                        }
                    } else if v == 0 || n / v as u32 > 0xFFFF {
                        false
                    } else {
                        self.regs[AX] = (n / v as u32) as u16;
                        self.regs[DX] = (n % v as u32) as u16;
                        true
                    }
                } else {
                    let n = self.regs[AX];
                    if signed {
                        let (n, d) = (n as i16 as i32, v as u8 as i8 as i32);
                        if d == 0 {
                            false
                        } else {
                            let (mut q, r) = (n / d, n % d);
                            if self.rep.is_some() {
                                q = -q;
                            }
                            let ok = (-127..=127).contains(&q);
                            if ok {
                                self.set8(AX, q as u8);
                                self.set8(4, r as u8);
                            }
                            ok
                        }
                    } else if v == 0 || n / v > 0xFF {
                        false
                    } else {
                        self.set8(AX, (n / v) as u8);
                        self.set8(4, (n % v) as u8);
                        true
                    }
                };
                if !ok {
                    self.interrupt(bus, 0);
                }
                let base = match (word, signed) {
                    (false, false) => 85,
                    (false, true) => 106,
                    (true, false) => 153,
                    (true, true) => 174,
                };
                Self::cost(&m, base, base + 6)
            }
        }
    }

    fn group45<B: Bus>(&mut self, bus: &mut B, word: bool) -> u32 {
        let m = self.modrm(bus);
        match (m.reg, word) {
            (0 | 1, _) => {
                let v = self.rm(bus, &m, word);
                let r = self.inc_dec(v, m.reg == 1, word);
                self.set_rm(bus, &m, word, r);
                Self::cost(&m, 3, 15)
            }
            (2, true) => {
                let target = self.rm16(bus, &m);
                self.push(bus, self.ip);
                self.ip = target;
                Self::cost(&m, 16, 21)
            }
            (3, true) | (5, true) => {
                let Some((s, o)) = m.mem else { return 2 };
                let off = self.rw(bus, s, o);
                let seg = self.rw(bus, s, o.wrapping_add(2));
                if m.reg == 3 {
                    self.push(bus, self.sregs[CS]);
                    self.push(bus, self.ip);
                }
                self.sregs[CS] = seg;
                self.ip = off;
                if m.reg == 3 { 37 + m.ea } else { 24 + m.ea }
            }
            (4, true) => {
                self.ip = self.rm16(bus, &m);
                Self::cost(&m, 11, 18)
            }
            (6 | 7, true) => {
                if m.mem.is_none() && m.rm == SP {
                    self.regs[SP] = self.regs[SP].wrapping_sub(2);
                    self.ww(bus, SS, self.regs[SP], self.regs[SP]);
                } else {
                    let v = self.rm16(bus, &m);
                    self.push(bus, v);
                }
                Self::cost(&m, 11, 16)
            }
            // FE /2-7: undefined on the 8086
            _ => 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub struct Ram(pub Vec<u8>);
    impl Bus for Ram {
        fn read(&mut self, a: u32) -> u8 {
            self.0[a as usize]
        }
        fn write(&mut self, a: u32, v: u8) {
            self.0[a as usize] = v;
        }
        fn input(&mut self, _: u16) -> u8 {
            0xFF
        }
        fn output(&mut self, _: u16, _: u8) {}
    }

    fn run(prog: &[u8], steps: usize) -> (Cpu, Ram) {
        let mut ram = Ram(vec![0; 0x10_0000]);
        ram.0[0x100..0x100 + prog.len()].copy_from_slice(prog);
        let mut cpu = Cpu::new();
        cpu.sregs = [0; 4];
        cpu.ip = 0x100;
        cpu.regs[SP] = 0x1000;
        for _ in 0..steps {
            cpu.step(&mut ram);
        }
        (cpu, ram)
    }

    #[test]
    fn reset_vector() {
        let c = Cpu::new();
        assert_eq!(c.pc(), 0xFFFF0);
        assert_eq!(c.flags, 0xF002);
    }

    #[test]
    fn add_and_flags() {
        // MOV AX,7FFFh; ADD AX,1
        let (c, _) = run(&[0xB8, 0xFF, 0x7F, 0x05, 0x01, 0x00], 2);
        assert_eq!(c.regs[AX], 0x8000);
        assert!(c.flag(OF) && c.flag(SF) && c.flag(AF) && !c.flag(CF));
    }

    #[test]
    fn rep_movsb() {
        // MOV SI,200h; MOV DI,300h; MOV CX,4; CLD; REP MOVSB
        let mut prog = vec![
            0xBE, 0x00, 0x02, 0xBF, 0x00, 0x03, 0xB9, 0x04, 0x00, 0xFC, 0xF3, 0xA4,
        ];
        prog.resize(0x100, 0);
        prog.extend_from_slice(b"ABCD");
        let (c, ram) = run(&prog, 5);
        assert_eq!(&ram.0[0x300..0x304], b"ABCD");
        assert_eq!(c.regs[CX], 0);
        assert_eq!(c.regs[SI], 0x204);
    }

    #[test]
    fn call_ret_and_int() {
        // CALL +1; HLT; INT 3 ... vector 3 -> 0000:0200 (IRET)
        let mut ram = Ram(vec![0; 0x10_0000]);
        ram.0[0x100..0x105].copy_from_slice(&[0xE8, 0x01, 0x00, 0xF4, 0xCC]);
        ram.0[0x0C..0x10].copy_from_slice(&[0x00, 0x02, 0x00, 0x00]);
        ram.0[0x200] = 0xCF;
        let mut c = Cpu::new();
        c.sregs = [0; 4];
        c.ip = 0x100;
        c.regs[SP] = 0x1000;
        c.step(&mut ram); // CALL
        assert_eq!((c.ip, c.regs[SP]), (0x104, 0x0FFE));
        c.step(&mut ram); // INT 3
        assert_eq!(c.ip, 0x200);
        c.step(&mut ram); // IRET
        assert_eq!(c.ip, 0x105);
    }

    #[test]
    fn divide_error_interrupts() {
        // MOV BL,0; DIV BL -> INT 0 at 0000:0300
        let mut ram = Ram(vec![0; 0x10_0000]);
        ram.0[0x100..0x104].copy_from_slice(&[0xB3, 0x00, 0xF6, 0xF3]);
        ram.0[0..4].copy_from_slice(&[0x00, 0x03, 0x00, 0x00]);
        let mut c = Cpu::new();
        c.sregs = [0; 4];
        c.ip = 0x100;
        c.regs[SP] = 0x1000;
        c.step(&mut ram);
        c.step(&mut ram);
        assert_eq!(c.ip, 0x300);
        assert_eq!(ram.0[0xFFA], 0x04); // return address after DIV
    }

    #[test]
    fn trap_flag_single_steps() {
        // vector 1 -> 0000:0400; PUSHF with TF via POPF then NOP
        let mut ram = Ram(vec![0; 0x10_0000]);
        // MOV AX,0100h; PUSH AX; POPF; NOP; NOP
        ram.0[0x100..0x107].copy_from_slice(&[0xB8, 0x00, 0x01, 0x50, 0x9D, 0x90, 0x90]);
        ram.0[4..8].copy_from_slice(&[0x00, 0x04, 0x00, 0x00]);
        let mut c = Cpu::new();
        c.sregs = [0; 4];
        c.ip = 0x100;
        c.regs[SP] = 0x1000;
        for _ in 0..3 {
            c.step(&mut ram);
        }
        assert_eq!(c.ip, 0x105); // POPF itself isn't trapped
        c.step(&mut ram); // NOP, then the trap
        assert_eq!(c.ip, 0x400);
        assert!(!c.flag(TF));
    }
}
