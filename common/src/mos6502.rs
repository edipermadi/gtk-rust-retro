//! NMOS 6502 CPU core (documented opcodes, decimal mode, cycle counts).
//!
//! Undocumented opcodes are executed as NOPs of the correct length
//! (except the JAM/KIL opcodes, which halt the CPU).

pub const FLAG_C: u8 = 0x01;
pub const FLAG_Z: u8 = 0x02;
pub const FLAG_I: u8 = 0x04;
pub const FLAG_D: u8 = 0x08;
pub const FLAG_B: u8 = 0x10;
pub const FLAG_U: u8 = 0x20;
pub const FLAG_V: u8 = 0x40;
pub const FLAG_N: u8 = 0x80;

pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, value: u8);
}

#[rustfmt::skip]
const CYCLES: [u8; 256] = [
//  0 1 2 3 4 5 6 7 8 9 A B C D E F
    7,6,2,8,3,3,5,5,3,2,2,2,4,4,6,6, // 0
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7, // 1
    6,6,2,8,3,3,5,5,4,2,2,2,4,4,6,6, // 2
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7, // 3
    6,6,2,8,3,3,5,5,3,2,2,2,3,4,6,6, // 4
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7, // 5
    6,6,2,8,3,3,5,5,4,2,2,2,5,4,6,6, // 6
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7, // 7
    2,6,2,6,3,3,3,3,2,2,2,2,4,4,4,4, // 8
    2,6,2,6,4,4,4,4,2,5,2,5,5,5,5,5, // 9
    2,6,2,6,3,3,3,3,2,2,2,2,4,4,4,4, // A
    2,5,2,5,4,4,4,4,2,4,2,4,4,4,4,4, // B
    2,6,2,8,3,3,5,5,2,2,2,2,4,4,6,6, // C
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7, // D
    2,6,2,8,3,3,5,5,2,2,2,2,4,4,6,6, // E
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7, // F
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Imm,
    Zp,
    Zpx,
    Zpy,
    Abs,
    Abx,
    Aby,
    Izx,
    Izy,
}

