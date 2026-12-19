//! MOS 6530 RRIOT: two 8-bit I/O ports plus an interval timer.
//! (The 64 bytes of RAM and the 1K mask ROM are mapped by the bus.)

#[derive(Clone, Debug)]
pub struct Riot {
    pub pa: u8,
    pub padd: u8,
    pub pb: u8,
    pub pbdd: u8,
    count: u8,
    divider: u32,
    prescale: u32,
    flag: bool,
    irq_enable: bool,
}

impl Default for Riot {
    fn default() -> Self {
        Riot {
            pa: 0,
            padd: 0,
            pb: 0,
            pbdd: 0,
            count: 0xFF,
            divider: 1024,
            prescale: 0,
            flag: false,
            irq_enable: false,
        }
    }
}

impl Riot {
    /// Value seen on port A pins: outputs drive, inputs come from `input`.
    pub fn pa_pins(&self, input: u8) -> u8 {
        (self.pa & self.padd) | (input & !self.padd)
    }

    pub fn pb_pins(&self, input: u8) -> u8 {
        (self.pb & self.pbdd) | (input & !self.pbdd)
    }

    /// Read a register. `pa_in` / `pb_in` are the external pin levels.
    pub fn read(&mut self, offset: u16, pa_in: u8, pb_in: u8) -> u8 {
        if offset & 0x04 == 0 {
            match offset & 0x03 {
                0 => self.pa_pins(pa_in),
                1 => self.padd,
                2 => self.pb_pins(pb_in),
                _ => self.pbdd,
            }
        } else if offset & 0x01 == 0 {
            // Read timer; A3 sets the interrupt enable. Clears the flag.
            self.irq_enable = offset & 0x08 != 0;
            self.flag = false;
            self.count
        } else {
            if self.flag { 0x80 } else { 0x00 }
        }
    }

    pub fn write(&mut self, offset: u16, value: u8) {
        if offset & 0x04 == 0 {
            match offset & 0x03 {
                0 => self.pa = value,
                1 => self.padd = value,
                2 => self.pb = value,
                _ => self.pbdd = value,
            }
        } else {
            self.divider = match offset & 0x03 {
                0 => 1,
                1 => 8,
                2 => 64,
                _ => 1024,
            };
            self.irq_enable = offset & 0x08 != 0;
            self.count = value;
            self.prescale = 0;
            self.flag = false;
        }
    }

    pub fn tick(&mut self, cycles: u32) {
        self.prescale += cycles;
        while self.prescale >= self.divider {
            self.prescale -= self.divider;
            if self.count == 0 {
                // Underflow: set the flag and continue counting every cycle.
                self.flag = true;
                self.divider = 1;
                self.count = 0xFF;
            } else {
                self.count -= 1;
            }
        }
    }

    pub fn irq(&self) -> bool {
        self.flag && self.irq_enable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_counts_and_flags() {
        let mut r = Riot::default();
        r.write(0x05, 3); // divide by 8, count 3
        r.tick(8);
        assert_eq!(r.read(0x06, 0, 0), 2);
        r.tick(8 * 3);
        assert_eq!(r.read(0x07, 0, 0), 0x80);
        assert_eq!(r.read(0x06, 0, 0), 0xFF);
        assert_eq!(r.read(0x07, 0, 0), 0x00);
    }
}
