//! Drawing the front panel and finding which switch a click lands on.

use crate::machine::{Panel, ST_HLTA, ST_INP, ST_INTA, ST_M1, ST_MEMR, ST_OUT, ST_STACK, ST_WO};
use gtk::cairo;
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

const STATUS: [(&str, u8); 10] = [
    ("INTE", 0),
    ("PROT", 0),
    ("MEMR", ST_MEMR),
    ("INP", ST_INP),
    ("MI", ST_M1),
    ("OUT", ST_OUT),
    ("HLTA", ST_HLTA),
    ("STACK", ST_STACK),
    ("WO", ST_WO),
    ("INT", ST_INTA),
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

pub fn hit(x: f64, y: f64) -> Option<Hit> {
    let near = |cx: f64, cy: f64| (x - cx).abs() <= 16.0 && (y - cy).abs() <= LEVER + 10.0;
    if let Some(bit) = (0..16).find(|&b| near(bit_x(b), Y_SWITCH)) {
        return Some(Hit::Switch(bit));
    }
    (0..CONTROLS.len())
        .find(|&i| near(ctl_x(i), Y_CONTROL))
        .map(|i| Hit::Control(i, y < Y_CONTROL))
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
    for (i, (name, bit)) in STATUS.iter().enumerate() {
        let x = bit_x(15) + i as f64 * STATUS_PITCH;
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
    for (i, (name, on)) in [("WAIT", p.wait), ("HLDA", false)].iter().enumerate() {
        let x = 40.0 + i as f64 * 48.0;
        led(cr, x, Y_ROW2, *on as u8 as f32);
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
}