#[derive(Clone, Debug)]
pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub pc: u16,
    pub p: u8,
    /// Total cycles executed since power on.
    pub cycles: u64,
    nmi_pending: bool,
    /// Level-triggered IRQ input (true = asserted).
    pub irq_line: bool,
    /// Set when a JAM opcode was executed.
    pub jammed: bool,
    extra: u32,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    pub fn new() -> Self {
        Cpu {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xFD,
            pc: 0,
            p: FLAG_U | FLAG_I,
            cycles: 0,
            nmi_pending: false,
            irq_line: false,
            jammed: false,
            extra: 0,
        }
    }

    pub fn reset(&mut self, bus: &mut impl Bus) {
        self.sp = self.sp.wrapping_sub(3);
        self.p |= FLAG_I | FLAG_U;
        self.p &= !FLAG_D;
        self.pc = self.read16(bus, 0xFFFC);
        self.nmi_pending = false;
        self.jammed = false;
        self.cycles += 7;
    }

    /// Signal a falling edge on the NMI line.
    pub fn nmi(&mut self) {
        self.nmi_pending = true;
    }

    /// True if the next `step` will service an interrupt instead of
    /// executing an instruction.
    pub fn interrupt_pending(&self) -> bool {
        self.nmi_pending || (self.irq_line && self.p & FLAG_I == 0)
    }

    /// Drop a pending NMI (the built-in monitor ignores ST while idle).
    pub fn clear_nmi(&mut self) {
        self.nmi_pending = false;
    }

    fn read16(&self, bus: &mut impl Bus, addr: u16) -> u16 {
        let lo = bus.read(addr) as u16;
        let hi = bus.read(addr.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> u8 {
        let v = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    fn fetch16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.fetch(bus) as u16;
        let hi = self.fetch(bus) as u16;
        lo | (hi << 8)
    }

    pub fn push(&mut self, bus: &mut impl Bus, v: u8) {
        bus.write(0x0100 | self.sp as u16, v);
        self.sp = self.sp.wrapping_sub(1);
    }

    pub fn pull(&mut self, bus: &mut impl Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.read(0x0100 | self.sp as u16)
    }

    fn push16(&mut self, bus: &mut impl Bus, v: u16) {
        self.push(bus, (v >> 8) as u8);
        self.push(bus, v as u8);
    }

    fn pull16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.pull(bus) as u16;
        let hi = self.pull(bus) as u16;
        lo | (hi << 8)
    }

    /// Emulate RTS: pull return address and continue after it.
    pub fn do_rts(&mut self, bus: &mut impl Bus) {
        self.pc = self.pull16(bus).wrapping_add(1);
    }

    fn set_zn(&mut self, v: u8) {
        self.p &= !(FLAG_Z | FLAG_N);
        if v == 0 {
            self.p |= FLAG_Z;
        }
        self.p |= v & FLAG_N;
    }

    pub fn set_flags_from(&mut self, v: u8) {
        self.set_zn(v);
    }

    fn flag(&mut self, f: u8, on: bool) {
        if on {
            self.p |= f;
        } else {
            self.p &= !f;
        }
    }

    /// Compute the effective address. Returns (address, page_crossed).
    fn addr(&mut self, bus: &mut impl Bus, mode: Mode) -> (u16, bool) {
        match mode {
            Mode::Imm => {
                let a = self.pc;
                self.pc = self.pc.wrapping_add(1);
                (a, false)
            }
            Mode::Zp => (self.fetch(bus) as u16, false),
            Mode::Zpx => (self.fetch(bus).wrapping_add(self.x) as u16, false),
            Mode::Zpy => (self.fetch(bus).wrapping_add(self.y) as u16, false),
            Mode::Abs => (self.fetch16(bus), false),
            Mode::Abx => {
                let base = self.fetch16(bus);
                let a = base.wrapping_add(self.x as u16);
                (a, (a & 0xFF00) != (base & 0xFF00))
            }
            Mode::Aby => {
                let base = self.fetch16(bus);
                let a = base.wrapping_add(self.y as u16);
                (a, (a & 0xFF00) != (base & 0xFF00))
            }
            Mode::Izx => {
                let zp = self.fetch(bus).wrapping_add(self.x);
                let lo = bus.read(zp as u16) as u16;
                let hi = bus.read(zp.wrapping_add(1) as u16) as u16;
                (lo | (hi << 8), false)
            }
            Mode::Izy => {
                let zp = self.fetch(bus);
                let lo = bus.read(zp as u16) as u16;
                let hi = bus.read(zp.wrapping_add(1) as u16) as u16;
                let base = lo | (hi << 8);
                let a = base.wrapping_add(self.y as u16);
                (a, (a & 0xFF00) != (base & 0xFF00))
            }
        }
    }

    /// Read operand for a read instruction (adds the page-cross penalty).
    fn rd(&mut self, bus: &mut impl Bus, mode: Mode) -> u8 {
        let (a, crossed) = self.addr(bus, mode);
        if crossed {
            self.extra += 1;
        }
        bus.read(a)
    }

    fn adc(&mut self, v: u8) {
        let a = self.a as u16;
        let b = v as u16;
        let c = (self.p & FLAG_C) as u16;
        if self.p & FLAG_D != 0 {
            // NMOS decimal mode: Z from binary result, N/V from intermediate.
            let bin = (a + b + c) as u8;
            let mut lo = (a & 0x0F) + (b & 0x0F) + c;
            if lo > 9 {
                lo += 6;
            }
            let mut hi = (a >> 4) + (b >> 4) + if lo > 0x0F { 1 } else { 0 };
            let inter = ((hi << 4) | (lo & 0x0F)) as u8;
            self.flag(FLAG_Z, bin == 0);
            self.flag(FLAG_N, inter & 0x80 != 0);
            self.flag(FLAG_V, (!(a ^ b) & (a ^ (hi << 4)) & 0x80) != 0);
            if hi > 9 {
                hi += 6;
            }
            self.flag(FLAG_C, hi > 0x0F);
            self.a = ((hi << 4) | (lo & 0x0F)) as u8;
        } else {
            let sum = a + b + c;
            let r = sum as u8;
            self.flag(FLAG_C, sum > 0xFF);
            self.flag(FLAG_V, (!(a ^ b) & (a ^ sum) & 0x80) != 0);
            self.a = r;
            self.set_zn(r);
        }
    }

    fn sbc(&mut self, v: u8) {
        let a = self.a as i16;
        let b = v as i16;
        let borrow = 1 - (self.p & FLAG_C) as i16;
        let diff = a - b - borrow;
        let r = diff as u8;
        // On NMOS all flags come from the binary result.
        self.flag(FLAG_C, diff >= 0);
        self.flag(FLAG_V, ((a ^ b) & (a ^ diff) & 0x80) != 0);
        self.set_zn(r);
        if self.p & FLAG_D != 0 {
            let mut lo = (a & 0x0F) - (b & 0x0F) - borrow;
            let mut hi = (a >> 4) - (b >> 4);
            if lo < 0 {
                lo -= 6;
                hi -= 1;
            }
            if hi < 0 {
                hi -= 6;
            }
            self.a = (((hi << 4) | (lo & 0x0F)) & 0xFF) as u8;
        } else {
            self.a = r;
        }
    }

    fn cmp(&mut self, reg: u8, v: u8) {
        let r = reg.wrapping_sub(v);
        self.flag(FLAG_C, reg >= v);
        self.set_zn(r);
    }

    fn bit(&mut self, v: u8) {
        self.flag(FLAG_Z, self.a & v == 0);
        self.p = (self.p & 0x3F) | (v & 0xC0);
    }

    fn asl(&mut self, v: u8) -> u8 {
        self.flag(FLAG_C, v & 0x80 != 0);
        let r = v << 1;
        self.set_zn(r);
        r
    }

    fn lsr(&mut self, v: u8) -> u8 {
        self.flag(FLAG_C, v & 1 != 0);
        let r = v >> 1;
        self.set_zn(r);
        r
    }

    fn rol(&mut self, v: u8) -> u8 {
        let c = self.p & FLAG_C;
        self.flag(FLAG_C, v & 0x80 != 0);
        let r = (v << 1) | c;
        self.set_zn(r);
        r
    }

    fn ror(&mut self, v: u8) -> u8 {
        let c = (self.p & FLAG_C) << 7;
        self.flag(FLAG_C, v & 1 != 0);
        let r = (v >> 1) | c;
        self.set_zn(r);
        r
    }

    fn rmw(&mut self, bus: &mut impl Bus, mode: Mode, f: fn(&mut Cpu, u8) -> u8) {
        let (a, _) = self.addr(bus, mode);
        let v = bus.read(a);
        bus.write(a, v); // NMOS dummy write
        let r = f(self, v);
        bus.write(a, r);
    }

    fn st(&mut self, bus: &mut impl Bus, mode: Mode, v: u8) {
        let (a, _) = self.addr(bus, mode);
        bus.write(a, v);
    }

    fn branch(&mut self, bus: &mut impl Bus, cond: bool) {
        let off = self.fetch(bus) as i8;
        if cond {
            let target = self.pc.wrapping_add(off as i16 as u16);
            self.extra += if (target & 0xFF00) != (self.pc & 0xFF00) {
                2
            } else {
                1
            };
            self.pc = target;
        }
    }

    fn interrupt(&mut self, bus: &mut impl Bus, vector: u16, brk: bool) {
        self.push16(bus, self.pc);
        let p = if brk {
            self.p | FLAG_B | FLAG_U
        } else {
            (self.p & !FLAG_B) | FLAG_U
        };
        self.push(bus, p);
        self.p |= FLAG_I;
        self.pc = self.read16(bus, vector);
    }

    /// Execute one instruction (or service a pending interrupt).
    /// Returns the number of cycles used.
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        if self.jammed {
            self.cycles += 1;
            return 1;
        }
        if self.nmi_pending {
            self.nmi_pending = false;
            self.interrupt(bus, 0xFFFA, false);
            self.cycles += 7;
            return 7;
        }
        if self.irq_line && self.p & FLAG_I == 0 {
            self.interrupt(bus, 0xFFFE, false);
            self.cycles += 7;
            return 7;
        }

        let op = self.fetch(bus);
        self.extra = 0;
        use Mode::*;

        // Group-1 ALU instructions (cc = 01) share a regular encoding.
        if op & 0x03 == 0x01 {
            let mode = match (op >> 2) & 7 {
                0 => Izx,
                1 => Zp,
                2 => Imm,
                3 => Abs,
                4 => Izy,
                5 => Zpx,
                6 => Aby,
                _ => Abx,
            };
            match op >> 5 {
                0 => {
                    let v = self.rd(bus, mode);
                    self.a |= v;
                    self.set_zn(self.a);
                }
                1 => {
                    let v = self.rd(bus, mode);
                    self.a &= v;
                    self.set_zn(self.a);
                }
                2 => {
                    let v = self.rd(bus, mode);
                    self.a ^= v;
                    self.set_zn(self.a);
                }
                3 => {
                    let v = self.rd(bus, mode);
                    self.adc(v);
                }
                4 => {
                    if mode == Imm {
                        self.pc = self.pc.wrapping_add(1); // $89: NOP #imm
                    } else {
                        self.st(bus, mode, self.a);
                    }
                }
                5 => {
                    let v = self.rd(bus, mode);
                    self.a = v;
                    self.set_zn(v);
                }
                6 => {
                    let v = self.rd(bus, mode);
                    self.cmp(self.a, v);
                }
                _ => {
                    let v = self.rd(bus, mode);
                    self.sbc(v);
                }
            }
            let c = CYCLES[op as usize] as u32 + self.extra;
            self.cycles += c as u64;
            return c;
        }

        match op {
            // --- loads / stores
            0xA2 => {
                let v = self.rd(bus, Imm);
                self.x = v;
                self.set_zn(v);
            }
            0xA6 => {
                let v = self.rd(bus, Zp);
                self.x = v;
                self.set_zn(v);
            }
            0xB6 => {
                let v = self.rd(bus, Zpy);
                self.x = v;
                self.set_zn(v);
            }
            0xAE => {
                let v = self.rd(bus, Abs);
                self.x = v;
                self.set_zn(v);
            }
            0xBE => {
                let v = self.rd(bus, Aby);
                self.x = v;
                self.set_zn(v);
            }
            0xA0 => {
                let v = self.rd(bus, Imm);
                self.y = v;
                self.set_zn(v);
            }
            0xA4 => {
                let v = self.rd(bus, Zp);
                self.y = v;
                self.set_zn(v);
            }
            0xB4 => {
                let v = self.rd(bus, Zpx);
                self.y = v;
                self.set_zn(v);
            }
            0xAC => {
                let v = self.rd(bus, Abs);
                self.y = v;
                self.set_zn(v);
            }
            0xBC => {
                let v = self.rd(bus, Abx);
                self.y = v;
                self.set_zn(v);
            }
            0x86 => self.st(bus, Zp, self.x),
            0x96 => self.st(bus, Zpy, self.x),
            0x8E => self.st(bus, Abs, self.x),
            0x84 => self.st(bus, Zp, self.y),
            0x94 => self.st(bus, Zpx, self.y),
            0x8C => self.st(bus, Abs, self.y),

            // --- compare X / Y, BIT
            0xE0 => {
                let v = self.rd(bus, Imm);
                self.cmp(self.x, v);
            }
            0xE4 => {
                let v = self.rd(bus, Zp);
                self.cmp(self.x, v);
            }
            0xEC => {
                let v = self.rd(bus, Abs);
                self.cmp(self.x, v);
            }
            0xC0 => {
                let v = self.rd(bus, Imm);
                self.cmp(self.y, v);
            }
            0xC4 => {
                let v = self.rd(bus, Zp);
                self.cmp(self.y, v);
            }
            0xCC => {
                let v = self.rd(bus, Abs);
                self.cmp(self.y, v);
            }
            0x24 => {
                let v = self.rd(bus, Zp);
                self.bit(v);
            }
            0x2C => {
                let v = self.rd(bus, Abs);
                self.bit(v);
            }

            // --- shifts / rotates / inc / dec on memory
            0x06 => self.rmw(bus, Zp, Cpu::asl),
            0x16 => self.rmw(bus, Zpx, Cpu::asl),
            0x0E => self.rmw(bus, Abs, Cpu::asl),
            0x1E => self.rmw(bus, Abx, Cpu::asl),
            0x26 => self.rmw(bus, Zp, Cpu::rol),
            0x36 => self.rmw(bus, Zpx, Cpu::rol),
            0x2E => self.rmw(bus, Abs, Cpu::rol),
            0x3E => self.rmw(bus, Abx, Cpu::rol),
            0x46 => self.rmw(bus, Zp, Cpu::lsr),
            0x56 => self.rmw(bus, Zpx, Cpu::lsr),
            0x4E => self.rmw(bus, Abs, Cpu::lsr),
            0x5E => self.rmw(bus, Abx, Cpu::lsr),
            0x66 => self.rmw(bus, Zp, Cpu::ror),
            0x76 => self.rmw(bus, Zpx, Cpu::ror),
            0x6E => self.rmw(bus, Abs, Cpu::ror),
            0x7E => self.rmw(bus, Abx, Cpu::ror),
            0xC6 => self.rmw(bus, Zp, |c, v| {
                let r = v.wrapping_sub(1);
                c.set_zn(r);
                r
            }),
            0xD6 => self.rmw(bus, Zpx, |c, v| {
                let r = v.wrapping_sub(1);
                c.set_zn(r);
                r
            }),
            0xCE => self.rmw(bus, Abs, |c, v| {
                let r = v.wrapping_sub(1);
                c.set_zn(r);
                r
            }),
            0xDE => self.rmw(bus, Abx, |c, v| {
                let r = v.wrapping_sub(1);
                c.set_zn(r);
                r
            }),
            0xE6 => self.rmw(bus, Zp, |c, v| {
                let r = v.wrapping_add(1);
                c.set_zn(r);
                r
            }),
            0xF6 => self.rmw(bus, Zpx, |c, v| {
                let r = v.wrapping_add(1);
                c.set_zn(r);
                r
            }),
            0xEE => self.rmw(bus, Abs, |c, v| {
                let r = v.wrapping_add(1);
                c.set_zn(r);
                r
            }),
            0xFE => self.rmw(bus, Abx, |c, v| {
                let r = v.wrapping_add(1);
                c.set_zn(r);
                r
            }),

            // --- accumulator shifts
            0x0A => self.a = self.asl(self.a),
            0x2A => self.a = self.rol(self.a),
            0x4A => self.a = self.lsr(self.a),
            0x6A => self.a = self.ror(self.a),

            // --- register transfers / inc / dec
            0xAA => {
                self.x = self.a;
                self.set_zn(self.x);
            }
            0x8A => {
                self.a = self.x;
                self.set_zn(self.a);
            }
            0xA8 => {
                self.y = self.a;
                self.set_zn(self.y);
            }
            0x98 => {
                self.a = self.y;
                self.set_zn(self.a);
            }
            0xBA => {
                self.x = self.sp;
                self.set_zn(self.x);
            }
            0x9A => self.sp = self.x,
            0xE8 => {
                self.x = self.x.wrapping_add(1);
                self.set_zn(self.x);
            }
            0xCA => {
                self.x = self.x.wrapping_sub(1);
                self.set_zn(self.x);
            }
            0xC8 => {
                self.y = self.y.wrapping_add(1);
                self.set_zn(self.y);
            }
            0x88 => {
                self.y = self.y.wrapping_sub(1);
                self.set_zn(self.y);
            }

            // --- stack
            0x48 => self.push(bus, self.a),
            0x08 => self.push(bus, self.p | FLAG_B | FLAG_U),
            0x68 => {
                self.a = self.pull(bus);
                self.set_zn(self.a);
            }
            0x28 => {
                self.p = (self.pull(bus) & !FLAG_B) | FLAG_U;
            }

            // --- flags
            0x18 => self.p &= !FLAG_C,
            0x38 => self.p |= FLAG_C,
            0x58 => self.p &= !FLAG_I,
            0x78 => self.p |= FLAG_I,
            0xB8 => self.p &= !FLAG_V,
            0xD8 => self.p &= !FLAG_D,
            0xF8 => self.p |= FLAG_D,

            // --- branches
            0x10 => {
                let c = self.p & FLAG_N == 0;
                self.branch(bus, c);
            }
            0x30 => {
                let c = self.p & FLAG_N != 0;
                self.branch(bus, c);
            }
            0x50 => {
                let c = self.p & FLAG_V == 0;
                self.branch(bus, c);
            }
            0x70 => {
                let c = self.p & FLAG_V != 0;
                self.branch(bus, c);
            }
            0x90 => {
                let c = self.p & FLAG_C == 0;
                self.branch(bus, c);
            }
            0xB0 => {
                let c = self.p & FLAG_C != 0;
                self.branch(bus, c);
            }
            0xD0 => {
                let c = self.p & FLAG_Z == 0;
                self.branch(bus, c);
            }
            0xF0 => {
                let c = self.p & FLAG_Z != 0;
                self.branch(bus, c);
            }

            // --- jumps / subroutines / interrupts
            0x4C => self.pc = self.fetch16(bus),
            0x6C => {
                let ptr = self.fetch16(bus);
                // NMOS bug: the high byte does not cross a page boundary.
                let lo = bus.read(ptr) as u16;
                let hi = bus.read((ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF)) as u16;
                self.pc = lo | (hi << 8);
            }
            0x20 => {
                let target = self.fetch16(bus);
                self.push16(bus, self.pc.wrapping_sub(1));
                self.pc = target;
            }
            0x60 => self.do_rts(bus),
            0x40 => {
                self.p = (self.pull(bus) & !FLAG_B) | FLAG_U;
                self.pc = self.pull16(bus);
            }
            0x00 => {
                self.pc = self.pc.wrapping_add(1);
                self.interrupt(bus, 0xFFFE, true);
            }
            0xEA => {}

            // --- JAM opcodes
            0x02 | 0x12 | 0x22 | 0x32 | 0x42 | 0x52 | 0x62 | 0x72 | 0x92 | 0xB2 | 0xD2 | 0xF2 => {
                self.jammed = true;
                self.pc = self.pc.wrapping_sub(1);
            }

            // --- everything else: undocumented, treated as NOP of proper length
            _ => {
                // Total instruction length, derived from the addressing mode column.
                let len: u16 = match op & 0x1F {
                    0x00 | 0x02 | 0x03 | 0x04 | 0x07 | 0x0B | 0x13 | 0x14 | 0x17 => 2,
                    0x0C | 0x0F | 0x1B | 0x1C | 0x1E | 0x1F => 3,
                    _ => 1,
                };
                self.pc = self.pc.wrapping_add(len - 1);
            }
        }

        let c = CYCLES[op as usize] as u32 + self.extra;
        self.cycles += c as u64;
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ram(Vec<u8>);
    impl Bus for Ram {
        fn read(&mut self, a: u16) -> u8 {
            self.0[a as usize]
        }
        fn write(&mut self, a: u16, v: u8) {
            self.0[a as usize] = v;
        }
    }

    fn run(prog: &[u8], steps: usize) -> (Cpu, Ram) {
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[0x200..0x200 + prog.len()].copy_from_slice(prog);
        let mut cpu = Cpu::new();
        cpu.pc = 0x200;
        for _ in 0..steps {
            cpu.step(&mut ram);
        }
        (cpu, ram)
    }

    #[test]
    fn decimal_add() {
        // SED; CLC; LDA #$58; ADC #$46
        let (c, _) = run(&[0xF8, 0x18, 0xA9, 0x58, 0x69, 0x46], 4);
        assert_eq!(c.a, 0x04);
        assert!(c.p & FLAG_C != 0);
    }

    #[test]
    fn decimal_sub() {
        // SED; SEC; LDA #$40; SBC #$13
        let (c, _) = run(&[0xF8, 0x38, 0xA9, 0x40, 0xE9, 0x13], 4);
        assert_eq!(c.a, 0x27);
        assert!(c.p & FLAG_C != 0);
        // SED; SEC; LDA #$12; SBC #$21 -> $91, borrow
        let (c, _) = run(&[0xF8, 0x38, 0xA9, 0x12, 0xE9, 0x21], 4);
        assert_eq!(c.a, 0x91);
        assert!(c.p & FLAG_C == 0);
    }

    #[test]
    fn binary_overflow() {
        // CLC; LDA #$7F; ADC #$01
        let (c, _) = run(&[0x18, 0xA9, 0x7F, 0x69, 0x01], 3);
        assert_eq!(c.a, 0x80);
        assert!(c.p & FLAG_V != 0);
        assert!(c.p & FLAG_N != 0);
    }

    #[test]
    fn loop_and_subroutine() {
        // LDX #5; loop: JSR sub; DEX; BNE loop; BRK... sub: INC $10; RTS
        let prog = [
            0xA2, 0x05, // 0200 LDX #5
            0x20, 0x0A, 0x02, // 0202 JSR $020A
            0xCA, // 0205 DEX
            0xD0, 0xFA, // 0206 BNE $0202
            0xEA, 0xEA, // 0208
            0xE6, 0x10, // 020A INC $10
            0x60, // 020C RTS
        ];
        let (c, ram) = run(&prog, 1 + 5 * 5);
        assert_eq!(ram.0[0x10], 5);
        assert_eq!(c.x, 0);
        assert_eq!(c.pc, 0x0208);
        assert_eq!(c.sp, 0xFD);
    }

    #[test]
    fn jmp_indirect_page_bug() {
        let mut prog = vec![0x6C, 0xFF, 0x02];
        prog.resize(0x200, 0);
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[0x200..0x203].copy_from_slice(&prog[..3]);
        ram.0[0x02FF] = 0x34;
        ram.0[0x0200] = 0x6C; // high byte comes from $0200, not $0300
        ram.0[0x0300] = 0x99;
        let mut cpu = Cpu::new();
        cpu.pc = 0x200;
        cpu.step(&mut ram);
        assert_eq!(cpu.pc, 0x6C34);
    }

    /// Klaus Dormann's 6502 functional test (decimal mode included). It
    /// isn't distributed here: point M6502_TEST at
    /// `6502_functional_test.bin` (64K image, start at $0400) and run
    /// `cargo test --release -p retro-common -- --ignored`.
    #[test]
    #[ignore]
    fn functional_test() {
        let Ok(path) = std::env::var("M6502_TEST") else {
            eprintln!("M6502_TEST not set; skipping");
            return;
        };
        let image = std::fs::read(path).expect("read the test image");
        let mut ram = Ram(image);
        let mut cpu = Cpu::new();
        cpu.pc = 0x0400;
        loop {
            let pc = cpu.pc;
            cpu.step(&mut ram);
            if cpu.pc == pc {
                // every result, pass or fail, is a jump to itself
                assert_eq!(
                    pc, 0x3469,
                    "trapped at {pc:04X} (test {:02X})",
                    ram.0[0x200]
                );
                break;
            }
        }
    }
}
