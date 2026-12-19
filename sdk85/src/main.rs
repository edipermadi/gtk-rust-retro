mod cpu;
mod loader;
mod machine;
mod monitor;

use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use machine::{CPU_HZ, Key, Sdk85};
use retro_common::tour::{Step, Target, Tour};
use retro_common::{debug, tip};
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

/// What a keypad key does in the monitor, and the PC keys that press it
/// (as in [`map_key`]).
fn key_tip(key: Key) -> String {
    let (name, what, keys) = match key {
        Key::Reset => (
            "RESET",
            "Resets the 8085 and starts the monitor afresh, with the user registers cleared. Memory is kept.",
            "F12",
        ),
        Key::VectIntr => (
            "VECT INTR: interrupt",
            "Sends an RST 7.5 interrupt to the running program, which continues at 20CEH in RAM. Ignored in the monitor.",
            "Esc",
        ),
        Key::SingleStep => (
            "SINGLE STEP",
            "Shows the PC; type another address if you like, then each NEXT runs one instruction. EXEC ends.",
            "S",
        ),
        Key::Go => (
            "GO: run",
            "Shows the PC; type a start address if you like, then EXEC runs the program.",
            "G",
        ),
        Key::SubstMem => (
            "SUBST MEM: substitute memory",
            "Type an address, then NEXT shows its byte. Type a new byte; NEXT stores it and moves on, EXEC stores it and ends.",
            "M",
        ),
        Key::ExamReg => (
            "EXAM REG: examine registers",
            "Then press a register key (A-F, H, L, SPH, SPL, PCH, PCL) to show it. Type a new value; NEXT stores it and shows the next register, EXEC ends.",
            "X",
        ),
        Key::Next => (
            "NEXT (,)",
            "Ends a field: stores what you typed and moves on to the next address or register. In SINGLE STEP, runs one instruction.",
            "Comma or Space",
        ),
        Key::Exec => (
            "EXEC (.)",
            "Finishes the command: stores what you typed and returns to the prompt. After GO, runs the program.",
            "Period or Enter",
        ),
        Key::Hex(d) => {
            let c = format!("{d:X}");
            let reg = match d {
                0xA..=0xE => format!("register {c}"),
                0xF => "register F (the flags)".into(),
                8 => "register H".into(),
                9 => "register L".into(),
                4 => "SPH, the stack pointer's high byte".into(),
                5 => "SPL, the stack pointer's low byte".into(),
                6 => "PCH, the program counter's high byte".into(),
                7 => "PCL, the program counter's low byte".into(),
                _ => String::new(),
            };
            let what = if reg.is_empty() {
                format!("Types the digit {c} into the address or data field.")
            } else {
                format!(
                    "Types the digit {c} into the address or data field. After EXAM REG, picks {reg}."
                )
            };
            return tip(&format!("Hex key {c}"), &format!("{what}\nKeyboard: {c}"));
        }
    };
    tip(name, &format!("{what}\nKeyboard: {keys}"))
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

/// The keypad keys the tour lights together, besides the hex keys.
const TOUR_COMMANDS: [Key; 4] = [Key::SingleStep, Key::Go, Key::SubstMem, Key::ExamReg];
const TOUR_ENDS: [Key; 2] = [Key::Next, Key::Exec];
const TOUR_SYSTEM: [Key; 2] = [Key::Reset, Key::VectIntr];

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
    open_btn.set_tooltip_markup(Some(&tip(
        "Load a program",
        "Intel HEX, or a raw binary loaded at 2000H. Then press GO and EXEC.",
    )));
    let power_btn = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_btn.set_tooltip_markup(Some(&tip(
        "Power",
        "Switches the SDK-85 off and on again, which clears memory.",
    )));
    let turbo_btn = gtk::ToggleButton::with_label("Turbo");
    turbo_btn.set_tooltip_markup(Some(&tip(
        "Turbo",
        "Runs the 8085 20 times faster than its 3.072 MHz.",
    )));
    let tour_btn = gtk::Button::with_label("?");
    tour_btn.set_tooltip_markup(Some(&tip(
        "Tour",
        "A short walk through the parts of the emulator.",
    )));
    for b in [
        open_btn.upcast_ref::<gtk::Widget>(),
        power_btn.upcast_ref(),
        tour_btn.upcast_ref(),
    ] {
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
    display.set_tooltip_markup(Some(&tip(
        "LED display",
        "The left four digits show an address, the right two the data there. \
         A running program can light the digits itself through the 8279.",
    )));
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
        l.set_tooltip_markup(Some(&tip(
            &format!("{text} field"),
            if text == "DATA" {
                "The two digits above: a byte of memory or a register."
            } else {
                "The four digits above: a memory address, or a register's name."
            },
        )));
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
            label.set_tooltip_markup(Some(&key_tip(key)));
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
    sid.set_tooltip_markup(Some(&tip(
        "SID switch",
        "Drives the 8085's serial input pin. A program reads it as bit 7 of RIM.",
    )));
    sid_label.set_tooltip_markup(sid.tooltip_markup().as_deref());
    {
        let state = state.clone();
        sid.connect_active_notify(move |s| state.borrow_mut().m.cpu.sid = s.is_active());
    }
    let sod_led = gtk::DrawingArea::new();
    sod_led.set_content_width(22);
    sod_led.set_content_height(22);
    sod_led.set_tooltip_markup(Some(&tip(
        "SOD LED",
        "Lights while the 8085's serial output pin is high. A program sets it with SIM.",
    )));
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
    sod_label.set_tooltip_markup(sod_led.tooltip_markup().as_deref());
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
    status.set_tooltip_markup(Some(&tip(
        "Status",
        "The RAM fitted and what the 8085 is doing: in the monitor (and which command), running or halted. \
         Below, the last message.",
    )));

    let board = gtk::Box::new(gtk::Orientation::Vertical, 8);
    board.add_css_class("sdk-board");
    board.append(&display);
    board.append(&fields);
    grid.set_margin_top(10);
    board.append(&grid);
    board.append(&pins);
    board.append(&status);
    let (tour, tour_layer) = Tour::new(&board);
    window.set_child(Some(&tour_layer));

    // ---- the tour
    {
        let keys = |pick: &dyn Fn(Key) -> bool| -> Target {
            Target::Area(
                key_widgets
                    .iter()
                    .filter(|(k, _)| pick(*k))
                    .map(|(_, w)| w.clone().upcast())
                    .collect(),
            )
        };
        let area = |ws: &[&gtk::Widget]| Target::Area(ws.iter().map(|w| (*w).clone()).collect());
        tour.set_steps(vec![
            Step::new(
                "Welcome to the SDK-85",
                "This short tour shows the parts of the emulator. Use Next and Back, \
                 or the arrow keys; Esc or \u{d7} closes it. Everything keeps working while \
                 you read, so try things as you go.",
                Target::Center,
            ),
            Step::new(
                "The display",
                "Six LED digits: the address field on the left and the data field on \
                 the right. The monitor shows an address and the byte there, or a \
                 register. A running program can light the digits itself through the 8279.",
                area(&[display.upcast_ref(), fields.upcast_ref()]),
            ),
            Step::new(
                "Hex keys",
                "Type addresses and data in hex. Your keyboard's 0\u{2013}9 and A\u{2013}F do \
                 the same.",
                keys(&|k| matches!(k, Key::Hex(_))),
            ),
            Step::new(
                "Commands",
                "SUBST MEM shows and changes memory. EXAM REG shows a register, picked \
                 with the hex key named on it. GO runs a program, and SINGLE STEP runs \
                 one instruction at a time.\n\
                 Keyboard: M, X, G and S.",
                keys(&|k| TOUR_COMMANDS.contains(&k)),
            ),
            Step::new(
                "NEXT and EXEC",
                "NEXT stores what you typed and moves on to the next address or \
                 register; in SINGLE STEP it runs one instruction. EXEC finishes the \
                 command, and after GO starts the program.\n\
                 Keyboard: comma or Space, period or Enter.",
                keys(&|k| TOUR_ENDS.contains(&k)),
            ),
            Step::new(
                "RESET and VECT INTR",
                "RESET restarts the monitor and keeps memory. VECT INTR sends an RST 7.5 \
                 interrupt to a running program, which goes on at 20CEH in RAM.\n\
                 Keyboard: F12 and Esc (Esc closes this tour first).",
                keys(&|k| TOUR_SYSTEM.contains(&k)),
            ),
            Step::new(
                "SID and SOD",
                "The 8085's serial pins. The SID switch drives the input, which a \
                 program reads as bit 7 of RIM. The SOD LED lights while the output is \
                 high; a program sets it with SIM.",
                area(&[pins.upcast_ref()]),
            ),
            Step::new(
                "Status line",
                "How much RAM is fitted and what the 8085 is doing: in the monitor (and \
                 which command), running or halted. Below it, the last message, such as \
                 what was just loaded.",
                area(&[status.upcast_ref()]),
            ),
            Step::new(
                "Load a program",
                "Opens Intel HEX files, or raw binaries loaded at 2000H. Then press GO \
                 and EXEC to run it.",
                Target::Header(open_btn.clone().upcast()),
            ),
            Step::new(
                "Power",
                "Switches the SDK-85 off and on again, which clears memory.",
                Target::Header(power_btn.clone().upcast()),
            ),
            Step::new(
                "Turbo",
                "Runs the 8085 20 times faster than its 3.072 MHz.",
                Target::Header(turbo_btn.clone().upcast()),
            ),
            Step::new(
                "Try it",
                "Press SUBST MEM, type 2000 and press NEXT: the display shows the byte \
                 at 2000H. Type 3E and press NEXT to store it and go on to 2001H; EXEC \
                 ends. Or load examples/counter.hex and press GO, then EXEC.\n\
                 The ? button runs this tour again.",
                Target::Center,
            ),
        ]);
        let t = tour.clone();
        tour_btn.connect_clicked(move |_| t.start());
        tour.take_keys(&window);
    }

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
        let (sid, tour) = (sid.clone(), tour.clone());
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
            if c.name == "tour" {
                return tour_command(&tour, c);
            }
            debug_command(&mut state.borrow_mut(), c)
        });
        if let Err(e) = r {
            eprintln!("sdk85: can't open debug port {port}: {e}");
        }
    }

    window.present();
    // The first time, the tour starts by itself.
    tour.first_run("sdk85");
}

