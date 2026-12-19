//! Drawing the front panel, finding which paddle a click lands on, and
//! what a tooltip says about the part under the pointer.

use crate::machine::{Panel, ST_HLTA, ST_INP, ST_INTA, ST_M1, ST_MEMR, ST_OUT, ST_STACK, ST_WO};
use gtk::cairo;
use retro_common::tip;

pub const WIDTH: i32 = 1120;
pub const HEIGHT: i32 = 330;

const X0: f64 = 50.0;
const PITCH: f64 = 40.0;
const GROUP_GAP: f64 = 12.0;
const CTL_X0: f64 = 800.0;
const CTL_PITCH: f64 = 60.0;
const LED_PITCH: f64 = 48.0;

const Y_ROW1: f64 = 74.0;
const Y_ROW2: f64 = 140.0;
const Y_PADDLE: f64 = 238.0;
const PADDLE_W: f64 = 26.0;
const PADDLE_H: f64 = 56.0;
const PADDLE_TRAVEL: f64 = 11.0;

/// The momentary control paddles: (up action, down action).
pub const CONTROLS: [(&str, &str); 5] = [
    ("STOP", "RUN"),
    ("SINGLE", "STEP"),
    ("EXAMINE", "EXAM NEXT"),
    ("DEPOSIT", "DEP NEXT"),
    ("RESET", "EXT CLR"),
];

