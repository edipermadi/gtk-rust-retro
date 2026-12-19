//! Intel 8085 CPU core: the 8080 instruction set with 8085 timings and
//! flags, RIM/SIM, the 8085 interrupts (TRAP, RST 7.5, 6.5, 5.5 with their
//! masks), and the undocumented 8085 instructions (DSUB, ARHL, RDEL, LDHI,
//! LDSI, RSTV, SHLX, JNK, LHLX, JK) with the V and K flags.

pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, v: u8);
    fn input(&mut self, port: u8) -> u8;
    fn output(&mut self, port: u8, v: u8);
}

/// Base T-states. Taken conditional jumps add 3, calls 9 and returns 6.
#[rustfmt::skip]
const CYCLES: [u8; 256] = [
    4, 10, 7,  6,  4,  4,  7,  4,  10, 10, 7,  6,  4,  4,  7,  4,
    7, 10, 7,  6,  4,  4,  7,  4,  10, 10, 7,  6,  4,  4,  7,  4,
    4, 10, 16, 6,  4,  4,  7,  4,  10, 10, 16, 6,  4,  4,  7,  4,
    4, 10, 13, 6,  10, 10, 10, 4,  10, 10, 13, 6,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    7, 7,  7,  7,  7,  7,  5,  7,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    6, 10, 7,  10, 9,  12, 7,  12, 6,  10, 7,  6,  9,  18, 7,  12,
    6, 10, 7,  10, 9,  12, 7,  12, 6,  10, 7,  10, 9,  7,  7,  12,
    6, 10, 7,  16, 9,  12, 7,  12, 6,  6,  7,  4,  9,  10, 7,  12,
    6, 10, 7,  4,  9,  12, 7,  12, 6,  6,  7,  4,  9,  7,  7,  12,
];

// Interrupt mask bits (SIM/RIM).
pub const M55: u8 = 0x01;
pub const M65: u8 = 0x02;
pub const M75: u8 = 0x04;

#[derive(Clone, Debug)]
pub struct Cpu {
    pub a: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
    pub sp: u16,
    pub pc: u16,
    pub s: bool,
    pub z: bool,
    /// Undocumented K (also called X5 or UI) flag, PSW bit 5.
    pub k: bool,
    pub ac: bool,
    pub p: bool,
    /// Undocumented V (overflow) flag, PSW bit 1.
    pub v: bool,
    pub cy: bool,
    /// Interrupt enable.
    pub ie: bool,
    /// RST 7.5/6.5/5.5 masks (`M75` | `M65` | `M55`).
    pub mask: u8,
    pub halted: bool,
    /// Interrupt inputs. TRAP and RST 7.5 are edge-latched; 6.5 and 5.5
    /// are levels.
    pub trap: bool,
    pub rst75: bool,
    pub rst65: bool,
    pub rst55: bool,
    /// Serial input and output pins.
    pub sid: bool,
    pub sod: bool,
    ei_delay: bool,
}

impl Default for Cpu {
    fn default() -> Self {
        let mut c = Cpu {
            a: 0,
            b: 0,
            c: 0,
            d: 0,
            e: 0,
            h: 0,
            l: 0,
            sp: 0,
            pc: 0,
            s: false,
            z: false,
            k: false,
            ac: false,
            p: false,
            v: false,
            cy: false,
            ie: false,
            mask: 0,
            halted: false,
            trap: false,
            rst75: false,
            rst65: false,
            rst55: false,
            sid: false,
            sod: false,
            ei_delay: false,
        };
        c.reset();
        c
    }
}

impl Cpu {
    pub fn new() -> Self {
        Self::default()
    }

    /// RESET IN: PC to 0, interrupts disabled and masked, SOD low.
    pub fn reset(&mut self) {
        self.pc = 0;
        self.ie = false;
        self.mask = M55 | M65 | M75;
        self.halted = false;
        self.trap = false;
        self.rst75 = false;
        self.sod = false;
        self.ei_delay = false;
    }

    pub fn psw(&self) -> u8 {
        (self.s as u8) << 7
            | (self.z as u8) << 6
            | (self.k as u8) << 5
            | (self.ac as u8) << 4
            | (self.p as u8) << 2
            | (self.v as u8) << 1
            | self.cy as u8
    }

