use retro_common::mos6502 as cpu;
mod kim;
mod loader;
mod riot;

use glib::translate::IntoGlib;
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use kim::{KEY_AD, KEY_DA, KEY_GO, KEY_PC, KEY_PLUS, Key, Kim};
use retro_common::debug;
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

const CPU_HZ: f64 = 1_000_000.0;
const TURBO: f64 = 25.0;

const CSS: &str = r#"
.kim-board { background: #20402c; padding: 18px; }
.kim-display { background: #120606; border-radius: 6px; border: 3px solid #050202; }
.kim-key {
    background: #ece8da; color: #1c1c1c; border-radius: 5px;
    font-weight: 700; font-size: 15px; font-family: sans-serif;
    box-shadow: 0 3px 0 #8d8a7f, 0 4px 4px rgba(0,0,0,0.45);
}
.kim-key.fn { background: #d9d2b4; font-size: 13px; }
.kim-key.down { background: #b8b2a0; box-shadow: 0 1px 0 #8d8a7f; }
.kim-sst { color: #e8e8e0; font-weight: 700; font-size: 12px; }
.kim-status { color: #c8d8c8; font-family: monospace; font-size: 12px; }
.kim-tty textview, .kim-tty textview text {
    background: #f4f0e0; color: #202020; font-family: monospace; font-size: 13px;
}
"#;

struct Config {
    rom_dir: Option<PathBuf>,
    expand: bool,
    program: Option<String>,
    debug: Option<u16>,
}

struct State {
    kim: Kim,
    rom: Option<Vec<u8>>,
    rom_src: Option<PathBuf>,
    expand: bool,
    frame: [[f32; 7]; 6],
    last: Option<Instant>,
    turbo: bool,
    held: HashSet<u32>,
    note: Option<String>,
    /// Keys pressed from the debug port, waiting their turn.
    key_queue: VecDeque<Key>,
    next_key: u64,
}

impl State {
    fn power_on(&mut self) {
        self.kim = Kim::new(self.rom.clone(), self.expand);
    }
}

fn parse_args() -> Result<Config, String> {
    let mut cfg = Config {
        rom_dir: None,
        expand: false,
        program: None,
        debug: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--rom-dir" => cfg.rom_dir = Some(args.next().ok_or("--rom-dir needs a value")?.into()),
            "--expand" => cfg.expand = true,
            "--debug" => cfg.debug = Some(debug::port_arg("--debug", args.next())?),
            "-h" | "--help" => {
                println!(
                    "usage: kim1 [--rom-dir DIR] [--expand] [--debug PORT] [PROGRAM[@ADDR]]\n\n\
                     PROGRAM: KIM paper tape (.ptp), Intel HEX (.hex) or raw binary\n\
                     (raw binaries load at $0200 unless @ADDR is given).\n\
                     --expand  add RAM at $0400-$13FF\n\
                     --rom-dir directory holding kim1.bin or 6530-002.bin/6530-003.bin\n\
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
            eprintln!("kim1: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    let app = gtk::Application::builder()
        .application_id("io.github.edipermadi.Kim1")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| build_ui(app, &cfg));
    app.run_with_args::<&str>(&[])
}

fn map_key(keyval: gdk::Key) -> Option<Key> {
    use gdk::Key as K;
    let k = match keyval {
        K::F1 | K::bracketleft => Key::Pad(KEY_AD),
        K::F2 | K::bracketright => Key::Pad(KEY_DA),
        K::F3 | K::p | K::P => Key::Pad(KEY_PC),
        K::F4 | K::plus | K::equal | K::KP_Add | K::space => Key::Pad(KEY_PLUS),
        K::F5 | K::Return | K::KP_Enter | K::g | K::G => Key::Pad(KEY_GO),
        K::Escape | K::s | K::S => Key::Stop,
        K::F12 | K::r | K::R => Key::Reset,
        _ => {
            let c = keyval.to_unicode()?;
            Key::Pad(c.to_digit(16)? as u8)
        }
    };
    Some(k)
}

fn build_ui(app: &gtk::Application, cfg: &Config) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("no display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let (rom, rom_src) = match loader::find_rom(cfg.rom_dir.as_deref()) {
        Some((r, p)) => (Some(r), Some(p)),
        None => (None, None),
    };
    let mut state = State {
        kim: Kim::new(rom.clone(), cfg.expand),
        rom,
        rom_src,
        expand: cfg.expand,
        frame: [[0.0; 7]; 6],
        last: None,
        turbo: false,
        held: HashSet::new(),
        note: None,
        key_queue: VecDeque::new(),
        next_key: 0,
    };
    if let Some(p) = &cfg.program {
        let (path, addr) = loader::split_address(p);
        state.note = Some(match loader::load_program(&mut state.kim, &path, addr) {
            Ok(l) => format!("Loaded {} bytes at ${:04X}", l.bytes, l.start),
            Err(e) => format!("Load failed: {e}"),
        });
    }
    let state = Rc::new(RefCell::new(state));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("KIM-1")
        .resizable(false)
        .build();

    // ---- header bar
    let header = gtk::HeaderBar::new();
    let open_btn = gtk::Button::from_icon_name("document-open-symbolic");
    open_btn.set_tooltip_text(Some("Load program (paper tape, Intel HEX or binary)"));
    let power_btn = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_btn.set_tooltip_text(Some("Power cycle (clears memory)"));
    let turbo_btn = gtk::ToggleButton::with_label("Turbo");
    turbo_btn.set_tooltip_text(Some("Run the CPU 25x faster than 1 MHz"));
    let tty_btn = gtk::ToggleButton::with_label("TTY");
    tty_btn.set_tooltip_text(Some("Show the teletype (built-in monitor only)"));
    for b in [open_btn.upcast_ref::<gtk::Widget>(), power_btn.upcast_ref()] {
        b.set_focusable(false);
        header.pack_start(b);
    }
    for b in [&tty_btn, &turbo_btn] {
        b.set_focusable(false);
        header.pack_end(b);
    }
    window.set_titlebar(Some(&header));

    // ---- display
    let display = gtk::DrawingArea::new();
    display.set_content_width(6 * 64 + 40 + 40);
    display.set_content_height(124);
    display.add_css_class("kim-display");
    {
        let state = state.clone();
        display.set_draw_func(move |_, cr, w, h| {
            draw_display(cr, w as f64, h as f64, &state.borrow().frame);
        });
    }

    // ---- keypad
    let grid = gtk::Grid::builder()
        .row_spacing(10)
        .column_spacing(10)
        .halign(gtk::Align::Center)
        .build();
    let layout: [[(&str, Option<Key>); 4]; 6] = [
        [
            ("GO", Some(Key::Pad(KEY_GO))),
            ("ST", Some(Key::Stop)),
            ("RS", Some(Key::Reset)),
            ("", None),
        ],
        [
            ("AD", Some(Key::Pad(KEY_AD))),
            ("DA", Some(Key::Pad(KEY_DA))),
            ("PC", Some(Key::Pad(KEY_PC))),
            ("+", Some(Key::Pad(KEY_PLUS))),
        ],
        [
            ("C", Some(Key::Pad(0xC))),
            ("D", Some(Key::Pad(0xD))),
            ("E", Some(Key::Pad(0xE))),
            ("F", Some(Key::Pad(0xF))),
        ],
        [
            ("8", Some(Key::Pad(8))),
            ("9", Some(Key::Pad(9))),
            ("A", Some(Key::Pad(0xA))),
            ("B", Some(Key::Pad(0xB))),
        ],
        [
            ("4", Some(Key::Pad(4))),
            ("5", Some(Key::Pad(5))),
            ("6", Some(Key::Pad(6))),
            ("7", Some(Key::Pad(7))),
        ],
        [
            ("0", Some(Key::Pad(0))),
            ("1", Some(Key::Pad(1))),
            ("2", Some(Key::Pad(2))),
            ("3", Some(Key::Pad(3))),
        ],
    ];
    let mut key_widgets: Vec<(Key, gtk::Label)> = Vec::new();
    for (r, row) in layout.iter().enumerate() {
        for (c, (text, key)) in row.iter().enumerate() {
            let Some(key) = *key else { continue };
            let label = gtk::Label::new(Some(text));
            label.set_size_request(58, 46);
            label.add_css_class("kim-key");
            if text.len() > 1 || *text == "+" {
                label.add_css_class("fn");
            }
            label.set_cursor_from_name(Some("pointer"));
            let gesture = gtk::GestureClick::new();
            {
                let (state, label) = (state.clone(), label.clone());
                gesture.connect_pressed(move |_, _, _, _| {
                    label.add_css_class("down");
                    state.borrow_mut().kim.key_down(key);
                });
            }
            let release = {
                let (state, label) = (state.clone(), label.clone());
                move || {
                    label.remove_css_class("down");
                    state.borrow_mut().kim.key_up(key);
                }
            };
            let r2 = release.clone();
            gesture.connect_released(move |_, _, _, _| release());
            gesture.connect_stopped(move |_| r2());
            label.add_controller(gesture);
            grid.attach(&label, c as i32, r as i32, 1, 1);
            key_widgets.push((key, label));
        }
    }
    let sst_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    sst_box.set_valign(gtk::Align::Center);
    let sst_label = gtk::Label::new(Some("SST"));
    sst_label.add_css_class("kim-sst");
    let sst = gtk::Switch::new();
    sst.set_focusable(false);
    sst.set_halign(gtk::Align::Center);
    sst.set_tooltip_text(Some("Single step: ST after every instruction"));
    {
        let state = state.clone();
        sst.connect_active_notify(move |s| state.borrow_mut().kim.sst = s.is_active());
    }
    sst_box.append(&sst_label);
    sst_box.append(&sst);
    grid.attach(&sst_box, 3, 0, 1, 1);

    // ---- teletype
    let tty_view = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::Char)
        .left_margin(6)
        .right_margin(6)
        .build();
    let tty_scroll = gtk::ScrolledWindow::builder()
        .child(&tty_view)
        .min_content_width(380)
        .vexpand(true)
        .build();
    let tty_entry = gtk::Entry::builder()
        .placeholder_text("Type and press Enter to send")
        .build();
    {
        let state = state.clone();
        tty_entry.connect_activate(move |e| {
            let mut st = state.borrow_mut();
            st.kim.tty_in.extend(e.text().bytes());
            st.kim.tty_in.push_back(b'\r');
            e.set_text("");
        });
    }
    let tty_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tty_box.add_css_class("kim-tty");
    tty_box.append(&tty_scroll);
    tty_box.append(&tty_entry);
    tty_box.set_visible(false);
    {
        let tty_box = tty_box.clone();
        tty_btn.connect_toggled(move |b| tty_box.set_visible(b.is_active()));
    }

    // ---- layout
    // Open the window with the real two-line text: a non-resizable window
    // may not grow later if the label starts empty (one line).
    let status = gtk::Label::new(Some(&status_text(&state.borrow())));
    status.add_css_class("kim-status");
    status.set_xalign(0.0);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_max_width_chars(44);

    let left = gtk::Box::new(gtk::Orientation::Vertical, 18);
    left.set_hexpand(true);
    left.append(&display);
    left.append(&grid);
    left.append(&status);
    let board = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    board.add_css_class("kim-board");
    board.append(&left);
    board.append(&tty_box);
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
            let mut st = state.borrow_mut();
            if st.held.insert(keyval.into_glib()) {
                st.kim.key_down(key);
                for (k, w) in &key_widgets {
                    if *k == key {
                        w.add_css_class("down");
                    }
                }
            }
            glib::Propagation::Stop
        });
    }
    {
        let state = state.clone();
        keys.connect_key_released(move |_, keyval, _, _| {
            let mut st = state.borrow_mut();
            if st.held.remove(&keyval.into_glib())
                && let Some(key) = map_key(keyval)
            {
                st.kim.key_up(key);
                for (k, w) in &key_widgets {
                    if *k == key {
                        w.remove_css_class("down");
                    }
                }
            }
        });
    }
    window.add_controller(keys);

    // ---- header actions
    {
        let state = state.clone();
        turbo_btn.connect_toggled(move |b| state.borrow_mut().turbo = b.is_active());
    }
    {
        let (state, sst, tty_view) = (state.clone(), sst.clone(), tty_view.clone());
        power_btn.connect_clicked(move |_| {
            let mut st = state.borrow_mut();
            st.power_on();
            st.kim.sst = sst.is_active();
            st.next_key = 0;
            st.note = Some("Power cycled".into());
            tty_view.buffer().set_text("");
        });
    }
    {
        let (state, window) = (state.clone(), window.clone());
        open_btn.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("KIM-1 programs"));
            for p in ["*.ptp", "*.pap", "*.hex", "*.ihx", "*.bin", "*.obj"] {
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
                let note = match loader::load_program(&mut st.kim, &path, None) {
                    Ok(l) => format!("Loaded {} bytes at ${:04X} - press GO", l.bytes, l.start),
                    Err(e) => format!("Load failed: {e}"),
                };
                st.note = Some(note);
            });
        });
    }

    // ---- emulation loop, paced by the frame clock
    {
        let state = state.clone();
        let status = status.clone();
        let tty_view = tty_view.clone();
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
            let cycles = (dt * CPU_HZ * speed) as u64;
            if cycles > 0 {
                feed_keys(&mut st);
                st.kim.run(cycles);
                st.frame = st.kim.display_frame();
            }
            if !st.kim.tty_out.is_empty() {
                let text = std::mem::take(&mut st.kim.tty_out);
                let buf = tty_view.buffer();
                buf.insert(&mut buf.end_iter(), &text.replace('\r', ""));
                let mark = buf.create_mark(None, &buf.end_iter(), false);
                tty_view.scroll_mark_onscreen(&mark);
                buf.delete_mark(&mark);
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
        let (sst, tty_view) = (sst.clone(), tty_view.clone());
        let windows = vec![("main", window.clone().upcast::<gtk::Window>())];
        let r = debug::serve(port, windows, DEBUG_HELP, move |c| {
            if c.name == "turbo" {
                // through the button, which updates the state itself
                turbo_btn.set_active(c.on_off(0)?);
                return Ok(String::new());
            }
            match c.name.as_str() {
                "sst" => {
                    sst.set_active(c.on_off(0)?);
                    return Ok(String::new());
                }
                "tty" => {
                    let b = tty_view.buffer();
                    return Ok(b.text(&b.start_iter(), &b.end_iter(), false).to_string());
                }
                _ => {}
            }
            debug_command(&mut state.borrow_mut(), c)
        });
        if let Err(e) = r {
            eprintln!("kim1: can't open debug port {port}: {e}");
        }
    }

    window.present();
}

fn status_text(st: &State) -> String {
    let k = &st.kim;
    let monitor = match &st.rom_src {
        Some(p) if k.uses_rom() => format!("ROM: {}", p.display()),
        _ => "Built-in monitor".to_string(),
    };
    let run = if k.in_monitor() {
        match k.entry_mode() {
            Some(kim::EntryMode::Address) => "monitor (address)".to_string(),
            Some(kim::EntryMode::Data) => "monitor (data)".to_string(),
            None => "monitor".to_string(),
        }
    } else {
        format!("running  PC ${:04X}", k.cpu.pc)
    };
    let msg = k.message.as_ref().or(st.note.as_ref());
    match msg {
        Some(m) => format!("{monitor} | {run}\n{m}"),
        None => format!("{monitor} | {run}\n "),
    }
}

/// Draw six seven-segment LEDs (4 address digits, gap, 2 data digits).
fn draw_display(cr: &cairo::Context, w: f64, h: f64, frame: &[[f32; 7]; 6]) {
    cr.set_source_rgb(0.07, 0.02, 0.02);
    cr.paint().ok();

    let dh = h * 0.62;
    let dw = dh * 0.52;
    let pitch = dw + 22.0;
    let group_gap = 34.0;
    let total = 6.0 * pitch - 22.0 + group_gap;
    let x0 = (w - total - dh * 0.1) / 2.0;
    let y0 = (h - dh) / 2.0;
    let t = dw * 0.18; // segment thickness

    for (d, segs) in frame.iter().enumerate() {
        let x = x0 + d as f64 * pitch + if d >= 4 { group_gap } else { 0.0 };
        // Each LED sits in its own dark window.
        cr.set_source_rgb(0.12, 0.03, 0.03);
        cr.rectangle(x - 10.0, y0 - 12.0, dw + 26.0, dh + 24.0);
        cr.fill().ok();
        for (s, &b) in segs.iter().enumerate() {
            segment_path(cr, x, y0, dw, dh, t, s);
            if b > 0.0 {
                let b = b as f64;
                cr.set_source_rgba(1.0, 0.12, 0.05, 0.35 * b);
                cr.set_line_width(t * 0.9);
                cr.stroke_preserve().ok();
                cr.set_source_rgb(0.35 + 0.65 * b, 0.06 + 0.2 * b * b, 0.03);
            } else {
                cr.set_source_rgb(0.22, 0.05, 0.04);
            }
            cr.fill().ok();
        }
    }
}

/// Path for segment `s` (0=a .. 6=g) of a slanted digit at (x, y).
fn segment_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, t: f64, s: usize) {
    let slant = 0.1;
    let g = t * 0.12; // gap between segments
    let half = t / 2.0;
    let pts: Vec<(f64, f64)> = match s {
        0 | 3 | 6 => {
            let yy = [0.0, h, h / 2.0][[0, 3, 6].iter().position(|&v| v == s).unwrap()];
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
poke ADDR BYTE...        store bytes
key NAME...              press keys, 0.15 s apart: 0-F AD DA + GO PC ST RS
display                  what the LEDs show, then each digit's segments
sst on|off               the single-step switch
type TEXT                send TEXT to the teletype (\\r \\n \\e \\xHH)
tty                      the teletype's text
load PATH[@ADDR]         load a program
turbo on|off             run 25x faster";

/// Emulated cycles between keys pressed from the debug port.
const KEY_GAP: u64 = 150_000;

fn key_by_name(name: &str) -> Option<Key> {
    Some(match name.to_ascii_lowercase().as_str() {
        "ad" => Key::Pad(KEY_AD),
        "da" => Key::Pad(KEY_DA),
        "+" | "plus" => Key::Pad(KEY_PLUS),
        "go" => Key::Pad(KEY_GO),
        "pc" => Key::Pad(KEY_PC),
        "st" | "stop" => Key::Stop,
        "rs" | "reset" => Key::Reset,
        n if n.len() == 1 => Key::Pad(u8::from_str_radix(n, 16).ok()?),
        _ => return None,
    })
}

/// Press the next queued debug key once the previous one has had time.
fn feed_keys(st: &mut State) {
    if st.kim.cpu.cycles < st.next_key {
        return;
    }
    if let Some(k) = st.key_queue.pop_front() {
        st.kim.key_down(k);
        st.kim.key_up(k);
        st.next_key = st.kim.cpu.cycles + KEY_GAP;
    }
}

fn debug_command(st: &mut State, c: &debug::Command) -> debug::Reply {
    match c.name.as_str() {
        "status" => Ok(status_text(st)),
        "regs" => {
            let p = &st.kim.cpu;
            Ok(format!(
                "PC={:04X} A={:02X} X={:02X} Y={:02X} SP={:02X} P={:02X}",
                p.pc, p.a, p.x, p.y, p.sp, p.p
            ))
        }
        "peek" => {
            let a = c.num(0)?;
            let bytes: Vec<u8> = (0..peek_len(c)?)
                .map(|i| st.kim.bus.peek(a.wrapping_add(i) as u16))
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
                st.kim.bus.poke(a.wrapping_add(i as u32) as u16, v as u8);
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
            st.key_queue.extend(keys);
            Ok(format!("{} keys queued", st.key_queue.len()))
        }
        "display" => {
            let segs: Vec<u8> = st
                .frame
                .iter()
                .map(|d| {
                    d.iter()
                        .enumerate()
                        .fold(0, |b, (i, &l)| if l > 0.3 { b | 1 << i } else { b })
                })
                .collect();
            Ok(show_digits(&segs, 4))
        }
        "type" => {
            let bytes = debug::unescape(c.rest)?;
            let n = bytes.len();
            st.kim.tty_in.extend(bytes);
            Ok(format!("{n} bytes queued"))
        }
        "load" => {
            let (path, addr) = loader::split_address(c.rest.trim());
            match loader::load_program(&mut st.kim, &path, addr) {
                Ok(l) => {
                    let n = format!("Loaded {} bytes at ${:04X}", l.bytes, l.start);
                    st.note = Some(n.clone());
                    Ok(n)
                }
                Err(e) => Err(format!("Load failed: {e}")),
            }
        }
        _ => Err(format!("unknown command {} (try help)", c.name)),
    }
}