/// Status lights: two rows of six, under the STATUS heading.
const STATUS_ROWS: [[(&str, Light); 6]; 2] = [
    [
        ("MEMR", Light::Status(ST_MEMR)),
        ("INP", Light::Status(ST_INP)),
        ("M1", Light::Status(ST_M1)),
        ("OUT", Light::Status(ST_OUT)),
        ("HLTA", Light::Status(ST_HLTA)),
        ("STACK", Light::Status(ST_STACK)),
    ],
    [
        ("WO", Light::Status(ST_WO)),
        ("INT", Light::Status(ST_INTA)),
        ("INTE", Light::Inte),
        ("PROT", Light::Prot),
        ("RUN", Light::Run),
        ("WAIT", Light::Wait),
    ],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Light {
    Status(u8),
    Inte,
    Prot,
    Run,
    Wait,
}

/// Tooltip title and text for a status light.
fn light_tip(l: Light) -> (&'static str, &'static str) {
    match l {
        Light::Status(ST_MEMR) => (
            "MEMR: memory read",
            "Lit while the processor reads memory: fetching instructions or loading data.",
        ),
        Light::Status(ST_INP) => (
            "INP: input",
            "Lit while the processor reads an I/O port with an IN instruction, e.g. the serial board or the sense switches.",
        ),
        Light::Status(ST_M1) => (
            "M1: machine cycle 1",
            "Lit while the processor fetches the first byte of an instruction (the opcode).",
        ),
        Light::Status(ST_OUT) => (
            "OUT: output",
            "Lit while the processor writes to an I/O port with an OUT instruction, e.g. the terminal or the programmed output lights.",
        ),
        Light::Status(ST_HLTA) => (
            "HLTA: halt acknowledge",
            "Lit when the processor has run a HLT instruction and stopped. RESET, or an interrupt, starts it again.",
        ),
        Light::Status(ST_STACK) => (
            "STACK: stack access",
            "Lit while the processor pushes to or pops from the stack (PUSH, POP, CALL, RET); the address lights show the stack pointer.",
        ),
        Light::Status(ST_WO) => (
            "WO: write out (inverted)",
            "Lit when the processor is NOT writing. It goes dark while the processor writes to memory or an output port.",
        ),
        Light::Status(_) => (
            "INT: interrupt acknowledge",
            "Lit while the processor answers an interrupt request and reads the instruction the interrupting board supplies.",
        ),
        Light::Inte => (
            "INTE: interrupts enabled",
            "Lit when the processor will accept an interrupt: after an EI instruction. DI, an interrupt or RESET turns it off.",
        ),
        Light::Prot => (
            "PROT: protected",
            "Lit when the memory at the address shown is write-protected. This IMSAI has no memory protection, so it stays dark.",
        ),
        Light::Run => (
            "RUN",
            "Lit while the processor runs a program (after RUN). Dark when stopped.",
        ),
        Light::Wait => (
            "WAIT",
            "Lit when the processor is waiting: stopped with STOP, so the panel can examine and deposit. Dark while it runs.",
        ),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Address/data switch by bit number.
    Switch(u8),
    /// Control paddle by index into `CONTROLS`, pushed up or down.
    Control(usize, bool),
}

/// x of the switch (and lights) for address bit `bit`; grouped in
/// octal triples like the original panel.
fn bit_x(bit: u8) -> f64 {
    X0 + (15 - bit) as f64 * PITCH + (5 - bit / 3) as f64 * GROUP_GAP
}

fn ctl_x(i: usize) -> f64 {
    CTL_X0 + i as f64 * CTL_PITCH
}

fn led_x(i: usize) -> f64 {
    CTL_X0 - 6.0 + i as f64 * LED_PITCH
}

/// A light on the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lamp {
    /// By row and column in `STATUS_ROWS`.
    Status(usize, usize),
    Output(u8),
    Data(u8),
    Addr(u8),
}

/// Every light with its centre.
fn lamps() -> impl Iterator<Item = (Lamp, f64, f64)> {
    let output = (0..8).map(|b| (Lamp::Output(b), bit_x(b + 8), Y_ROW1));
    let data = (0..8).map(|b| (Lamp::Data(b), bit_x(b), Y_ROW1));
    let addr = (0..16).map(|b| (Lamp::Addr(b), bit_x(b), Y_ROW2));
    let status = (0..2).flat_map(|r| {
        let y = if r == 0 { Y_ROW1 } else { Y_ROW2 };
        (0..6).map(move |i| (Lamp::Status(r, i), led_x(i), y))
    });
    output.chain(data).chain(addr).chain(status)
}

/// The light at (x, y), counting its label underneath.
fn lamp_at(x: f64, y: f64) -> Option<Lamp> {
    lamps()
        .find(|&(_, lx, ly)| (x - lx).abs() <= 15.0 && (ly - 15.0..=ly + 24.0).contains(&y))
        .map(|(l, _, _)| l)
}

fn describe_lamp(l: Lamp) -> String {
    match l {
        Lamp::Status(r, i) => {
            let (name, what) = light_tip(STATUS_ROWS[r][i].1);
            tip(name, what)
        }
        Lamp::Output(b) => tip(
            &format!("Programmed output bit {b}"),
            &format!(
                "Bit {b} of the last byte a program sent with OUT 0FFh. As on the real IMSAI, a 0 bit lights the lamp."
            ),
        ),
        Lamp::Data(b) => tip(
            &format!("D{b}: data bit {b}"),
            &format!(
                "Bit {b} of the byte on the data bus. When stopped, it shows bit {b} of the byte at the address shown."
            ),
        ),
        Lamp::Addr(b) => tip(
            &format!("A{b}: address bit {b}"),
            &format!(
                "Bit {b} of the address bus. When stopped, it shows bit {b} of the address being examined (the next instruction)."
            ),
        ),
    }
}

fn describe_hit(h: Hit) -> String {
    match h {
        Hit::Switch(b) if b >= 8 => tip(
            &format!("Switch {b}: address A{b} / sense"),
            &format!(
                "Sets address bit A{b} for EXAMINE (up = 1). A program can read switches 15-8 as a byte with IN 0FFh (the sense switches)."
            ),
        ),
        Hit::Switch(b) => tip(
            &format!("Switch {b}: address A{b} / data D{b}"),
            &format!("Sets address bit A{b} for EXAMINE, and data bit D{b} for DEPOSIT (up = 1)."),
        ),
        Hit::Control(i, _) => {
            let (name, what) = match i {
                0 => (
                    "STOP / RUN",
                    "Up: STOP halts the processor after the current instruction. Down: RUN starts it from the address shown.",
                ),
                1 => (
                    "SINGLE STEP",
                    "Runs one instruction while stopped, then shows the next address and its byte. Either way works.",
                ),
                2 => (
                    "EXAMINE / EXAM NEXT",
                    "Up: EXAMINE shows the address set on switches 15-0 and the byte stored there. Down: EXAM NEXT steps on to the next address. Only while stopped.",
                ),
                3 => (
                    "DEPOSIT / DEP NEXT",
                    "Up: DEPOSIT stores switches 7-0 at the address shown. Down: DEP NEXT steps to the next address and stores them there. Only while stopped.",
                ),
                _ => (
                    "RESET / EXT CLR",
                    "Up: RESET restarts the processor at 0000h; memory is kept. Down: EXT CLR clears the I/O boards (here it drops typed input still waiting and turns the programmed output lights off).",
                ),
            };
            tip(name, what)
        }
    }
}

/// The tooltip for the paddle or light at (x, y), in the same
/// coordinates as [`hit`].
pub fn describe(x: f64, y: f64) -> Option<String> {
    hit(x, y)
        .map(describe_hit)
        .or_else(|| lamp_at(x, y).map(describe_lamp))
}

/// The tooltip for the panel away from any paddle or light.
pub fn overview() -> String {
    tip(
        "IMSAI 8080 front panel",
        "The lights show the address, data and status of the 8080 processor; the paddle switches below enter addresses and data and control it. Hover over a part to see what it does.",
    )
}

pub fn hit(x: f64, y: f64) -> Option<Hit> {
    if (y - Y_PADDLE).abs() > PADDLE_H / 2.0 + PADDLE_TRAVEL + 6.0 {
        return None;
    }
    let near = |cx: f64| (x - cx).abs() <= PADDLE_W / 2.0 + 4.0;
    if let Some(bit) = (0..16).find(|&b| near(bit_x(b))) {
        return Some(Hit::Switch(bit));
    }
    (0..CONTROLS.len())
        .find(|&i| near(ctl_x(i)))
        .map(|i| Hit::Control(i, y < Y_PADDLE))
}

/// The labels drawn above and below control paddle `i`: SINGLE STEP is
/// one label, above.
fn ctl_labels(i: usize) -> (&'static str, &'static str) {
    match i {
        1 => ("SINGLE STEP", ""),
        _ => CONTROLS[i],
    }
}

/// The parts of the panel the tour points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The bottom row of lights, A15-A0.
    AddressLights,
    /// The top row of lights: programmed output and D7-D0.
    OutputDataLights,
    /// The two rows of status lights on the right.
    StatusLights,
    /// The 16 address/data paddles with their labels.
    Switches,
    /// STOP/RUN and SINGLE STEP.
    RunControls,
    /// EXAMINE, DEPOSIT and RESET.
    MemoryControls,
}

