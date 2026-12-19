//! Drawing the front panel, finding which switch a click lands on, and
//! what a tooltip says about the part under the pointer.

use crate::machine::{Panel, ST_HLTA, ST_INP, ST_INTA, ST_M1, ST_MEMR, ST_OUT, ST_STACK, ST_WO};
use gtk::cairo;
use retro_common::tip;
use std::f64::consts::TAU;

pub const WIDTH: i32 = 880;
pub const HEIGHT: i32 = 450;

const X0: f64 = 150.0;
const PITCH: f64 = 40.0;
const GROUP_GAP: f64 = 12.0;
const STATUS_PITCH: f64 = 34.0;

const Y_ROW1: f64 = 100.0;
const Y_ROW2: f64 = 168.0;
const Y_SWITCH: f64 = 262.0;
const Y_CONTROL: f64 = 378.0;
const LEVER: f64 = 24.0;

/// The control switches: (up action, down action). Both are momentary.
pub const CONTROLS: [(&str, &str); 8] = [
    ("STOP", "RUN"),
    ("SINGLE STEP", ""),
    ("EXAMINE", "EXAMINE NEXT"),
    ("DEPOSIT", "DEPOSIT NEXT"),
    ("RESET", "CLR"),
    ("PROTECT", "UNPROTECT"),
    ("AUX", "AUX"),
    ("AUX", "AUX"),
];

/// The status lights: (label, status bit, tooltip title, what it shows).
const STATUS: [(&str, u8, &str, &str); 10] = [
    (
        "INTE",
        0,
        "INTE: interrupts enabled",
        "Lit when the processor will accept an interrupt: after an EI instruction. DI, an interrupt or RESET turns it off.",
    ),
    (
        "PROT",
        0,
        "PROT: protected",
        "Lit when the memory at the address shown is write-protected (see PROTECT). DEPOSIT and the program can't change it.",
    ),
    (
        "MEMR",
        ST_MEMR,
        "MEMR: memory read",
        "Lit while the processor reads memory: fetching instructions or loading data.",
    ),
    (
        "INP",
        ST_INP,
        "INP: input",
        "Lit while the processor reads an I/O port with an IN instruction, e.g. the serial board or the sense switches.",
    ),
    (
        "MI",
        ST_M1,
        "M1: machine cycle 1",
        "Lit while the processor fetches the first byte of an instruction (the opcode).",
    ),
    (
        "OUT",
        ST_OUT,
        "OUT: output",
        "Lit while the processor writes to an I/O port with an OUT instruction, e.g. sending a character to the terminal.",
    ),
    (
        "HLTA",
        ST_HLTA,
        "HLTA: halt acknowledge",
        "Lit when the processor has run a HLT instruction and stopped. RESET, or an interrupt, starts it again.",
    ),
    (
        "STACK",
        ST_STACK,
        "STACK: stack access",
        "Lit while the processor pushes to or pops from the stack (PUSH, POP, CALL, RET); the address lights show the stack pointer.",
    ),
    (
        "WO",
        ST_WO,
        "WO: write out (inverted)",
        "Lit when the processor is NOT writing. It goes dark while the processor writes to memory or an output port.",
    ),
    (
        "INT",
        ST_INTA,
        "INT: interrupt acknowledge",
        "Lit while the processor answers an interrupt request and reads the instruction the interrupting board supplies.",
    ),
];