/// `tour [start|next|back|close]`: move through the tour, and say which
/// step is shown.
fn tour_command(tour: &Tour, c: &debug::Command) -> debug::Reply {
    match c.args.first().map(|a| a.to_ascii_lowercase()).as_deref() {
        Some("start") => tour.start(),
        Some("next") => tour.next(),
        Some("back") => tour.back(),
        Some("close") => tour.close(),
        None | Some("status") => {}
        Some(a) => return Err(format!("tour start|next|back|close, not {a}")),
    }
    Ok(match tour.current() {
        Some((i, n, title)) => format!("step {} of {n}: {title}", i + 1),
        None => "not running".into(),
    })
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
turbo on|off             run 20x faster
tour [start|next|back|close]  run the UI tour, or say which step is shown";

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

#[cfg(test)]
mod tests {
    use super::*;

    /// The PC key a tooltip names.
    fn named_key(name: &str) -> gdk::Key {
        match name {
            "Enter" => gdk::Key::Return,
            "Esc" => gdk::Key::Escape,
            "Space" => gdk::Key::space,
            "Comma" => gdk::Key::comma,
            "Period" => gdk::Key::period,
            n if n.len() == 1 => gdk::Key::from_name(n.to_lowercase()).expect(n),
            n => gdk::Key::from_name(n).expect(n),
        }
    }

    #[test]
    fn every_key_has_a_tooltip() {
        for (r, row) in KEYPAD.iter().enumerate() {
            for (c, &(text, reg, k, _)) in row.iter().enumerate() {
                let t = key_tip(k);
                let (_, plain, _) = gtk::pango::parse_markup(&t, '\0').expect(&t);
                assert!(plain.contains("\nKeyboard: "), "{plain}");
                // every shortcut named really presses this key
                let shortcut = plain.rsplit("Keyboard: ").next().unwrap();
                for name in shortcut.split(" or ").flat_map(|s| s.split(", ")) {
                    assert_eq!(map_key(named_key(name)), Some(k), "{r},{c}: {plain}");
                }
                // the register printed on the key is the one the tooltip names
                if !reg.is_empty() {
                    assert!(plain.contains(reg), "{text}: {plain}");
                }
            }
        }
        assert!(key_tip(Key::Hex(0xB)).starts_with("<b>Hex key B</b>"));
        assert!(key_tip(Key::Hex(9)).contains("register L"));
    }

    /// Where a key sits on the keypad, as (row, column).
    fn place(key: Key) -> Option<(usize, usize)> {
        KEYPAD.iter().enumerate().find_map(|(r, row)| {
            row.iter()
                .position(|&(_, _, k, _)| k == key)
                .map(|c| (r, c))
        })
    }

    #[test]
    fn tour_groups_are_keypad_blocks() {
        let hex: Vec<Key> = (0..16).map(Key::Hex).collect();
        let groups: [&[Key]; 4] = [&hex, &TOUR_COMMANDS, &TOUR_ENDS, &TOUR_SYSTEM];
        for g in groups {
            // every key is on the keypad, and the group fills a rectangle,
            // so the lit area holds no other keys
            let at: Vec<(usize, usize)> = g
                .iter()
                .map(|&k| place(k).expect("on the keypad"))
                .collect();
            let rows = at.iter().map(|p| p.0);
            let cols = at.iter().map(|p| p.1);
            let h = rows.clone().max().unwrap() - rows.min().unwrap() + 1;
            let w = cols.clone().max().unwrap() - cols.min().unwrap() + 1;
            assert_eq!(h * w, g.len(), "{g:?}");
        }
        // and every key is in one group
        let n: usize = groups.iter().map(|g| g.len()).sum();
        assert_eq!(n, KEYPAD.len() * KEYPAD[0].len());
    }
}