#[cfg(test)]
impl Part {
    const ALL: [Part; 6] = [
        Part::AddressLights,
        Part::OutputDataLights,
        Part::StatusLights,
        Part::Switches,
        Part::RunControls,
        Part::MemoryControls,
    ];
}

/// Room around a light (its glow, and its label underneath) and the
/// heading above a row.
const LIGHT_MARGIN: f64 = 18.0;
const ROW_ABOVE: f64 = 28.0;
const ROW_BELOW: f64 = 24.0;
/// Room above and below a paddle for its labels.
const PADDLE_ABOVE: f64 = 54.0;
const PADDLE_BELOW: f64 = 58.0;

/// Where `part` is drawn, as (x, y, width, height) in panel coordinates.
pub fn region(part: Part) -> (f32, f32, f32, f32) {
    let rect = |x0: f64, x1: f64, y0: f64, y1: f64| {
        (x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32)
    };
    let half = CTL_PITCH / 2.0 - 1.0;
    let controls = |a: usize, b: usize| {
        rect(
            ctl_x(a) - half,
            ctl_x(b) + half,
            Y_PADDLE - PADDLE_ABOVE,
            Y_PADDLE + PADDLE_BELOW,
        )
    };
    let (left, right) = (bit_x(15) - LIGHT_MARGIN, bit_x(0) + LIGHT_MARGIN);
    match part {
        Part::AddressLights => rect(left, right, Y_ROW2 - ROW_ABOVE, Y_ROW2 + ROW_BELOW),
        Part::OutputDataLights => rect(left, right, Y_ROW1 - ROW_ABOVE, Y_ROW1 + ROW_BELOW),
        Part::StatusLights => rect(
            led_x(0) - LIGHT_MARGIN,
            led_x(5) + LIGHT_MARGIN,
            Y_ROW1 - ROW_ABOVE,
            Y_ROW2 + ROW_BELOW,
        ),
        // down to the ADDRESS / DATA heading under the paddles
        Part::Switches => rect(left, right, Y_PADDLE - PADDLE_ABOVE, HEIGHT as f64 - 4.0),
        Part::RunControls => controls(0, 1),
        Part::MemoryControls => controls(2, CONTROLS.len() - 1),
    }
}