    pub fn set_psw(&mut self, f: u8) {
        self.s = f & 0x80 != 0;
        self.z = f & 0x40 != 0;
        self.k = f & 0x20 != 0;
        self.ac = f & 0x10 != 0;
        self.p = f & 0x04 != 0;
        self.v = f & 0x02 != 0;
        self.cy = f & 0x01 != 0;
    }

    pub fn bc(&self) -> u16 {
        u16::from_be_bytes([self.b, self.c])
    }
    pub fn de(&self) -> u16 {
        u16::from_be_bytes([self.d, self.e])
    }
    pub fn hl(&self) -> u16 {
        u16::from_be_bytes([self.h, self.l])
    }
    fn set_hl(&mut self, v: u16) {
        [self.h, self.l] = v.to_be_bytes();
    }
    pub fn set_de(&mut self, v: u16) {
        [self.d, self.e] = v.to_be_bytes();
    }

    fn rp(&self, n: u8) -> u16 {
        match n {
            0 => self.bc(),
            1 => self.de(),
            2 => self.hl(),
            _ => self.sp,
        }
    }

    fn set_rp(&mut self, n: u8, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        match n {
            0 => (self.b, self.c) = (hi, lo),
            1 => (self.d, self.e) = (hi, lo),
            2 => (self.h, self.l) = (hi, lo),
            _ => self.sp = v,
        }
    }

    fn reg<B: Bus>(&self, bus: &mut B, n: u8) -> u8 {
        match n {
            0 => self.b,
            1 => self.c,
            2 => self.d,
            3 => self.e,
            4 => self.h,
            5 => self.l,
            6 => bus.read(self.hl()),
            _ => self.a,
        }
    }

    fn set_reg<B: Bus>(&mut self, bus: &mut B, n: u8, v: u8) {
        match n {
            0 => self.b = v,
            1 => self.c = v,
            2 => self.d = v,
            3 => self.e = v,
            4 => self.h = v,
            5 => self.l = v,
            6 => bus.write(self.hl(), v),
            _ => self.a = v,
        }
    }

    fn imm8<B: Bus>(&mut self, bus: &mut B) -> u8 {
        let v = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    fn imm16<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = self.imm8(bus);
        let hi = self.imm8(bus);
        u16::from_le_bytes([lo, hi])
    }

    pub fn push<B: Bus>(&mut self, bus: &mut B, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        self.sp = self.sp.wrapping_sub(1);
        bus.write(self.sp, hi);
        self.sp = self.sp.wrapping_sub(1);
        bus.write(self.sp, lo);
    }