/// The lights beside the address row: (label, tooltip title, what it shows).
const WAIT_HLDA: [(&str, &str, &str); 2] = [
    (
        "WAIT",
        "WAIT",
        "Lit when the processor is waiting: stopped with the STOP switch. Dark while it runs.",
    ),
    (
        "HLDA",
        "HLDA: hold acknowledge",
        "Lit when the processor has handed the bus to another board for direct memory access (DMA). Nothing here uses DMA, so it stays dark.",
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Address/data switch by bit number.
    Switch(u8),
    /// Control switch by index into `CONTROLS`, pushed up or down.
    Control(usize, bool),
}

/// x of the switch and lights for address bit `bit`, grouped in octal
/// triples like the original panel.
fn bit_x(bit: u8) -> f64 {
    X0 + (15 - bit) as f64 * PITCH + (5 - bit / 3) as f64 * GROUP_GAP
}

fn ctl_x(i: usize) -> f64 {
    let span = bit_x(0) - bit_x(15);
    bit_x(15) + i as f64 * span / (CONTROLS.len() - 1) as f64
}

fn status_x(i: usize) -> f64 {
    bit_x(15) + i as f64 * STATUS_PITCH
}

fn wait_x(i: usize) -> f64 {
    40.0 + i as f64 * 48.0
}

/// A light on the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lamp {
    /// By index into `STATUS`.
    Status(usize),
    Data(u8),
    Addr(u8),
    /// By index into `WAIT_HLDA`.
    Wait(usize),
}

/// Every light with its centre.
fn lamps() -> impl Iterator<Item = (Lamp, f64, f64)> {
    let status = (0..STATUS.len()).map(|i| (Lamp::Status(i), status_x(i), Y_ROW1));
    let data = (0..8).map(|b| (Lamp::Data(b), bit_x(b), Y_ROW1));
    let wait = (0..WAIT_HLDA.len()).map(|i| (Lamp::Wait(i), wait_x(i), Y_ROW2));
    let addr = (0..16).map(|b| (Lamp::Addr(b), bit_x(b), Y_ROW2));
    status.chain(data).chain(wait).chain(addr)
}

/// The light at (x, y), counting its label underneath.
fn lamp_at(x: f64, y: f64) -> Option<Lamp> {
    lamps()
        .find(|&(_, lx, ly)| (x - lx).abs() <= 14.0 && (ly - 14.0..=ly + 24.0).contains(&y))
        .map(|(l, _, _)| l)
}

fn describe_lamp(l: Lamp) -> String {
    match l {
        Lamp::Status(i) => tip(STATUS[i].2, STATUS[i].3),
        Lamp::Wait(i) => tip(WAIT_HLDA[i].1, WAIT_HLDA[i].2),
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
                    "Runs one instruction while stopped, then shows the next address and its byte.",
                ),
                2 => (
                    "EXAMINE / EXAMINE NEXT",
                    "Up: EXAMINE shows the address set on switches 15-0 and the byte stored there. Down: EXAMINE NEXT steps on to the next address. Only while stopped.",
                ),
                3 => (
                    "DEPOSIT / DEPOSIT NEXT",
                    "Up: DEPOSIT stores switches 7-0 at the address shown. Down: DEPOSIT NEXT steps to the next address and stores them there. Only while stopped, and not into protected memory.",
                ),
                4 => (
                    "RESET / CLR",
                    "Up: RESET restarts the processor at 0000h; memory is kept. Down: CLR clears the I/O boards (here it drops typed input still waiting).",
                ),
                5 => (
                    "PROTECT / UNPROTECT",
                    "Up: PROTECT write-protects the 1K block of memory holding the address shown. Down: UNPROTECT allows writes there again. Only while stopped.",
                ),
                _ => (
                    "AUX",
                    "Spare switch for add-on boards. Nothing is connected to it here.",
                ),
            };
            tip(name, what)
        }
    }
}

/// The tooltip for the switch or light at (x, y), in the same
/// coordinates as [`hit`].
pub fn describe(x: f64, y: f64) -> Option<String> {
    hit(x, y)
        .map(describe_hit)
        .or_else(|| lamp_at(x, y).map(describe_lamp))
}

/// The tooltip for the panel away from any switch or light.
pub fn overview() -> String {
    tip(
        "Altair 8800 front panel",
        "The lights show the address, data and status of the 8080 processor; the switches below enter addresses and data and control it. Hover over a part to see what it does.",
    )
}