fn text(cr: &cairo::Context, s: &str, x: f64, y: f64, size: f64) {
    cr.set_font_size(size);
    if let Ok(e) = cr.text_extents(s) {
        cr.move_to(x - e.width() / 2.0 - e.x_bearing(), y);
        cr.show_text(s).ok();
    }
}

fn led(cr: &cairo::Context, x: f64, y: f64, level: f32) {
    let l = level as f64;
    cr.new_path();
    if l > 0.0 {
        let glow = cairo::RadialGradient::new(x, y, 2.0, x, y, 16.0);
        glow.add_color_stop_rgba(0.0, 1.0, 0.15, 0.08, 0.55 * l);
        glow.add_color_stop_rgba(1.0, 1.0, 0.1, 0.05, 0.0);
        cr.set_source(&glow).ok();
        cr.arc(x, y, 16.0, 0.0, std::f64::consts::TAU);
        cr.fill().ok();
    }
    cr.new_path();
    cr.arc(x, y, 6.0, 0.0, std::f64::consts::TAU);
    cr.set_source_rgb(0.3 + 0.7 * l, 0.05 + 0.3 * l * l, 0.04 + 0.15 * l * l);
    cr.fill_preserve().ok();
    cr.set_source_rgb(0.08, 0.02, 0.02);
    cr.set_line_width(1.2);
    cr.stroke().ok();
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// A paddle switch; `pos` is -1 (up), 0 (centre) or 1 (down).
fn paddle(cr: &cairo::Context, x: f64, pos: i32, red: bool) {
    // slot
    cr.set_source_rgb(0.08, 0.08, 0.1);
    rounded(cr, x - 9.0, Y_PADDLE - 14.0, 18.0, 28.0, 4.0);
    cr.fill().ok();

    let y = Y_PADDLE + pos as f64 * PADDLE_TRAVEL - PADDLE_H / 2.0;
    let (r, g, b) = if red {
        (0.78, 0.17, 0.15)
    } else {
        (0.16, 0.36, 0.72)
    };
    // shadow
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
    rounded(
        cr,
        x - PADDLE_W / 2.0 + 2.0,
        y + 3.0,
        PADDLE_W,
        PADDLE_H,
        5.0,
    );
    cr.fill().ok();
    // body, lit from above: the end that sticks out catches the light
    let grad = cairo::LinearGradient::new(0.0, y, 0.0, y + PADDLE_H);
    let (top, bottom) = match pos {
        -1 => (1.25, 0.8),
        1 => (0.8, 1.2),
        _ => (1.1, 0.9),
    };
    grad.add_color_stop_rgb(0.0, r * top, g * top, b * top);
    grad.add_color_stop_rgb(1.0, r * bottom, g * bottom, b * bottom);
    cr.set_source(&grad).ok();
    rounded(cr, x - PADDLE_W / 2.0, y, PADDLE_W, PADDLE_H, 5.0);
    cr.fill_preserve().ok();
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.5);
    cr.set_line_width(1.0);
    cr.stroke().ok();
    // ridges
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.18);
    for i in 0..3 {
        let ry = y + PADDLE_H / 2.0 - 6.0 + i as f64 * 6.0;
        cr.move_to(x - 7.0, ry);
        cr.line_to(x + 7.0, ry);
    }
    cr.stroke().ok();
}

