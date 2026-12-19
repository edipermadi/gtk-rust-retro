//! Intel 8080 CPU core: every opcode (including the undocumented
//! duplicates), exact flag behaviour (8080 half-carry rules, DAA) and
//! cycle counts.

/// What the CPU is connected to. Opcode fetches and stack accesses are
/// reported separately so a front panel can show the status lines.
pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, v: u8);
    fn input(&mut self, port: u8) -> u8;
    fn output(&mut self, port: u8, v: u8);
    /// Opcode fetch (M1 cycle).
    fn fetch(&mut self, addr: u16) -> u8 {
        self.read(addr)
    }
    fn stack_read(&mut self, addr: u16) -> u8 {
        self.read(addr)
    }
    fn stack_write(&mut self, addr: u16, v: u8) {
        self.write(addr, v)
    }
}

/// Base cycle counts. Conditional CALL/RET add 6 when taken.
#[rustfmt::skip]
const CYCLES: [u8; 256] = [
    4, 10, 7,  5,  5,  5,  7,  4,  4, 10, 7,  5,  5,  5,  7,  4,
    4, 10, 7,  5,  5,  5,  7,  4,  4, 10, 7,  5,  5,  5,  7,  4,
    4, 10, 16, 5,  5,  5,  7,  4,  4, 10, 16, 5,  5,  5,  7,  4,
    4, 10, 13, 5,  10, 10, 10, 4,  4, 10, 13, 5,  5,  5,  7,  4,
    5, 5,  5,  5,  5,  5,  7,  5,  5,  5,  5,  5,  5,  5,  7,  5,
    5, 5,  5,  5,  5,  5,  7,  5,  5,  5,  5,  5,  5,  5,  7,  5,
    5, 5,  5,  5,  5,  5,  7,  5,  5,  5,  5,  5,  5,  5,  7,  5,
    7, 7,  7,  7,  7,  7,  7,  7,  5,  5,  5,  5,  5,  5,  7,  5,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    4, 4,  4,  4,  4,  4,  7,  4,  4,  4,  4,  4,  4,  4,  7,  4,
    5, 10, 10, 10, 11, 11, 7,  11, 5,  10, 10, 10, 11, 17, 7,  11,
    5, 10, 10, 10, 11, 11, 7,  11, 5,  10, 10, 10, 11, 17, 7,  11,
    5, 10, 10, 18, 11, 11, 7,  11, 5,  5,  10, 4,  11, 17, 7,  11,
    5, 10, 10, 4,  11, 11, 7,  11, 5,  5,  10, 4,  11, 17, 7,  11,
];

#[derive(Clone, Debug, Default)]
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
    // flags
    pub s: bool,
    pub z: bool,
    pub ac: bool,
    pub p: bool,
    pub cy: bool,
    /// Interrupts enabled (INTE).
    pub inte: bool,
    pub halted: bool,
}

impl Cpu {
    pub fn new() -> Self {
        Self::default()
    }

    /// RESET: clears PC, INTE and the halt state; other registers keep
    /// their contents, as on the chip.
    pub fn reset(&mut self) {
        self.pc = 0;
        self.inte = false;
        self.halted = false;
    }

    pub fn psw(&self) -> u8 {
        (self.s as u8) << 7
            | (self.z as u8) << 6
            | (self.ac as u8) << 4
            | (self.p as u8) << 2
            | 0x02
            | self.cy as u8
    }

