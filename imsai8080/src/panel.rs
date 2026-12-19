//! Drawing the front panel and finding which paddle a click lands on.

use crate::machine::{Panel, ST_HLTA, ST_INP, ST_INTA, ST_M1, ST_MEMR, ST_OUT, ST_STACK, ST_WO};
use gtk::cairo;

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

#[derive(Clone, Copy)]
enum Light {
    Status(u8),
    Inte,
    Prot,
    Run,
    Wait,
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
    for (i, (up, down)) in CONTROLS.iter().enumerate() {
        let pos = match pressed {
            Some((j, true)) if j == i => -1,
            Some((j, false)) if j == i => 1,
            _ => 0,
        };
        paddle(cr, ctl_x(i), pos, i % 2 == 0);
        cr.set_source_rgb(0.93, 0.93, 0.9);
        let up = if i == 1 { "SINGLE STEP" } else { up };
        let down = if i == 1 { "" } else { down };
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
}