/// `pressed` is the control paddle being held, if any.
pub fn draw(cr: &cairo::Context, p: &Panel, switches: u16, pressed: Option<(usize, bool)>) {
    // panel face
    cr.set_source_rgb(0.23, 0.29, 0.39);
    cr.paint().ok();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);

    // smoked window over the lights
    cr.set_source_rgb(0.09, 0.04, 0.05);
    rounded(cr, 18.0, 38.0, WIDTH as f64 - 36.0, 132.0, 8.0);
    cr.fill().ok();

    cr.set_source_rgb(0.93, 0.93, 0.9);
    cr.select_font_face("Serif", cairo::FontSlant::Italic, cairo::FontWeight::Bold);
    cr.set_font_size(20.0);
    cr.move_to(22.0, 27.0);
    cr.show_text("IMSAI 8080").ok();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);

    // lights: programmed output, data, address
    let label = |cr: &cairo::Context, s: &str, x: f64, y: f64| {
        cr.set_source_rgb(0.85, 0.8, 0.78);
        text(cr, s, x, y, 8.5);
    };
    let mid = |hi: u8, lo: u8| (bit_x(hi) + bit_x(lo)) / 2.0;
    label(cr, "PROGRAMMED OUTPUT", mid(15, 8), 54.0);
    label(cr, "DATA", mid(7, 0), 54.0);
    label(cr, "ADDRESS", mid(15, 0), 120.0);
    label(cr, "STATUS", (led_x(0) + led_x(5)) / 2.0, 54.0);
    for b in 0..8u8 {
        led(cr, bit_x(b + 8), Y_ROW1, p.output[b as usize]);
        label(cr, &b.to_string(), bit_x(b + 8), Y_ROW1 + 19.0);
        led(cr, bit_x(b), Y_ROW1, p.data[b as usize]);
        label(cr, &format!("D{b}"), bit_x(b), Y_ROW1 + 19.0);
    }
    for b in 0..16u8 {
        led(cr, bit_x(b), Y_ROW2, p.addr[b as usize]);
        label(cr, &format!("A{b}"), bit_x(b), Y_ROW2 + 19.0);
    }
    for (r, row) in STATUS_ROWS.iter().enumerate() {
        let y = if r == 0 { Y_ROW1 } else { Y_ROW2 };
        for (i, (name, light)) in row.iter().enumerate() {
            let level = match *light {
                Light::Status(bit) => p.status[bit.trailing_zeros() as usize],
                Light::Inte => p.inte as u8 as f32,
                Light::Prot => 0.0,
                Light::Run => p.run as u8 as f32,
                Light::Wait => !p.run as u8 as f32,
            };
            led(cr, led_x(i), y, level);
            label(cr, name, led_x(i), y + 19.0);
        }
    }

    // switches
    for b in 0..16u8 {
        let up = switches & (1 << b) != 0;
        paddle(cr, bit_x(b), if up { -1 } else { 1 }, (b / 3) % 2 == 1);
        cr.set_source_rgb(0.93, 0.93, 0.9);
        text(cr, &b.to_string(), bit_x(b), Y_PADDLE + 52.0, 10.0);
    }
    cr.set_source_rgb(0.93, 0.93, 0.9);
    text(cr, "ADDRESS / DATA", mid(15, 0), HEIGHT as f64 - 12.0, 9.0);
    text(cr, "SENSE", mid(15, 8), Y_PADDLE - 46.0, 9.0);
    for i in 0..CONTROLS.len() {
        let pos = match pressed {
            Some((j, true)) if j == i => -1,
            Some((j, false)) if j == i => 1,
            _ => 0,
        };
        paddle(cr, ctl_x(i), pos, i % 2 == 0);
        cr.set_source_rgb(0.93, 0.93, 0.9);
        let (up, down) = ctl_labels(i);
        text(cr, up, ctl_x(i), Y_PADDLE - 46.0, 8.5);
        text(cr, down, ctl_x(i), Y_PADDLE + 52.0, 8.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits() {
        assert_eq!(hit(bit_x(15), Y_PADDLE), Some(Hit::Switch(15)));
        assert_eq!(hit(bit_x(0) + 5.0, Y_PADDLE - 20.0), Some(Hit::Switch(0)));
        assert_eq!(hit(ctl_x(2), Y_PADDLE - 10.0), Some(Hit::Control(2, true)));
        assert_eq!(hit(ctl_x(2), Y_PADDLE + 10.0), Some(Hit::Control(2, false)));
        assert_eq!(hit(bit_x(0), Y_ROW2), None);
        assert!(ctl_x(CONTROLS.len() - 1) + PADDLE_W < WIDTH as f64);
        assert!(led_x(5) + 20.0 < WIDTH as f64);
        assert!(bit_x(0) + 30.0 < CTL_X0);
    }

    fn check(s: &str, name: &str) {
        assert!(s.starts_with(&format!("<b>{name}")), "{s}");
        gtk::pango::parse_markup(s, '\0').unwrap_or_else(|e| panic!("{s}: {e}"));
    }

    #[test]
    fn every_paddle_has_a_tooltip() {
        for b in 0..16u8 {
            let s = describe(bit_x(b), Y_PADDLE).unwrap();
            check(&s, &format!("Switch {b}: address A{b}"));
            assert_eq!(describe(bit_x(b), Y_PADDLE - PADDLE_H / 2.0), Some(s));
        }
        assert!(describe(bit_x(9), Y_PADDLE).unwrap().contains("sense"));
        assert!(describe(bit_x(2), Y_PADDLE).unwrap().contains("DEPOSIT"));
        for (i, (up, _)) in CONTROLS.iter().enumerate() {
            let s = describe(ctl_x(i), Y_PADDLE - 10.0).unwrap();
            check(&s, up);
            // both halves of a paddle say the same
            assert_eq!(describe(ctl_x(i), Y_PADDLE + 10.0), Some(s));
        }
    }

    #[test]
    fn every_light_has_a_tooltip() {
        let mut seen = Vec::new();
        for (lamp, x, y) in lamps() {
            assert_eq!(lamp_at(x, y), Some(lamp));
            // the label under the light counts too
            assert_eq!(lamp_at(x, y + 19.0), Some(lamp));
            let s = describe(x, y).unwrap();
            let name = match lamp {
                Lamp::Status(r, i) => STATUS_ROWS[r][i].0.to_string(),
                Lamp::Output(b) => format!("Programmed output bit {b}"),
                Lamp::Data(b) => format!("D{b}"),
                Lamp::Addr(b) => format!("A{b}"),
            };
            check(&s, &name);
            assert!(!seen.contains(&s), "{s} twice");
            seen.push(s);
        }
        assert_eq!(seen.len(), 8 + 8 + 16 + 12);
    }

    #[test]
    fn blank_panel_has_no_part() {
        assert_eq!(describe(10.0, 20.0), None);
        assert_eq!(describe(WIDTH as f64 - 10.0, Y_ROW2), None);
        assert_eq!(describe(CTL_X0 - 40.0, Y_PADDLE), None);
        gtk::pango::parse_markup(&overview(), '\0').unwrap();
    }

    fn inside(r: (f32, f32, f32, f32), x: f64, y: f64) -> bool {
        let (rx, ry, rw, rh) = (r.0 as f64, r.1 as f64, r.2 as f64, r.3 as f64);
        (rx..=rx + rw).contains(&x) && (ry..=ry + rh).contains(&y)
    }

    #[test]
    fn tour_regions_cover_their_parts() {
        for p in Part::ALL {
            let r = region(p);
            assert!(r.0 >= 0.0 && r.1 >= 0.0 && r.2 > 0.0 && r.3 > 0.0, "{p:?}");
            assert!(r.0 + r.2 <= WIDTH as f32, "{p:?} {r:?}");
            assert!(r.1 + r.3 <= HEIGHT as f32, "{p:?} {r:?}");
        }
        // every light, its glow and its label, in the region for its group
        for (lamp, x, y) in lamps() {
            let part = match lamp {
                Lamp::Addr(_) => Part::AddressLights,
                Lamp::Output(_) | Lamp::Data(_) => Part::OutputDataLights,
                Lamp::Status(..) => Part::StatusLights,
            };
            for p in Part::ALL {
                let want = p == part;
                for (dx, dy) in [(0.0, 0.0), (-15.0, -15.0), (15.0, 24.0)] {
                    assert_eq!(inside(region(p), x + dx, y + dy), want, "{lamp:?} {p:?}");
                }
            }
        }
        // the headings over the lights (8.5 pt capitals)
        let heading = |p: Part, x: f64, y: f64| inside(region(p), x, y - 6.0);
        assert!(heading(Part::OutputDataLights, bit_x(12), 54.0));
        assert!(heading(Part::OutputDataLights, bit_x(4), 54.0));
        assert!(heading(Part::AddressLights, bit_x(8), 120.0));
        assert!(heading(Part::StatusLights, led_x(2), 54.0));
        // the paddles, both ways, and the labels above and below
        for b in 0..16u8 {
            for y in [
                Y_PADDLE - PADDLE_TRAVEL - PADDLE_H / 2.0,
                Y_PADDLE + PADDLE_TRAVEL + PADDLE_H / 2.0,
                Y_PADDLE - 46.0 - 6.0,
                HEIGHT as f64 - 12.0,
            ] {
                assert!(inside(region(Part::Switches), bit_x(b), y), "paddle {b}");
            }
        }
        // each control paddle, both ways and its labels, in its group only
        let group = |i: usize| match i {
            0..=1 => Part::RunControls,
            _ => Part::MemoryControls,
        };
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 10, 10).unwrap();
        let cr = cairo::Context::new(&surface).unwrap();
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(8.5);
        for i in 0..CONTROLS.len() {
            for p in Part::ALL {
                let want = p == group(i);
                for y in [
                    Y_PADDLE - 46.0 - 6.0,
                    Y_PADDLE - PADDLE_TRAVEL - PADDLE_H / 2.0,
                    Y_PADDLE + PADDLE_TRAVEL + PADDLE_H / 2.0,
                    Y_PADDLE + 52.0,
                ] {
                    assert_eq!(inside(region(p), ctl_x(i), y), want, "paddle {i} {p:?}");
                }
            }
            // the labels fit across the group
            let (up, down) = ctl_labels(i);
            for s in [up, down] {
                let w = cr.text_extents(s).unwrap().width();
                for x in [ctl_x(i) - w / 2.0, ctl_x(i) + w / 2.0] {
                    assert!(inside(region(group(i)), x, Y_PADDLE), "{s}");
                }
            }
        }
    }
}
