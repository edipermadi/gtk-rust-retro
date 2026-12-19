mod cpu;
mod loader;
mod machine;
mod monitor;

use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use machine::{CPU_HZ, Key, Sdk85};
use retro_common::debug;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

const TURBO: f64 = 20.0;

const CSS: &str = r#"
.sdk-board { background: #234a2f; padding: 18px; }
.sdk-display { background: #160707; border-radius: 6px; border: 3px solid #060202; }
.sdk-key {
    background: #ece9df; color: #1a1a1a; border-radius: 5px;
    font-family: sans-serif;
    box-shadow: 0 3px 0 #8c897f, 0 4px 4px rgba(0,0,0,0.45);
}
.sdk-key.fn { background: #2f4f7a; color: #f0f0f0; box-shadow: 0 3px 0 #17283f, 0 4px 4px rgba(0,0,0,0.45); }
.sdk-key.sys { background: #b53a2c; color: #fff; box-shadow: 0 3px 0 #6a1e16, 0 4px 4px rgba(0,0,0,0.45); }
.sdk-key.down { box-shadow: 0 1px 0 #555; margin-top: 2px; }
.sdk-field { color: #d8e8dc; font-weight: 700; font-size: 11px; font-family: sans-serif; }
.sdk-pin { color: #e0ece4; font-weight: 700; font-size: 11px; font-family: sans-serif; }
.sdk-status { color: #c8dccf; font-family: monospace; font-size: 12px; }
"#;

struct Config {
    expand: bool,
    program: Option<String>,
    debug: Option<u16>,
}

struct State {
    m: Sdk85,
    expand: bool,
    last: Option<Instant>,
    turbo: bool,
    note: Option<String>,
    /// How long SOD was high in the last frame, for the LED's brightness.
    sod_on: f64,
}

fn parse_args() -> Result<Config, String> {
    let mut cfg = Config {
        expand: false,
        program: None,
        debug: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--expand" => cfg.expand = true,
            "--debug" => cfg.debug = Some(debug::port_arg("--debug", args.next())?),
            "-h" | "--help" => {
                println!(
                    "usage: sdk85 [--expand] [--debug PORT] [PROGRAM[@ADDR]]\n\n\
                     PROGRAM: Intel HEX (.hex) or raw binary (loads at 2000H\n\
                     unless @ADDR is given).\n\
                     --expand  add the second 8155 (RAM at 2800H-28FFH, ports 28H-2DH)\n\
                     --debug PORT  accept debug commands on 127.0.0.1:PORT"
                );
                std::process::exit(0);
            }
            _ if cfg.program.is_none() => cfg.program = Some(a),
            _ => return Err(format!("unexpected argument: {a}")),
        }
    }
    Ok(cfg)
}

fn main() -> glib::ExitCode {
    let cfg = match parse_args() {
        Ok(c) => Rc::new(c),
        Err(e) => {
            eprintln!("sdk85: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    let app = gtk::Application::builder()
        .application_id("io.github.edipermadi.Sdk85")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| build_ui(app, &cfg));
    app.run_with_args::<&str>(&[])
}

fn map_key(keyval: gdk::Key) -> Option<Key> {
    use gdk::Key as K;
    let k = match keyval {
        K::comma | K::space => Key::Next,
        K::period | K::Return | K::KP_Enter | K::KP_Decimal => Key::Exec,
        K::g | K::G => Key::Go,
        K::m | K::M => Key::SubstMem,
        K::x | K::X => Key::ExamReg,
        K::s | K::S => Key::SingleStep,
        K::F12 => Key::Reset,
        K::Escape => Key::VectIntr,
        _ => Key::Hex(keyval.to_unicode()?.to_digit(16)? as u8),
    };
    Some(k)
}

fn load_note(r: Result<loader::Loaded, String>) -> String {
    match r {
        Ok(l) => format!(
            "Loaded {} bytes at {:04X} - press GO then EXEC (.)",
            l.bytes, l.start
        ),
        Err(e) => format!("Load failed: {e}"),
    }
}

/// (label, register, key, style)
type KeyDef = (&'static str, &'static str, Key, &'static str);

const KEYPAD: [[KeyDef; 6]; 4] = [
    [
        ("RESET", "", Key::Reset, "sys"),
        ("VECT\nINTR", "", Key::VectIntr, "sys"),
        ("C", "", Key::Hex(0xC), ""),
        ("D", "", Key::Hex(0xD), ""),
        ("E", "", Key::Hex(0xE), ""),
        ("F", "", Key::Hex(0xF), ""),
    ],
    [
        ("SINGLE\nSTEP", "", Key::SingleStep, "fn"),
        ("GO", "", Key::Go, "fn"),
        ("8", "H", Key::Hex(8), ""),
        ("9", "L", Key::Hex(9), ""),
        ("A", "", Key::Hex(0xA), ""),
        ("B", "", Key::Hex(0xB), ""),
    ],
    [
        ("SUBST\nMEM", "", Key::SubstMem, "fn"),
        ("EXAM\nREG", "", Key::ExamReg, "fn"),
        ("4", "SPH", Key::Hex(4), ""),
        ("5", "SPL", Key::Hex(5), ""),
        ("6", "PCH", Key::Hex(6), ""),
        ("7", "PCL", Key::Hex(7), ""),
    ],
    [
        ("NEXT\n,", "", Key::Next, "fn"),
        ("EXEC\n.", "", Key::Exec, "fn"),
        ("0", "", Key::Hex(0), ""),
        ("1", "", Key::Hex(1), ""),
        ("2", "", Key::Hex(2), ""),
        ("3", "", Key::Hex(3), ""),
    ],
];

fn build_ui(app: &gtk::Application, cfg: &Config) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("no display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let mut state = State {
        m: Sdk85::new(cfg.expand),
        expand: cfg.expand,
        last: None,
        turbo: false,
        note: None,
        sod_on: 0.0,
    };
    if let Some(p) = &cfg.program {
        let (path, addr) = loader::split_address(p);
        state.note = Some(load_note(loader::load_program(&mut state.m, &path, addr)));
    }
    let state = Rc::new(RefCell::new(state));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("SDK-85")
        .resizable(false)
        .build();

    // ---- header bar
    let header = gtk::HeaderBar::new();
    let open_btn = gtk::Button::from_icon_name("document-open-symbolic");
    open_btn.set_tooltip_text(Some("Load program (Intel HEX or binary)"));
    let power_btn = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_btn.set_tooltip_text(Some("Power cycle (clears memory)"));
    let turbo_btn = gtk::ToggleButton::with_label("Turbo");
    turbo_btn.set_tooltip_text(Some("Run the CPU 20x faster than 3.072 MHz"));
    for b in [open_btn.upcast_ref::<gtk::Widget>(), power_btn.upcast_ref()] {
        b.set_focusable(false);
        header.pack_start(b);
    }
    turbo_btn.set_focusable(false);
    header.pack_end(&turbo_btn);
    window.set_titlebar(Some(&header));

    // ---- display
    let display = gtk::DrawingArea::new();
    display.set_content_width(6 * 54 + 40 + 60);
    display.set_content_height(110);
    display.add_css_class("sdk-display");
    {
        let state = state.clone();
        display.set_draw_func(move |_, cr, w, h| {
            draw_display(cr, w as f64, h as f64, &state.borrow().m.digits());
        });
    }
    let fields = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    for (text, align) in [("ADDRESS", 0.33), ("DATA", 0.8)] {
        let l = gtk::Label::new(Some(text));
        l.add_css_class("sdk-field");
        l.set_hexpand(true);
        l.set_xalign(align);
        fields.append(&l);
    }

    // ---- keypad
    let grid = gtk::Grid::builder()
        .row_spacing(10)
        .column_spacing(10)
        .halign(gtk::Align::Center)
        .build();
    let mut key_widgets: Vec<(Key, gtk::Label)> = Vec::new();
    for (r, row) in KEYPAD.iter().enumerate() {
        for (c, &(text, reg, key, style)) in row.iter().enumerate() {
            let label = gtk::Label::new(None);
            if text.len() > 1 {
                label.set_markup(&format!("<span size='8pt' weight='bold'>{text}</span>"));
            } else {
                let reg = if reg.is_empty() { " " } else { reg };
                label.set_markup(&format!(
                    "<span size='15pt' weight='bold'>{text}</span>\n<span size='7pt' weight='bold'>{reg}</span>"
                ));
            }
            label.set_justify(gtk::Justification::Center);
            label.set_size_request(64, 58);
            label.add_css_class("sdk-key");
            if !style.is_empty() {
                label.add_css_class(style);
            }
            label.set_cursor_from_name(Some("pointer"));
            let gesture = gtk::GestureClick::new();
            {
                let (state, label) = (state.clone(), label.clone());
                gesture.connect_pressed(move |_, _, _, _| {
                    label.add_css_class("down");
                    state.borrow_mut().m.key(key);
                });
            }
            let release = {
                let label = label.clone();
                move || label.remove_css_class("down")
            };
            let r2 = release.clone();
            gesture.connect_released(move |_, _, _, _| release());
            gesture.connect_stopped(move |_| r2());
            label.add_controller(gesture);
            grid.attach(&label, c as i32, r as i32, 1, 1);
            key_widgets.push((key, label));
        }
    }

    // ---- SID switch and SOD LED
    let pins = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    pins.set_halign(gtk::Align::Center);
    let sid_label = gtk::Label::new(Some("SID"));
    sid_label.add_css_class("sdk-pin");
    let sid = gtk::Switch::new();
    sid.set_focusable(false);
    sid.set_valign(gtk::Align::Center);
    sid.set_tooltip_text(Some("The 8085 serial input pin, read with RIM"));
    {
        let state = state.clone();
        sid.connect_active_notify(move |s| state.borrow_mut().m.cpu.sid = s.is_active());
    }
    let sod_led = gtk::DrawingArea::new();
    sod_led.set_content_width(22);
    sod_led.set_content_height(22);
    sod_led.set_tooltip_text(Some("The 8085 serial output pin, set with SIM"));
    {
        let state = state.clone();
        sod_led.set_draw_func(move |_, cr, w, h| {
            let b = state.borrow().sod_on;
            let (x, y) = (w as f64 / 2.0, h as f64 / 2.0);
            cr.arc(x, y, 8.0, 0.0, std::f64::consts::TAU);
            cr.set_source_rgb(0.25 + 0.75 * b, 0.05 + 0.2 * b, 0.03);
            cr.fill_preserve().ok();
            cr.set_source_rgb(0.05, 0.02, 0.02);
            cr.set_line_width(1.5);
            cr.stroke().ok();
        });
    }
    let sod_label = gtk::Label::new(Some("SOD"));
    sod_label.add_css_class("sdk-pin");
    sod_label.set_margin_start(24);
    pins.append(&sid_label);
    pins.append(&sid);
    pins.append(&sod_label);
    pins.append(&sod_led);

    // ---- layout
    // Open the window with the real two-line text: a non-resizable window
    // may not grow later if the label starts empty (one line).
    let status = gtk::Label::new(Some(&status_text(&state.borrow())));
    status.add_css_class("sdk-status");
    status.set_xalign(0.0);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_max_width_chars(56);

    let board = gtk::Box::new(gtk::Orientation::Vertical, 8);
    board.add_css_class("sdk-board");
    board.append(&display);
    board.append(&fields);
    grid.set_margin_top(10);
    board.append(&grid);
    board.append(&pins);
    board.append(&status);
    window.set_child(Some(&board));

    // ---- physical keyboard
    let keys = gtk::EventControllerKey::new();
    {
        let state = state.clone();
        let key_widgets = key_widgets.clone();
        keys.connect_key_pressed(move |_, keyval, _, mods| {
            if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            let Some(key) = map_key(keyval) else {
                return glib::Propagation::Proceed;
            };
            state.borrow_mut().m.key(key);
            for (k, w) in &key_widgets {
                if *k == key {
                    w.add_css_class("down");
                }
            }
            glib::Propagation::Stop
        });
    }
    keys.connect_key_released(move |_, keyval, _, _| {
        if let Some(key) = map_key(keyval) {
            for (k, w) in &key_widgets {
                if *k == key {
                    w.remove_css_class("down");
                }
            }
        }
    });
    window.add_controller(keys);

    // ---- header actions
    {
        let state = state.clone();
        turbo_btn.connect_toggled(move |b| state.borrow_mut().turbo = b.is_active());
    }
    {
        let (state, sid) = (state.clone(), sid.clone());
        power_btn.connect_clicked(move |_| {
            let mut st = state.borrow_mut();
            st.m = Sdk85::new(st.expand);
            st.m.cpu.sid = sid.is_active();
            st.note = Some("Power cycled".into());
        });
    }
    {
        let (state, window) = (state.clone(), window.clone());
        open_btn.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("8085 programs"));
            for p in ["*.hex", "*.ihx", "*.bin", "*.HEX", "*.BIN"] {
                filter.add_pattern(p);
            }
            let all = gtk::FileFilter::new();
            all.set_name(Some("All files"));
            all.add_pattern("*");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&filter);
            filters.append(&all);
            let dialog = gtk::FileDialog::builder()
                .title("Load program")
                .modal(true)
                .filters(&filters)
                .build();
            let state = state.clone();
            dialog.open(Some(&window), gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else { return };
                let Some(path) = file.path() else { return };
                let mut st = state.borrow_mut();
                let r = loader::load_program(&mut st.m, &path, None);
                st.note = Some(load_note(r));
            });
        });
    }

    // ---- emulation loop, paced by the frame clock
    {
        let state = state.clone();
        let status = status.clone();
        let sod_led = sod_led.clone();
        display.add_tick_callback(move |da, _| {
            let mut st = state.borrow_mut();
            let now = Instant::now();
            let dt = st
                .last
                .map(|t| now.duration_since(t).as_secs_f64())
                .unwrap_or(0.0)
                .min(0.1);
            st.last = Some(now);
            let speed = if st.turbo { TURBO } else { 1.0 };
            let budget = (dt * CPU_HZ * speed) as u64;
            // Run in slices so SOD's brightness follows its duty cycle.
            let slices = 8;
            let mut on = 0;
            let was_running = !st.m.in_monitor();
            for _ in 0..slices {
                st.m.run(budget / slices);
                on += st.m.cpu.sod as u32;
            }
            if was_running && st.m.in_monitor() {
                st.note = None;
            }
            let b = on as f64 / slices as f64;
            if (b - st.sod_on).abs() > 0.01 {
                st.sod_on = b;
                sod_led.queue_draw();
            }
            let text = status_text(&st);
            if status.text() != text {
                status.set_text(&text);
            }
            da.queue_draw();
            glib::ControlFlow::Continue
        });
    }

    if let Some(port) = cfg.debug {
        let (state, turbo_btn) = (state.clone(), turbo_btn.clone());
        let sid = sid.clone();
        let windows = vec![("main", window.clone().upcast::<gtk::Window>())];
        let r = debug::serve(port, windows, DEBUG_HELP, move |c| {
            if c.name == "turbo" {
                // through the button, which updates the state itself
                turbo_btn.set_active(c.on_off(0)?);
                return Ok(String::new());
            }
            if c.name == "sid" {
                sid.set_active(c.on_off(0)?);
                return Ok(String::new());
            }
            debug_command(&mut state.borrow_mut(), c)
        });
        if let Err(e) = r {
            eprintln!("sdk85: can't open debug port {port}: {e}");
        }
    }

    window.present();
}

fn status_text(st: &State) -> String {
    let m = &st.m;
    let ram = if st.expand {
        "512 bytes RAM"
    } else {
        "256 bytes RAM"
    };
    let run = if m.in_monitor() {
        format!("monitor: {}", m.monitor_status())
    } else if m.cpu.halted {
        format!("halted at {:04X}", m.cpu.pc)
    } else {
        format!("running  PC {:04X}", m.cpu.pc)
    };
    let msg = m.message.as_ref().or(st.note.as_ref());
    format!("{ram} | {run}\n{}", msg.map(String::as_str).unwrap_or(" "))
}

/// Draw six seven-segment LEDs: four address digits and two data digits.
fn draw_display(cr: &cairo::Context, w: f64, h: f64, digits: &[u8; 6]) {
    cr.set_source_rgb(0.08, 0.025, 0.025);
    cr.paint().ok();

    let dh = h * 0.6;
    let dw = dh * 0.52;
    let pad = 24.0;
    let pitch = dw + pad;
    let group_gap = 44.0;
    let total = 6.0 * pitch - pad + group_gap;
    let x0 = (w - total - dh * 0.1) / 2.0;
    let y0 = (h - dh) / 2.0;
    let t = dw * 0.18;

    for (d, &segs) in digits.iter().enumerate() {
        let x = x0 + d as f64 * pitch + if d >= 4 { group_gap } else { 0.0 };
        cr.set_source_rgb(0.13, 0.035, 0.035);
        cr.rectangle(x - 10.0, y0 - 10.0, dw + 30.0, dh + 20.0);
        cr.fill().ok();
        for s in 0..8 {
            if s == 7 {
                cr.new_path();
                cr.arc(
                    x + dw + t * 1.2,
                    y0 + dh,
                    t * 0.6,
                    0.0,
                    std::f64::consts::TAU,
                );
            } else {
                segment_path(cr, x, y0, dw, dh, t, s);
            }
            if segs & (1 << s) != 0 {
                cr.set_source_rgba(1.0, 0.12, 0.05, 0.35);
                cr.set_line_width(t * 0.9);
                cr.stroke_preserve().ok();
                cr.set_source_rgb(1.0, 0.26, 0.03);
            } else {
                cr.set_source_rgb(0.23, 0.05, 0.04);
            }
            cr.fill().ok();
        }
    }
}

/// Path for segment `s` (0=a .. 6=g) of a slanted digit at (x, y).
fn segment_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, t: f64, s: usize) {
    let slant = 0.1;
    let g = t * 0.12;
    let half = t / 2.0;
    let pts: Vec<(f64, f64)> = match s {
        0 | 3 | 6 => {
            let yy = match s {
                0 => 0.0,
                3 => h,
                _ => h / 2.0,
            };
            let (x1, x2) = (g + half, w - g - half);
            vec![
                (x1 - half + g, yy),
                (x1, yy - half),
                (x2, yy - half),
                (x2 + half - g, yy),
                (x2, yy + half),
                (x1, yy + half),
            ]
        }
        _ => {
            let xx = if s == 1 || s == 2 { w } else { 0.0 };
            let (y1, y2) = if s == 1 || s == 5 {
                (g + half, h / 2.0 - g - half)
            } else {
                (h / 2.0 + g + half, h - g - half)
            };
            vec![
                (xx, y1 - half + g),
                (xx + half, y1),
                (xx + half, y2),
                (xx, y2 + half - g),
                (xx - half, y2),
                (xx - half, y1),
            ]
        }
    };
    cr.new_path();
    for (i, (px, py)) in pts.iter().enumerate() {
        let sx = x + px + (h - py) * slant;
        let sy = y + py;
        if i == 0 {
            cr.move_to(sx, sy);
        } else {
            cr.line_to(sx, sy);
        }
    }
    cr.close_path();
}

/// Print the digits as characters, then the raw segment bytes.
fn show_digits(segs: &[u8], split: usize) -> String {
    let text: String = segs
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            format!(
                "{}{}",
                if i == split { " " } else { "" },
                debug::seg_char(b)
            )
        })
        .collect();
    let raw: Vec<String> = segs.iter().map(|b| format!("{b:02X}")).collect();
    format!("{text}\n{}", raw.join(" "))
}

fn peek_len(c: &debug::Command) -> Result<u32, String> {
    match c.args.get(1) {
        Some(v) => Ok(debug::parse_num(v)?.min(0x1000)),
        None => Ok(16),
    }
}

const DEBUG_HELP: &str = "\
machine commands:
status                   the status line
regs                     CPU registers
peek ADDR [LEN]          dump memory (LEN default 10h; numbers are hex)
poke ADDR BYTE...        store bytes (RAM only)
key NAME...              press keys: 0-F exec(.) next(,) go subst exam step
                         reset vect
display                  what the LEDs show, then each digit's segments
sid on|off               the SID switch
load PATH[@ADDR]         load a program
turbo on|off             run 20x faster";

fn key_by_name(name: &str) -> Option<Key> {
    Some(match name.to_ascii_lowercase().as_str() {
        "exec" | "." => Key::Exec,
        "next" | "," => Key::Next,
        "go" => Key::Go,
        "subst" | "substmem" | "subst-mem" => Key::SubstMem,
        "exam" | "examreg" | "exam-reg" => Key::ExamReg,
        "step" | "singlestep" | "single-step" => Key::SingleStep,
        "reset" => Key::Reset,
        "vect" | "vectintr" | "vect-intr" | "intr" => Key::VectIntr,
        n if n.len() == 1 => Key::Hex(u8::from_str_radix(n, 16).ok()?),
        _ => return None,
    })
}

fn debug_command(st: &mut State, c: &debug::Command) -> debug::Reply {
    match c.name.as_str() {
        "status" => Ok(status_text(st)),
        "regs" => {
            let p = &st.m.cpu;
            Ok(format!(
                "PC={:04X} SP={:04X} A={:02X} F={:02X} BC={:04X} DE={:04X} HL={:04X} IE={} MASK={:X} HALT={} SOD={} SID={}",
                p.pc,
                p.sp,
                p.a,
                p.psw(),
                p.bc(),
                p.de(),
                p.hl(),
                p.ie as u8,
                p.mask,
                p.halted as u8,
                p.sod as u8,
                p.sid as u8
            ))
        }
        "peek" => {
            let a = c.num(0)?;
            let bytes: Vec<u8> = (0..peek_len(c)?)
                .map(|i| st.m.bus.peek(a.wrapping_add(i) as u16))
                .collect();
            Ok(debug::hex_dump(a, &bytes))
        }
        "poke" => {
            let a = c.num(0)?;
            if c.args.len() < 2 {
                return Err("poke ADDR BYTE...".into());
            }
            for (i, v) in c.args[1..].iter().enumerate() {
                let v = debug::parse_num(v)?;
                st.m.bus.poke(a.wrapping_add(i as u32) as u16, v as u8);
            }
            Ok(String::new())
        }
        "key" | "keys" => {
            let keys = c
                .args
                .iter()
                .map(|n| key_by_name(n).ok_or_else(|| format!("no key named {n}")))
                .collect::<Result<Vec<_>, _>>()?;
            if keys.is_empty() {
                return Err("key NAME...".into());
            }
            for k in keys {
                st.m.key(k);
            }
            Ok(show_digits(&st.m.digits(), 4))
        }
        "display" => Ok(show_digits(&st.m.digits(), 4)),
        "load" => {
            let (path, addr) = loader::split_address(c.rest.trim());
            let r = loader::load_program(&mut st.m, &path, addr);
            let ok = r.is_ok();
            let note = load_note(r);
            st.note = Some(note.clone());
            if ok { Ok(note) } else { Err(note) }
        }
        _ => Err(format!("unknown command {} (try help)", c.name)),
    }
}