pub fn hit(x: f64, y: f64) -> Option<Hit> {
    let near = |cx: f64, cy: f64| (x - cx).abs() <= 16.0 && (y - cy).abs() <= LEVER + 10.0;
    if let Some(bit) = (0..16).find(|&b| near(bit_x(b), Y_SWITCH)) {
        return Some(Hit::Switch(bit));
    }
    (0..CONTROLS.len())
        .find(|&i| near(ctl_x(i), Y_CONTROL))
        .map(|i| Hit::Control(i, y < Y_CONTROL))
}

/// The parts of the panel the tour points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The bottom row of lights: WAIT, HLDA and A15-A0.
    AddressLights,
    /// The top row of lights: the status lights and D7-D0.
    StatusDataLights,
    /// The 16 address/data switches with their labels.
    Switches,
    /// STOP/RUN and SINGLE STEP.
    RunControls,
    /// EXAMINE and DEPOSIT.
    MemoryControls,
    /// RESET/CLR, PROTECT/UNPROTECT and the two AUX switches.
    OtherControls,
}

#[cfg(test)]
impl Part {
    const ALL: [Part; 6] = [
        Part::AddressLights,
        Part::StatusDataLights,
        Part::Switches,
        Part::RunControls,
        Part::MemoryControls,
        Part::OtherControls,
    ];
}

/// Room around a light (its glow, and its label underneath) and the
/// heading above a row.
const LIGHT_MARGIN: f64 = 18.0;
const ROW_ABOVE: f64 = 36.0;
const ROW_BELOW: f64 = 24.0;

/// Where `part` is drawn, as (x, y, width, height) in panel coordinates.
pub fn region(part: Part) -> (f32, f32, f32, f32) {
    let rect = |x0: f64, x1: f64, y0: f64, y1: f64| {
        (x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32)
    };
    // half the gap between two control switches
    let half = (ctl_x(1) - ctl_x(0)) / 2.0 - 1.0;
    let controls = |a: usize, b: usize| {
        rect(
            ctl_x(a) - half,
            ctl_x(b) + half,
            Y_CONTROL - 48.0,
            Y_CONTROL + 52.0,
        )
    };
    match part {
        Part::AddressLights => rect(
            wait_x(0) - LIGHT_MARGIN,
            bit_x(0) + LIGHT_MARGIN,
            Y_ROW2 - ROW_ABOVE,
            Y_ROW2 + ROW_BELOW,
        ),
        Part::StatusDataLights => rect(
            status_x(0) - LIGHT_MARGIN,
            bit_x(0) + LIGHT_MARGIN,
            Y_ROW1 - ROW_ABOVE,
            Y_ROW1 + ROW_BELOW,
        ),
        Part::Switches => rect(
            bit_x(15) - LIGHT_MARGIN,
            bit_x(0) + LIGHT_MARGIN,
            Y_SWITCH - 54.0,
            Y_SWITCH + 52.0,
        ),
        Part::RunControls => controls(0, 1),
        Part::MemoryControls => controls(2, 3),
        Part::OtherControls => controls(4, CONTROLS.len() - 1),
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
        let glow = cairo::RadialGradient::new(x, y, 2.0, x, y, 15.0);
        glow.add_color_stop_rgba(0.0, 1.0, 0.15, 0.08, 0.55 * l);
        glow.add_color_stop_rgba(1.0, 1.0, 0.1, 0.05, 0.0);
        cr.set_source(&glow).ok();
        cr.arc(x, y, 15.0, 0.0, TAU);
        cr.fill().ok();
    }
    cr.new_path();
    cr.arc(x, y, 5.5, 0.0, TAU);
    cr.set_source_rgb(0.3 + 0.7 * l, 0.05 + 0.3 * l * l, 0.04 + 0.15 * l * l);
    cr.fill_preserve().ok();
    cr.set_source_rgb(0.05, 0.02, 0.02);
    cr.set_line_width(1.2);
    cr.stroke().ok();
}