    pub fn pop<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = bus.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        let hi = bus.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        u16::from_le_bytes([lo, hi])
    }

    fn cond(&self, n: u8) -> bool {
        match n {
            0 => !self.z,
            1 => self.z,
            2 => !self.cy,
            3 => self.cy,
            4 => !self.p,
            5 => self.p,
            6 => !self.s,
            _ => self.s,
        }
    }

    fn szp(&mut self, v: u8) {
        self.s = v & 0x80 != 0;
        self.z = v == 0;
        self.p = v.count_ones().is_multiple_of(2);
    }

    /// V is the signed overflow; K follows S xor V after arithmetic.
    fn overflow(&mut self, v: bool) {
        self.v = v;
        self.k = self.s ^ v;
    }

    fn add(&mut self, v: u8, carry: bool) -> u8 {
        let r = self.a as u16 + v as u16 + carry as u16;
        let res = r as u8;
        self.cy = r > 0xFF;
        self.ac = (self.a ^ v ^ res) & 0x10 != 0;
        self.szp(res);
        self.overflow((self.a ^ res) & (v ^ res) & 0x80 != 0);
        res
    }

    fn sub(&mut self, v: u8, borrow: bool) -> u8 {
        let a = self.a;
        let res = self.add(!v, !borrow);
        self.cy = !self.cy;
        self.overflow((a ^ v) & (a ^ res) & 0x80 != 0);
        res
    }

    fn alu(&mut self, op: u8, v: u8) {
        match op {
            0 => self.a = self.add(v, false),
            1 => self.a = self.add(v, self.cy),
            2 => self.a = self.sub(v, false),
            3 => self.a = self.sub(v, self.cy),
            4..=6 => {
                self.a = match op {
                    4 => self.a & v,
                    5 => self.a ^ v,
                    _ => self.a | v,
                };
                // The 8085 always sets AC on AND, and clears it otherwise.
                self.ac = op == 4;
                self.cy = false;
                self.szp(self.a);
                self.overflow(false);
            }
            _ => {
                self.sub(v, false);
            }
        }
    }

    fn daa(&mut self) {
        let lsb = self.a & 0x0F;
        let msb = self.a >> 4;
        let mut fix = 0;
        let mut cy = self.cy;
        if self.ac || lsb > 9 {
            fix |= 0x06;
        }
        if self.cy || msb > 9 || (msb >= 9 && lsb > 9) {
            fix |= 0x60;
            cy = true;
        }
        self.a = self.add(fix, false);
        self.cy = cy;
    }

    /// RIM: SID, pending interrupts, IE and the masks.
    fn rim(&self) -> u8 {
        (self.sid as u8) << 7
            | (self.rst75 as u8) << 6
            | (self.rst65 as u8) << 5
            | (self.rst55 as u8) << 4
            | (self.ie as u8) << 3
            | self.mask
    }

    /// SIM: set masks (MSE), reset RST 7.5 (R7.5), set SOD (SOE).
    fn sim(&mut self) {
        let a = self.a;
        if a & 0x08 != 0 {
            self.mask = a & 0x07;
        }
        if a & 0x10 != 0 {
            self.rst75 = false;
        }
        if a & 0x40 != 0 {
            self.sod = a & 0x80 != 0;
        }
    }

    /// Accept the highest-priority pending interrupt, if any.
    fn interrupt<B: Bus>(&mut self, bus: &mut B) -> Option<u32> {
        let vector = if self.trap {
            self.trap = false;
            0x24
        } else if !self.ie || self.ei_delay {
            return None;
        } else if self.rst75 && self.mask & M75 == 0 {
            self.rst75 = false;
            0x3C
        } else if self.rst65 && self.mask & M65 == 0 {
            0x34
        } else if self.rst55 && self.mask & M55 == 0 {
            0x2C
        } else {
            return None;
        };
        self.ie = false;
        self.halted = false;
        self.push(bus, self.pc);
        self.pc = vector;
        Some(12)
    }

    /// Execute one instruction (or accept an interrupt) and return the
    /// T-states it took. A halted CPU waits for an interrupt.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> u32 {
        if let Some(c) = self.interrupt(bus) {
            return c;
        }
        self.ei_delay = false;
        if self.halted {
            return 4;
        }
        let op = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        let mut cycles = CYCLES[op as usize] as u32;
        let ddd = (op >> 3) & 7;
        let sss = op & 7;
        let rp = (op >> 4) & 3;
        match op {
            0x76 => self.halted = true,
            0x40..=0x7F => {
                let v = self.reg(bus, sss);
                self.set_reg(bus, ddd, v);
            }
            0x80..=0xBF => {
                let v = self.reg(bus, sss);
                self.alu(ddd, v);
            }
            0x00 => {}
            0x20 => self.a = self.rim(),
            0x30 => self.sim(),
            0x08 => {
                // DSUB: HL -= BC
                let (hl, bc) = (self.hl(), self.bc());
                let r = hl.wrapping_sub(bc);
                self.cy = hl < bc;
                self.s = r & 0x8000 != 0;
                self.z = r == 0;
                self.p = (r as u8).count_ones().is_multiple_of(2);
                self.ac = (hl ^ bc ^ r) & 0x1000 != 0;
                self.overflow((hl ^ bc) & (hl ^ r) & 0x8000 != 0);
                self.set_hl(r);
            }
            0x10 => {
                // ARHL: arithmetic shift HL right
                let hl = self.hl();
                self.cy = hl & 1 != 0;
                self.set_hl((hl as i16 >> 1) as u16);
            }
            0x18 => {
                // RDEL: rotate DE left through carry
                let de = self.de();
                let r = de << 1 | self.cy as u16;
                self.cy = de & 0x8000 != 0;
                self.v = (de ^ r) & 0x8000 != 0;
                self.set_de(r);
            }
            0x28 | 0x38 => {
                // LDHI / LDSI: DE = HL or SP + byte
                let n = self.imm8(bus) as u16;
                let base = if op == 0x28 { self.hl() } else { self.sp };
                self.set_de(base.wrapping_add(n));
            }
            0x01 | 0x11 | 0x21 | 0x31 => {
                let v = self.imm16(bus);
                self.set_rp(rp, v);
            }
            0x09 | 0x19 | 0x29 | 0x39 => {
                let r = self.hl() as u32 + self.rp(rp) as u32;
                self.cy = r > 0xFFFF;
                self.set_hl(r as u16);
            }
            0x03 | 0x13 | 0x23 | 0x33 => {
                let r = self.rp(rp).wrapping_add(1);
                self.k = r == 0;
                self.set_rp(rp, r);
            }
            0x0B | 0x1B | 0x2B | 0x3B => {
                let r = self.rp(rp).wrapping_sub(1);
                self.k = r == 0xFFFF;
                self.set_rp(rp, r);
            }
            0x02 | 0x12 => bus.write(self.rp(rp), self.a),
            0x0A | 0x1A => self.a = bus.read(self.rp(rp)),
            0x22 => {
                let a = self.imm16(bus);
                bus.write(a, self.l);
                bus.write(a.wrapping_add(1), self.h);
            }
            0x2A => {
                let a = self.imm16(bus);
                self.l = bus.read(a);
                self.h = bus.read(a.wrapping_add(1));
            }
            0x32 => {
                let a = self.imm16(bus);
                bus.write(a, self.a);
            }
            0x3A => {
                let a = self.imm16(bus);
                self.a = bus.read(a);
            }
            0x04 | 0x0C | 0x14 | 0x1C | 0x24 | 0x2C | 0x34 | 0x3C => {
                let old = self.reg(bus, ddd);
                let v = old.wrapping_add(1);
                self.ac = v & 0x0F == 0;
                self.szp(v);
                self.overflow(v == 0x80);
                self.set_reg(bus, ddd, v);
            }
            0x05 | 0x0D | 0x15 | 0x1D | 0x25 | 0x2D | 0x35 | 0x3D => {
                let old = self.reg(bus, ddd);
                let v = old.wrapping_sub(1);
                self.ac = v & 0x0F != 0x0F;
                self.szp(v);
                self.overflow(v == 0x7F);
                self.set_reg(bus, ddd, v);
            }
            0x06 | 0x0E | 0x16 | 0x1E | 0x26 | 0x2E | 0x36 | 0x3E => {
                let v = self.imm8(bus);
                self.set_reg(bus, ddd, v);
            }
            0x07 => {
                self.cy = self.a & 0x80 != 0;
                self.a = self.a.rotate_left(1);
            }
            0x0F => {
                self.cy = self.a & 0x01 != 0;
                self.a = self.a.rotate_right(1);
            }
            0x17 => {
                let c = self.cy as u8;
                self.cy = self.a & 0x80 != 0;
                self.a = self.a << 1 | c;
            }
            0x1F => {
                let c = self.cy as u8;
                self.cy = self.a & 0x01 != 0;
                self.a = self.a >> 1 | c << 7;
            }
            0x27 => self.daa(),
            0x2F => self.a = !self.a,
            0x37 => self.cy = true,
            0x3F => self.cy = !self.cy,

            0xC0 | 0xC8 | 0xD0 | 0xD8 | 0xE0 | 0xE8 | 0xF0 | 0xF8 => {
                if self.cond(ddd) {
                    self.pc = self.pop(bus);
                    cycles += 6;
                }
            }
            0xC1 | 0xD1 | 0xE1 => {
                let v = self.pop(bus);
                self.set_rp(rp, v);
            }
            0xF1 => {
                let [f, a] = self.pop(bus).to_le_bytes();
                self.set_psw(f);
                self.a = a;
            }
            0xC2 | 0xCA | 0xD2 | 0xDA | 0xE2 | 0xEA | 0xF2 | 0xFA => {
                let a = self.imm16(bus);
                if self.cond(ddd) {
                    self.pc = a;
                    cycles += 3;
                }
            }
            0xDD | 0xFD => {
                // JNK / JK
                let a = self.imm16(bus);
                if self.k == (op == 0xFD) {
                    self.pc = a;
                    cycles += 3;
                }
            }
            0xC3 => self.pc = self.imm16(bus),
            0xCB => {
                // RSTV: RST 8 if V
                if self.v {
                    self.push(bus, self.pc);
                    self.pc = 0x40;
                    cycles += 6;
                }
            }
            0xD9 => {
                // SHLX: (DE) = HL
                let a = self.de();
                bus.write(a, self.l);
                bus.write(a.wrapping_add(1), self.h);
            }
            0xED => {
                // LHLX: HL = (DE)
                let a = self.de();
                self.l = bus.read(a);
                self.h = bus.read(a.wrapping_add(1));
            }
            0xD3 => {
                let port = self.imm8(bus);
                bus.output(port, self.a);
            }
            0xDB => {
                let port = self.imm8(bus);
                self.a = bus.input(port);
            }
            0xE3 => {
                let lo = bus.read(self.sp);
                let hi = bus.read(self.sp.wrapping_add(1));
                bus.write(self.sp, self.l);
                bus.write(self.sp.wrapping_add(1), self.h);
                (self.h, self.l) = (hi, lo);
            }
            0xF3 => self.ie = false,
            0xFB => {
                self.ie = true;
                self.ei_delay = true;
            }
            0xC4 | 0xCC | 0xD4 | 0xDC | 0xE4 | 0xEC | 0xF4 | 0xFC => {
                let a = self.imm16(bus);
                if self.cond(ddd) {
                    self.push(bus, self.pc);
                    self.pc = a;
                    cycles += 9;
                }
            }
            0xC5 | 0xD5 | 0xE5 => self.push(bus, self.rp(rp)),
            0xF5 => self.push(bus, u16::from_le_bytes([self.psw(), self.a])),
            0xC6 | 0xCE | 0xD6 | 0xDE | 0xE6 | 0xEE | 0xF6 | 0xFE => {
                let v = self.imm8(bus);
                self.alu(ddd, v);
            }
            0xC7 | 0xCF | 0xD7 | 0xDF | 0xE7 | 0xEF | 0xF7 | 0xFF => {
                self.push(bus, self.pc);
                self.pc = (ddd as u16) * 8;
            }
            0xC9 => self.pc = self.pop(bus),
            0xCD => {
                let a = self.imm16(bus);
                self.push(bus, self.pc);
                self.pc = a;
            }
            0xE9 => self.pc = self.hl(),
            0xF9 => self.sp = self.hl(),
            0xEB => {
                (self.d, self.h) = (self.h, self.d);
                (self.e, self.l) = (self.l, self.e);
            }
        }
        cycles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub struct Ram(pub Vec<u8>);
    impl Bus for Ram {
        fn read(&mut self, a: u16) -> u8 {
            self.0[a as usize]
        }
        fn write(&mut self, a: u16, v: u8) {
            self.0[a as usize] = v;
        }
        fn input(&mut self, _: u8) -> u8 {
            0xFF
        }
        fn output(&mut self, _: u8, _: u8) {}
    }

    fn setup(prog: &[u8]) -> (Cpu, Ram) {
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[0x100..0x100 + prog.len()].copy_from_slice(prog);
        let mut cpu = Cpu::new();
        cpu.pc = 0x100;
        cpu.sp = 0x1000;
        (cpu, ram)
    }

    fn run(prog: &[u8], steps: usize) -> (Cpu, Ram) {
        let (mut cpu, mut ram) = setup(prog);
        for _ in 0..steps {
            cpu.step(&mut ram);
        }
        (cpu, ram)
    }

    #[test]
    fn and_sets_half_carry() {
        // MVI A,0Fh; ANI 01h
        let (c, _) = run(&[0x3E, 0x0F, 0xE6, 0x01], 2);
        assert_eq!(c.a, 1);
        assert!(c.ac && !c.cy);
    }

    #[test]
    fn timings() {
        // LXI SP; CALL; (MOV A,B) RET... check 8085 counts
        let (mut c, mut ram) = setup(&[0xCD, 0x10, 0x01, 0x03]);
        ram.0[0x110] = 0xC9;
        assert_eq!(c.step(&mut ram), 18); // CALL
        assert_eq!(c.step(&mut ram), 10); // RET
        assert_eq!(c.step(&mut ram), 6); // INX B
    }

    #[test]
    fn rim_and_sim() {
        // MVI A,0C8h (SOD=1, SOE, MSE, masks 0); SIM; RIM
        let (c, _) = run(&[0x3E, 0xC8, 0x30, 0x20], 3);
        assert!(c.sod);
        assert_eq!(c.mask, 0);
        assert_eq!(c.a & 0x0F, 0x00);
    }

    #[test]
    fn rst75_interrupt() {
        // MVI A,08h (MSE, unmask all); SIM; EI; NOP; NOP
        let (mut c, mut ram) = setup(&[0x3E, 0x08, 0x30, 0xFB, 0x00, 0x00]);
        c.step(&mut ram);
        c.step(&mut ram);
        c.rst75 = true;
        c.step(&mut ram); // EI
        c.step(&mut ram); // NOP: interrupts wait one instruction after EI
        assert_eq!(c.pc, 0x105);
        c.step(&mut ram); // the interrupt
        assert_eq!(c.pc, 0x3C);
        assert!(!c.ie && !c.rst75);
        assert_eq!(c.pop(&mut ram), 0x105);
    }

    #[test]
    fn masked_and_disabled_interrupts_wait() {
        let (mut c, mut ram) = setup(&[0x00, 0x00]);
        c.rst75 = true; // masked after reset, and IE off
        c.step(&mut ram);
        assert_eq!(c.pc, 0x101);
        c.trap = true; // TRAP ignores both
        c.step(&mut ram);
        assert_eq!(c.pc, 0x24);
    }

    #[test]
    fn halt_wakes_on_trap() {
        let (mut c, mut ram) = setup(&[0x76]);
        c.step(&mut ram);
        assert!(c.halted);
        assert_eq!(c.step(&mut ram), 4);
        c.trap = true;
        c.step(&mut ram);
        assert!(!c.halted);
        assert_eq!(c.pc, 0x24);
    }

    #[test]
    fn undocumented_instructions() {
        // LXI H,1234h; LXI B,0234h; DSUB -> 1000
        let (c, _) = run(&[0x21, 0x34, 0x12, 0x01, 0x34, 0x02, 0x08], 3);
        assert_eq!(c.hl(), 0x1000);
        assert!(!c.cy);
        // LXI H,8002h; ARHL -> C001
        let (c, _) = run(&[0x21, 0x02, 0x80, 0x10], 2);
        assert_eq!(c.hl(), 0xC001);
        // LXI H,0300h; LDHI 05 -> DE = 0305; SHLX; LHLX
        let (c, ram) = run(&[0x21, 0x00, 0x03, 0x28, 0x05, 0xD9, 0xED], 4);
        assert_eq!(c.de(), 0x0305);
        assert_eq!(&ram.0[0x305..0x307], &[0x00, 0x03]);
        // LXI D,0000h; DCX D -> K; JK 0200h
        let (c, _) = run(&[0x11, 0x00, 0x00, 0x1B, 0xFD, 0x00, 0x02], 3);
        assert_eq!(c.pc, 0x200);
    }

    /// Runs a CP/M CPU test program with BDOS calls 2 and 9 trapped.
    fn run_cpm(path: &std::path::Path) -> String {
        let prog = std::fs::read(path).unwrap();
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[0x100..0x100 + prog.len()].copy_from_slice(&prog);
        ram.0[0x0005] = 0xC9;
        let mut cpu = Cpu::new();
        cpu.pc = 0x100;
        let mut out = String::new();
        loop {
            if cpu.pc == 0x0005 {
                match cpu.c {
                    2 => out.push(cpu.e as char),
                    9 => {
                        let mut a = cpu.de();
                        while ram.0[a as usize] != b'$' {
                            out.push(ram.0[a as usize] as char);
                            a = a.wrapping_add(1);
                        }
                    }
                    _ => {}
                }
            }
            cpu.step(&mut ram);
            if cpu.pc == 0 {
                break;
            }
        }
        out
    }

    /// The 8080/8085 diagnostic TST8080 (not distributed here): point
    /// I8080_TESTS at a folder holding it and run
    /// `cargo test --release -p sdk85 -- --ignored`. CPUTEST isn't run: it
    /// expects PSW bit 1 to read 1 as on the 8080, where the 8085 keeps
    /// its V flag.
    #[test]
    #[ignore]
    fn cpu_diagnostics() {
        let dir = std::path::PathBuf::from(
            std::env::var("I8080_TESTS").expect("set I8080_TESTS to the test program folder"),
        );
        let out = run_cpm(&dir.join("TST8080.COM"));
        println!("{out}");
        assert!(out.contains("CPU IS OPERATIONAL"), "TST8080 failed:\n{out}");
    }
}