    pub fn set_psw(&mut self, f: u8) {
        self.s = f & 0x80 != 0;
        self.z = f & 0x40 != 0;
        self.ac = f & 0x10 != 0;
        self.p = f & 0x04 != 0;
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

    /// Register pair by its 2-bit code (BC, DE, HL, SP).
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

    /// Register by its 3-bit code (B C D E H L M A); M is memory at HL.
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

    fn push<B: Bus>(&mut self, bus: &mut B, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        self.sp = self.sp.wrapping_sub(1);
        bus.stack_write(self.sp, hi);
        self.sp = self.sp.wrapping_sub(1);
        bus.stack_write(self.sp, lo);
    }

    fn pop<B: Bus>(&mut self, bus: &mut B) -> u16 {
        let lo = bus.stack_read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        let hi = bus.stack_read(self.sp);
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

    fn add(&mut self, v: u8, carry: bool) -> u8 {
        let r = self.a as u16 + v as u16 + carry as u16;
        let res = r as u8;
        self.cy = r > 0xFF;
        self.ac = (self.a ^ v ^ res) & 0x10 != 0;
        self.szp(res);
        res
    }

    /// The 8080 subtracts by adding the complement; AC is the carry out
    /// of bit 3 of that addition, and CY is the inverted carry.
    fn sub(&mut self, v: u8, borrow: bool) -> u8 {
        let r = self.add(!v, !borrow);
        self.cy = !self.cy;
        r
    }

    /// ALU operation by its 3-bit code (ADD ADC SUB SBB ANA XRA ORA CMP).
    fn alu(&mut self, op: u8, v: u8) {
        match op {
            0 => self.a = self.add(v, false),
            1 => self.a = self.add(v, self.cy),
            2 => self.a = self.sub(v, false),
            3 => self.a = self.sub(v, self.cy),
            4 => {
                // AND sets AC from bit 3 of the operands' OR.
                self.ac = (self.a | v) & 0x08 != 0;
                self.a &= v;
                self.cy = false;
                self.szp(self.a);
            }
            5 => {
                self.a ^= v;
                self.ac = false;
                self.cy = false;
                self.szp(self.a);
            }
            6 => {
                self.a |= v;
                self.ac = false;
                self.cy = false;
                self.szp(self.a);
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

    /// Execute one instruction; returns the cycles it took. A halted CPU
    /// does nothing and reports 4 cycles.
    pub fn step<B: Bus>(&mut self, bus: &mut B) -> u32 {
        if self.halted {
            return 4;
        }
        let op = bus.fetch(self.pc);
        self.pc = self.pc.wrapping_add(1);
        let mut cycles = CYCLES[op as usize] as u32;
        let ddd = (op >> 3) & 7;
        let sss = op & 7;
        let rp = (op >> 4) & 3;
        match op {
            0x76 => {
                self.halted = true;
            }
            0x40..=0x7F => {
                let v = self.reg(bus, sss);
                self.set_reg(bus, ddd, v);
            }
            0x80..=0xBF => {
                let v = self.reg(bus, sss);
                self.alu(ddd, v);
            }
            // NOP and its undocumented duplicates
            0x00 | 0x08 | 0x10 | 0x18 | 0x20 | 0x28 | 0x30 | 0x38 => {}
            0x01 | 0x11 | 0x21 | 0x31 => {
                let v = self.imm16(bus);
                self.set_rp(rp, v);
            }
            0x09 | 0x19 | 0x29 | 0x39 => {
                let r = self.hl() as u32 + self.rp(rp) as u32;
                self.cy = r > 0xFFFF;
                self.set_hl(r as u16);
            }
            0x03 | 0x13 | 0x23 | 0x33 => self.set_rp(rp, self.rp(rp).wrapping_add(1)),
            0x0B | 0x1B | 0x2B | 0x3B => self.set_rp(rp, self.rp(rp).wrapping_sub(1)),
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
                let v = self.reg(bus, ddd).wrapping_add(1);
                self.ac = v & 0x0F == 0;
                self.szp(v);
                self.set_reg(bus, ddd, v);
            }
            0x05 | 0x0D | 0x15 | 0x1D | 0x25 | 0x2D | 0x35 | 0x3D => {
                let v = self.reg(bus, ddd).wrapping_sub(1);
                self.ac = v & 0x0F != 0x0F;
                self.szp(v);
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

            // conditional return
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
            // conditional jump
            0xC2 | 0xCA | 0xD2 | 0xDA | 0xE2 | 0xEA | 0xF2 | 0xFA => {
                let a = self.imm16(bus);
                if self.cond(ddd) {
                    self.pc = a;
                }
            }
            0xC3 | 0xCB => self.pc = self.imm16(bus),
            0xD3 => {
                let port = self.imm8(bus);
                bus.output(port, self.a);
            }
            0xDB => {
                let port = self.imm8(bus);
                self.a = bus.input(port);
            }
            0xE3 => {
                let lo = bus.stack_read(self.sp);
                let hi = bus.stack_read(self.sp.wrapping_add(1));
                bus.stack_write(self.sp, self.l);
                bus.stack_write(self.sp.wrapping_add(1), self.h);
                (self.h, self.l) = (hi, lo);
            }
            0xF3 => self.inte = false,
            0xFB => self.inte = true,
            // conditional call
            0xC4 | 0xCC | 0xD4 | 0xDC | 0xE4 | 0xEC | 0xF4 | 0xFC => {
                let a = self.imm16(bus);
                if self.cond(ddd) {
                    self.push(bus, self.pc);
                    self.pc = a;
                    cycles += 6;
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
            0xC9 | 0xD9 => self.pc = self.pop(bus),
            0xCD | 0xDD | 0xED | 0xFD => {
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

    fn run(prog: &[u8], steps: usize) -> (Cpu, Ram) {
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[..prog.len()].copy_from_slice(prog);
        let mut cpu = Cpu::new();
        for _ in 0..steps {
            cpu.step(&mut ram);
        }
        (cpu, ram)
    }

    #[test]
    fn daa_adds_bcd() {
        // MVI A,38h; ADI 45h; DAA  -> 83
        let (c, _) = run(&[0x3E, 0x38, 0xC6, 0x45, 0x27], 3);
        assert_eq!(c.a, 0x83);
        assert!(!c.cy);
        // MVI A,99h; ADI 01h; DAA  -> 00 carry
        let (c, _) = run(&[0x3E, 0x99, 0xC6, 0x01, 0x27], 3);
        assert_eq!(c.a, 0x00);
        assert!(c.cy && c.z);
    }

    #[test]
    fn subtract_flags() {
        // MVI A,05h; SUI 06h -> FF, borrow, sign, even parity
        let (c, _) = run(&[0x3E, 0x05, 0xD6, 0x06], 2);
        assert_eq!(c.a, 0xFF);
        assert!(c.cy && c.s && c.p && !c.z);
        // MVI A,10h; CPI 01h -> no borrow, AC clear (borrow from bit 4)
        let (c, _) = run(&[0x3E, 0x10, 0xFE, 0x01], 2);
        assert_eq!(c.a, 0x10);
        assert!(!c.cy && !c.ac);
    }

    #[test]
    fn push_pop_psw_keeps_fixed_bits() {
        // LXI SP,100h; MVI A,0; ORA A; PUSH PSW; POP B
        let (c, _) = run(&[0x31, 0x00, 0x01, 0x3E, 0x00, 0xB7, 0xF5, 0xC1], 5);
        assert_eq!(c.b, 0x00);
        assert_eq!(c.c, 0x46); // Z, P and the always-one bit 1
    }

    #[test]
    fn call_and_conditional_cycles() {
        // LXI SP,100h; CALL 10h ... at 10h: RZ (not taken); RET
        let mut prog = vec![0u8; 0x12];
        prog[..6].copy_from_slice(&[0x31, 0x00, 0x01, 0xCD, 0x10, 0x00]);
        prog[0x10] = 0xC8;
        prog[0x11] = 0xC9;
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[..prog.len()].copy_from_slice(&prog);
        let mut c = Cpu::new();
        assert_eq!(c.step(&mut ram), 10);
        assert_eq!(c.step(&mut ram), 17);
        assert_eq!(c.step(&mut ram), 5);
        assert_eq!(c.step(&mut ram), 10);
        assert_eq!(c.pc, 6);
        assert_eq!(c.sp, 0x100);
    }

    #[test]
    fn halt_stops() {
        let (c, _) = run(&[0x76, 0x3C], 5);
        assert!(c.halted);
        assert_eq!(c.a, 0);
        assert_eq!(c.pc, 1);
    }

    /// Runs a CP/M CPU test program with BDOS calls 2 and 9 trapped.
    fn run_cpm(path: &std::path::Path) -> String {
        let prog = std::fs::read(path).unwrap();
        let mut ram = Ram(vec![0; 0x10000]);
        ram.0[0x100..0x100 + prog.len()].copy_from_slice(&prog);
        ram.0[0x0005] = 0xC9; // BDOS entry: RET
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

    /// The classic exercisers (TST8080, 8080PRE, CPUTEST, 8080EXM). They
    /// aren't distributed here: point I8080_TESTS at a folder holding
    /// them and run `cargo test --release -p retro-common -- --ignored`.
    #[test]
    #[ignore]
    fn cpu_exercisers() {
        let dir = std::path::PathBuf::from(
            std::env::var("I8080_TESTS").expect("set I8080_TESTS to the test program folder"),
        );
        for (name, ok) in [
            ("TST8080.COM", "CPU IS OPERATIONAL"),
            ("8080PRE.COM", "8080 Preliminary tests complete"),
            ("CPUTEST.COM", "CPU TESTS OK"),
            ("8080EXM.COM", "Tests complete"),
        ] {
            let out = run_cpm(&dir.join(name));
            println!("== {name}\n{out}");
            assert!(out.contains(ok), "{name} failed:\n{out}");
            assert!(!out.contains("ERROR"), "{name} failed:\n{out}");
        }
    }
}