/// A bat-handle toggle; `pos` is -1 (up), 0 (centre) or 1 (down).
fn toggle(cr: &cairo::Context, x: f64, y: f64, pos: i32) {
    // mounting nut
    cr.new_path();
    let nut = cairo::RadialGradient::new(x - 3.0, y - 3.0, 1.0, x, y, 11.0);
    nut.add_color_stop_rgb(0.0, 0.95, 0.95, 0.97);
    nut.add_color_stop_rgb(1.0, 0.45, 0.47, 0.52);
    cr.set_source(&nut).ok();
    cr.arc(x, y, 11.0, 0.0, TAU);
    cr.fill().ok();
    cr.arc(x, y, 5.0, 0.0, TAU);
    cr.set_source_rgb(0.15, 0.15, 0.17);
    cr.fill().ok();
    if pos == 0 {
        // lever pointing at the viewer
        let tip = cairo::RadialGradient::new(x - 2.0, y - 2.0, 1.0, x, y, 7.0);
        tip.add_color_stop_rgb(0.0, 1.0, 1.0, 1.0);
        tip.add_color_stop_rgb(1.0, 0.55, 0.57, 0.62);
        cr.set_source(&tip).ok();
        cr.arc(x, y, 6.5, 0.0, TAU);
        cr.fill().ok();
        return;
    }
    let dir = pos as f64;
    let end = y + dir * LEVER;
    // shadow
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
    cr.set_line_width(7.0);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.move_to(x + 3.0, y + 3.0);
    cr.line_to(x + 3.0, end + 3.0);
    cr.stroke().ok();
    // lever
    let grad = cairo::LinearGradient::new(x - 4.0, 0.0, x + 4.0, 0.0);
    grad.add_color_stop_rgb(0.0, 0.55, 0.57, 0.62);
    grad.add_color_stop_rgb(0.45, 0.98, 0.98, 1.0);
    grad.add_color_stop_rgb(1.0, 0.5, 0.52, 0.57);
    cr.set_source(&grad).ok();
    cr.set_line_width(6.0);
    cr.move_to(x, y);
    cr.line_to(x, end);
    cr.stroke().ok();
    cr.arc(x, end, 4.5, 0.0, TAU);
    cr.fill().ok();
    cr.set_line_cap(cairo::LineCap::Butt);
}

/// `pressed` is the control switch being held, if any.
pub fn draw(cr: &cairo::Context, p: &Panel, switches: u16, pressed: Option<(usize, bool)>) {
    let (w, h) = (WIDTH as f64, HEIGHT as f64);
    cr.set_source_rgb(0.13, 0.19, 0.33);
    cr.paint().ok();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);

    // light blue band with the name
    cr.set_source_rgb(0.56, 0.71, 0.86);
    cr.rectangle(0.0, 0.0, w, 44.0);
    cr.fill().ok();
    cr.set_source_rgb(0.1, 0.15, 0.28);
    cr.set_font_size(22.0);
    cr.move_to(24.0, 31.0);
    cr.show_text("ALTAIR 8800").ok();
    cr.set_font_size(11.0);
    cr.move_to(w - 160.0, 29.0);
    cr.show_text("COMPUTER").ok();

    let white = |cr: &cairo::Context| cr.set_source_rgb(0.93, 0.94, 0.97);
    let label = |cr: &cairo::Context, s: &str, x: f64, y: f64| {
        white(cr);
        text(cr, s, x, y, 8.0);
    };
    let mid = |hi: u8, lo: u8| (bit_x(hi) + bit_x(lo)) / 2.0;

    // ---- lights
    white(cr);
    text(cr, "STATUS", bit_x(15) + 4.5 * STATUS_PITCH, 70.0, 9.0);
    text(cr, "DATA", mid(7, 0), 70.0, 9.0);
    text(cr, "ADDRESS", mid(15, 0), 140.0, 9.0);
    for (i, (name, bit, _, _)) in STATUS.iter().enumerate() {
        let x = status_x(i);
        let level = match *name {
            "INTE" => p.inte as u8 as f32,
            "PROT" => p.prot as u8 as f32,
            _ => p.status[bit.trailing_zeros() as usize],
        };
        led(cr, x, Y_ROW1, level);
        label(cr, name, x, Y_ROW1 + 19.0);
    }
    for b in 0..8u8 {
        led(cr, bit_x(b), Y_ROW1, p.data[b as usize]);
        label(cr, &format!("D{b}"), bit_x(b), Y_ROW1 + 19.0);
    }
    for (i, ((name, _, _), on)) in WAIT_HLDA.iter().zip([p.wait, false]).enumerate() {
        let x = wait_x(i);
        led(cr, x, Y_ROW2, on as u8 as f32);
        label(cr, name, x, Y_ROW2 + 19.0);
    }
    for b in 0..16u8 {
        led(cr, bit_x(b), Y_ROW2, p.addr[b as usize]);
        label(cr, &format!("A{b}"), bit_x(b), Y_ROW2 + 19.0);
    }

    // ---- switches
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.5);
    cr.set_line_width(1.5);
    for (hi, lo) in [(15, 15), (14, 12), (11, 9), (8, 6), (5, 3), (2, 0)] {
        // octal group markers
        cr.move_to(bit_x(hi) - 14.0, Y_SWITCH - 36.0);
        cr.line_to(bit_x(lo) + 14.0, Y_SWITCH - 36.0);
        cr.stroke().ok();
    }
    white(cr);
    text(cr, "SENSE SW.", mid(15, 8), Y_SWITCH - 42.0, 9.0);
    text(cr, "DATA", mid(7, 0), Y_SWITCH - 42.0, 9.0);
    for b in 0..16u8 {
        let up = switches & (1 << b) != 0;
        toggle(cr, bit_x(b), Y_SWITCH, if up { -1 } else { 1 });
        white(cr);
        text(cr, &b.to_string(), bit_x(b), Y_SWITCH + 46.0, 10.0);
    }
    for (i, (up, down)) in CONTROLS.iter().enumerate() {
        let pos = match pressed {
            Some((j, true)) if j == i => -1,
            Some((j, false)) if j == i => 1,
            _ => 0,
        };
        toggle(cr, ctl_x(i), Y_CONTROL, pos);
        white(cr);
        text(cr, up, ctl_x(i), Y_CONTROL - 36.0, 8.5);
        text(cr, down, ctl_x(i), Y_CONTROL + 44.0, 8.5);
    }
    let _ = h;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits() {
        assert_eq!(hit(bit_x(15), Y_SWITCH), Some(Hit::Switch(15)));
        assert_eq!(hit(bit_x(0) + 5.0, Y_SWITCH + 20.0), Some(Hit::Switch(0)));
        assert_eq!(hit(ctl_x(2), Y_CONTROL - 10.0), Some(Hit::Control(2, true)));
        assert_eq!(
            hit(ctl_x(7), Y_CONTROL + 10.0),
            Some(Hit::Control(7, false))
        );
        assert_eq!(hit(bit_x(3), Y_ROW2), None);
        assert!(bit_x(0) + 40.0 < WIDTH as f64);
        assert!(bit_x(15) + 9.0 * STATUS_PITCH + 20.0 < bit_x(7));
    }

    fn check(s: &str, name: &str) {
        assert!(s.starts_with(&format!("<b>{name}")), "{s}");
        gtk::pango::parse_markup(s, '\0').unwrap_or_else(|e| panic!("{s}: {e}"));
    }

    #[test]
    fn every_switch_has_a_tooltip() {
        for b in 0..16u8 {
            let s = describe(bit_x(b), Y_SWITCH).unwrap();
            check(&s, &format!("Switch {b}: address A{b}"));
            assert_eq!(describe(bit_x(b), Y_SWITCH - LEVER), Some(s));
        }
        assert!(describe(bit_x(9), Y_SWITCH).unwrap().contains("sense"));
        assert!(describe(bit_x(2), Y_SWITCH).unwrap().contains("DEPOSIT"));
        for (i, (up, _)) in CONTROLS.iter().enumerate() {
            let s = describe(ctl_x(i), Y_CONTROL - 10.0).unwrap();
            check(&s, up);
            // both halves of a control switch say the same
            assert_eq!(describe(ctl_x(i), Y_CONTROL + 10.0), Some(s));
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
                Lamp::Status(i) => STATUS[i].0.replace("MI", "M1"),
                Lamp::Wait(i) => WAIT_HLDA[i].0.to_string(),
                Lamp::Data(b) => format!("D{b}"),
                Lamp::Addr(b) => format!("A{b}"),
            };
            check(&s, &name);
            assert!(!seen.contains(&s), "{s} twice");
            seen.push(s);
        }
        assert_eq!(seen.len(), STATUS.len() + 8 + WAIT_HLDA.len() + 16);
    }

    #[test]
    fn blank_panel_has_no_part() {
        assert_eq!(describe(10.0, 20.0), None);
        assert_eq!(describe(WIDTH as f64 - 10.0, Y_ROW2), None);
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
        // every light, its glow and its label, in the region for its row
        for (lamp, x, y) in lamps() {
            let part = match lamp {
                Lamp::Addr(_) | Lamp::Wait(_) => Part::AddressLights,
                Lamp::Status(_) | Lamp::Data(_) => Part::StatusDataLights,
            };
            for p in Part::ALL {
                let want = p == part;
                for (dx, dy) in [(0.0, 0.0), (-14.0, -14.0), (14.0, 24.0)] {
                    assert_eq!(inside(region(p), x + dx, y + dy), want, "{lamp:?} {p:?}");
                }
            }
        }
        // the row headings
        assert!(inside(region(Part::AddressLights), bit_x(8), 140.0 - 6.0));
        assert!(inside(region(Part::StatusDataLights), bit_x(4), 70.0 - 6.0));
        // the switches, both lever ends, and the labels above and below
        for b in 0..16u8 {
            let x = bit_x(b);
            for y in [Y_SWITCH - LEVER, Y_SWITCH + LEVER, Y_SWITCH + 46.0] {
                assert!(inside(region(Part::Switches), x, y), "switch {b}");
            }
            assert!(inside(region(Part::Switches), x, Y_SWITCH - 42.0 - 9.0));
        }
        // each control switch, both ways and its labels, in its group only
        let group = |i: usize| match i {
            0..=1 => Part::RunControls,
            2..=3 => Part::MemoryControls,
            _ => Part::OtherControls,
        };
        for i in 0..CONTROLS.len() {
            for p in Part::ALL {
                let want = p == group(i);
                for y in [Y_CONTROL - 36.0 - 8.0, Y_CONTROL - LEVER, Y_CONTROL + 44.0] {
                    assert_eq!(inside(region(p), ctl_x(i), y), want, "control {i} {p:?}");
                }
            }
        }
        // the widest label of a group fits across it
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 10, 10).unwrap();
        let cr = cairo::Context::new(&surface).unwrap();
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(8.5);
        for (i, (up, down)) in CONTROLS.iter().enumerate() {
            let r = region(group(i));
            for s in [up, down] {
                let w = cr.text_extents(s).unwrap().width();
                assert!(inside(r, ctl_x(i) - w / 2.0, Y_CONTROL), "{s}");
                assert!(inside(r, ctl_x(i) + w / 2.0, Y_CONTROL), "{s}");
            }
        }
    }
}
