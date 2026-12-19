mod cpu;
mod loader;
mod machine;
mod monitor;
use retro_common::tour::{Step, Target, Tour};
use retro_common::{debug, terminal, tip};

use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use machine::{CPU_HZ, Key, Sdk86};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;
use terminal::Screen;

const TURBO: f64 = 20.0;

const CSS: &str = r#"
.sdk-board { background: #1d4a38; padding: 18px; }
.sdk-display { background: #160707; border-radius: 6px; border: 3px solid #060202; }
.sdk-key {
    background: #e9e6dc; color: #1a1a1a; border-radius: 5px;
    font-family: sans-serif;
    box-shadow: 0 3px 0 #8c897f, 0 4px 4px rgba(0,0,0,0.45);
}
.sdk-key.fn { background: #3a3a3a; color: #f0f0f0; box-shadow: 0 3px 0 #161616, 0 4px 4px rgba(0,0,0,0.45); }
.sdk-key.sys { background: #b53a2c; color: #fff; box-shadow: 0 3px 0 #6a1e16, 0 4px 4px rgba(0,0,0,0.45); }
.sdk-key.down { box-shadow: 0 1px 0 #555; margin-top: 2px; }
.sdk-field { color: #d8e8dc; font-weight: 700; font-size: 11px; font-family: sans-serif; }
.sdk-status { color: #c8dccf; font-family: monospace; font-size: 12px; }
.sdk-crt { border-radius: 8px; border: 5px solid #2b2b2b; }
"#;

struct Config {
    expand: bool,
    program: Option<String>,
    debug: Option<u16>,
}

struct State {
    m: Sdk86,
    ram: usize,
    last: Option<Instant>,
    turbo: bool,
    upper: bool,
    screen: Screen,
    note: Option<String>,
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
                    "usage: sdk86 [--expand] [--debug PORT] [PROGRAM[@[SEG:]OFF]]\n\n\
                     PROGRAM: Intel HEX (.hex) or raw binary (loads at 0000:0100\n\
                     unless an address is given).\n\
                     --expand  4K of RAM instead of 2K\n\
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
            eprintln!("sdk86: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    let app = gtk::Application::builder()
        .application_id("io.github.edipermadi.Sdk86")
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
        K::plus | K::equal | K::KP_Add => Key::Plus,
        K::minus | K::KP_Subtract => Key::Minus,
        K::colon | K::semicolon => Key::Colon,
        K::r | K::R => Key::Reg,
        K::F12 => Key::Reset,
        K::Escape => Key::Intr,
        _ => Key::Hex(keyval.to_unicode()?.to_digit(16)? as u8),
    };
    Some(k)
}

/// What a keypad key does in the monitor, and the PC keys that press it
/// (as in [`map_key`]).
fn key_tip(key: Key) -> String {
    let (name, what, keys) = match key {
        Key::Reset => (
            "RESET: system reset",
            "Resets the 8086 into the monitor. Memory is kept.",
            "F12",
        ),
        Key::Intr => (
            "INTR: interrupt",
            "Interrupts the running program (NMI) and returns to the monitor, showing where it stopped.",
            "Esc",
        ),
        Key::Plus => (
            "+: add",
            "Adds the next value you type to the one before, e.g. 100+20 gives 120.",
            "+ or =",
        ),
        Key::Minus => (
            "−: subtract",
            "Subtracts the next value you type from the one before. While examining memory, steps back to the previous location.",
            "-",
        ),
        Key::Colon => (
            ": segment",
            "Separates segment from offset: the value typed so far becomes the segment (otherwise CS is used).",
            ": or ;",
        ),
        Key::Reg => (
            "REG: register value",
            "Then press a register key (AX-FL) to type that register's value into the field.",
            "R",
        ),
        Key::Next => (
            ", NEXT",
            "Ends a field and moves on to the next field, memory location or register. In ST, runs one instruction.",
            "Comma or Space",
        ),
        Key::Exec => (
            ". EXEC",
            "Finishes the command and returns to the prompt. After GO, runs the program.",
            "Period or Enter",
        ),
        Key::Hex(d) => {
            let c = format!("{d:X}");
            let cmd = match d {
                0 => "EB: examine and change bytes of memory",
                1 => "ER: examine and change registers",
                2 => "GO: run a program, with an optional breakpoint after NEXT",
                3 => "ST: single step",
                4 => "IB: input a byte from a port",
                5 => "OB: output a byte to a port",
                6 => "MV: move a block of memory",
                7 => "EW: examine and change words of memory",
                8 => "IW: input a word from a port",
                9 => "OW: output a word to a port",
                _ => "",
            };
            let reg = match d {
                0 => "AX",
                1 => "BX",
                2 => "CX",
                3 => "DX",
                4 => "SP",
                5 => "BP",
                6 => "SI",
                7 => "DI",
                8 => "CS",
                9 => "DS",
                0xA => "SS",
                0xB => "ES",
                0xC => "IP",
                0xD => "FL (the flags)",
                _ => "",
            };
            let mut what = format!("Types the digit {c}.");
            if !cmd.is_empty() {
                what += &format!(" At the - prompt, starts {cmd}.");
            }
            if !reg.is_empty() {
                what += &format!(" After ER or REG, picks register {reg}.");
            }
            return tip(&format!("Hex key {c}"), &format!("{what}\nKeyboard: {c}"));
        }
    };
    tip(name, &format!("{what}\nKeyboard: {keys}"))
}

fn load_note(r: Result<loader::Loaded, String>) -> String {
    match r {
        Ok(l) => format!(
            "Loaded {} bytes at {:04X}:{:04X} - press GO (2) then EXEC (.)",
            l.bytes, l.start.0, l.start.1
        ),
        Err(e) => format!("Load failed: {e}"),
    }
}

/// (label, command, register, key, style)
type KeyDef = (&'static str, &'static str, &'static str, Key, &'static str);

/// The keypad keys the tour lights together, besides the hex keys.
const TOUR_FIELD: [Key; 6] = [
    Key::Plus,
    Key::Minus,
    Key::Colon,
    Key::Reg,
    Key::Next,
    Key::Exec,
];
const TOUR_SYSTEM: [Key; 2] = [Key::Reset, Key::Intr];

const KEYPAD: [[KeyDef; 6]; 4] = [
    [
        ("RESET", "", "", Key::Reset, "sys"),
        ("INTR", "", "", Key::Intr, "sys"),
        ("C", "", "IP", Key::Hex(0xC), ""),
        ("D", "", "FL", Key::Hex(0xD), ""),
        ("E", "", "", Key::Hex(0xE), ""),
        ("F", "", "", Key::Hex(0xF), ""),
    ],
    [
        ("+", "", "", Key::Plus, "fn"),
        ("−", "", "", Key::Minus, "fn"),
        ("8", "IW", "CS", Key::Hex(8), ""),
        ("9", "OW", "DS", Key::Hex(9), ""),
        ("A", "", "SS", Key::Hex(0xA), ""),
        ("B", "", "ES", Key::Hex(0xB), ""),
    ],
    [
        (":", "", "", Key::Colon, "fn"),
        ("REG", "", "", Key::Reg, "fn"),
        ("4", "IB", "SP", Key::Hex(4), ""),
        ("5", "OB", "BP", Key::Hex(5), ""),
        ("6", "MV", "SI", Key::Hex(6), ""),
        ("7", "EW", "DI", Key::Hex(7), ""),
    ],
    [
        (",", "NEXT", "", Key::Next, "fn"),
        (".", "EXEC", "", Key::Exec, "fn"),
        ("0", "EB", "AX", Key::Hex(0), ""),
        ("1", "ER", "BX", Key::Hex(1), ""),
        ("2", "GO", "CX", Key::Hex(2), ""),
        ("3", "ST", "DX", Key::Hex(3), ""),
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

    let ram = if cfg.expand { 0x1000 } else { 0x800 };
    let mut state = State {
        m: Sdk86::new(ram),
        ram,
        last: None,
        turbo: false,
        upper: true,
        screen: Screen::default(),
        note: None,
    };
    if let Some(p) = &cfg.program {
        let (path, at) = loader::split_address(p);
        state.note = Some(load_note(loader::load_program(&mut state.m, &path, at)));
    }
    let state = Rc::new(RefCell::new(state));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("SDK-86")
        .resizable(false)
        .build();

    // ---- header bar
    let header = gtk::HeaderBar::new();
    let open_btn = gtk::Button::from_icon_name("document-open-symbolic");
    open_btn.set_tooltip_markup(Some(&tip(
        "Load a program",
        "Intel HEX, or a raw binary loaded at 0000:0100. Then press GO (2) and EXEC.",
    )));
    let power_btn = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_btn.set_tooltip_markup(Some(&tip(
        "Power",
        "Switches the SDK-86 off and on again, which clears memory and the terminal.",
    )));
    let turbo_btn = gtk::ToggleButton::with_label("Turbo");
    turbo_btn.set_tooltip_markup(Some(&tip(
        "Turbo",
        "Runs the 8086 20 times faster than its 2.46 MHz.",
    )));
    let tty_btn = gtk::ToggleButton::with_label("TTY");
    tty_btn.set_tooltip_markup(Some(&tip(
        "Teletype",
        "Shows the serial terminal, wired to the 8251A serial port.",
    )));
    let upper_btn = gtk::ToggleButton::with_label("ABC");
    upper_btn.set_active(true);
    upper_btn.set_visible(false);
    upper_btn.set_tooltip_markup(Some(&tip(
        "Upper case",
        "When on, letters typed or pasted into the terminal are sent as capitals.",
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
    for b in [&tty_btn, &upper_btn, &turbo_btn] {
        b.set_focusable(false);
        header.pack_end(b);
    }
    window.set_titlebar(Some(&header));

    // ---- display
    let display = gtk::DrawingArea::new();
    display.set_content_width(8 * 52 + 40 + 60);
    display.set_content_height(110);
    display.add_css_class("sdk-display");
    display.set_tooltip_markup(Some(&tip(
        "LED display",
        "The left four digits show an address, the right four the data there. \
         A running program can light the digits itself through the 8279.",
    )));
    {
        let state = state.clone();
        display.set_draw_func(move |_, cr, w, h| {
            draw_display(cr, w as f64, h as f64, &state.borrow().m.digits());
        });
    }
    let fields = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    for (text, align) in [("ADDRESS FIELD", 0.3), ("DATA FIELD", 0.7)] {
        let l = gtk::Label::new(Some(text));
        l.add_css_class("sdk-field");
        l.set_hexpand(true);
        l.set_xalign(align);
        let (name, what) = if text.starts_with("DATA") {
            (
                "Data field",
                "The four digits above: a byte or word of memory, a register's value or a port's data.",
            )
        } else {
            (
                "Address field",
                "The four digits above: an address offset, a port, or a register's name.",
            )
        };
        l.set_tooltip_markup(Some(&tip(name, what)));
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
        for (c, &(text, cmd, reg, key, style)) in row.iter().enumerate() {
            let label = gtk::Label::new(None);
            let small = |s: &str| {
                format!(
                    "<span size='7pt' weight='bold'>{}</span>",
                    if s.is_empty() { " " } else { s }
                )
            };
            let big = if text.len() > 2 {
                format!("<span size='9pt' weight='bold'>{text}</span>")
            } else {
                format!("<span size='15pt' weight='bold'>{text}</span>")
            };
            label.set_markup(&format!("{}\n{big}\n{}", small(cmd), small(reg)));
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
                let (state, label, window) = (state.clone(), label.clone(), window.clone());
                gesture.connect_pressed(move |_, _, _, _| {
                    label.add_css_class("down");
                    gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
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

    // ---- teletype
    let crt = gtk::DrawingArea::new();
    let (tw, th) = terminal::size();
    crt.set_content_width(tw);
    crt.set_content_height(th);
    crt.set_focusable(true);
    crt.set_valign(gtk::Align::Start);
    crt.add_css_class("sdk-crt");
    crt.set_tooltip_markup(Some(&tip(
        "Serial terminal",
        "A terminal on the 8251A serial port (FFF0H/FFF2H). Click it to type to the program; Ctrl+Shift+V pastes. Click the board to use the keypad again.",
    )));
    crt.set_visible(false);
    {
        let state = state.clone();
        crt.set_draw_func(move |da, cr, _, _| {
            terminal::draw(cr, &state.borrow().screen, da.has_focus());
        });
    }
    {
        let click = gtk::GestureClick::new();
        let crt2 = crt.clone();
        click.connect_pressed(move |_, _, _, _| {
            crt2.grab_focus();
        });
        crt.add_controller(click);
        let focus = gtk::EventControllerFocus::new();
        let crt2 = crt.clone();
        focus.connect_enter(move |_| crt2.queue_draw());
        let crt2 = crt.clone();
        focus.connect_leave(move |_| crt2.queue_draw());
        crt.add_controller(focus);
        let keys = gtk::EventControllerKey::new();
        let (state, window) = (state.clone(), window.clone());
        keys.connect_key_pressed(move |_, keyval, _, mods| {
            use gdk::ModifierType as M;
            if mods.contains(M::CONTROL_MASK | M::SHIFT_MASK)
                && matches!(keyval, gdk::Key::V | gdk::Key::v)
            {
                paste(&window, &state);
                return glib::Propagation::Stop;
            }
            let mut st = state.borrow_mut();
            match terminal::key_byte(keyval, mods, st.upper) {
                Some(b) => {
                    st.m.bus.rx.push_back(b);
                    glib::Propagation::Stop
                }
                None => glib::Propagation::Proceed,
            }
        });
        crt.add_controller(keys);
    }
    {
        let (crt, upper_btn) = (crt.clone(), upper_btn.clone());
        tty_btn.connect_toggled(move |b| {
            crt.set_visible(b.is_active());
            upper_btn.set_visible(b.is_active());
            if b.is_active() {
                crt.grab_focus();
            }
        });
    }

    // ---- layout
    // Open the window with the real two-line text: a non-resizable window
    // may not grow later if the label starts empty (one line).
    let status = gtk::Label::new(Some(&status_text(&state.borrow())));
    status.add_css_class("sdk-status");
    status.set_xalign(0.0);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_max_width_chars(60);
    status.set_tooltip_markup(Some(&tip(
        "Status",
        "The RAM fitted and what the 8086 is doing: in the monitor (and which command), running or halted, at CS:IP. \
         Below, the last message.",
    )));

    let left = gtk::Box::new(gtk::Orientation::Vertical, 8);
    left.append(&display);
    left.append(&fields);
    grid.set_margin_top(10);
    left.append(&grid);
    left.append(&status);
    let board = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    board.add_css_class("sdk-board");
    board.append(&left);
    board.append(&crt);
    {
        // Clicking the board takes the keyboard back from the terminal.
        let click = gtk::GestureClick::new();
        let window = window.clone();
        click.connect_pressed(move |_, _, _, _| {
            gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        });
        left.add_controller(click);
    }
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
        let show = |on: bool| {
            let b = tty_btn.clone();
            move || b.set_active(on)
        };
        let (tty_open, tty_shut) = (show(true), show(false));
        tour.set_steps(vec![
            Step::new(
                "Welcome to the SDK-86",
                "This short tour shows the parts of the emulator. Use Next and Back, \
                 or the arrow keys; Esc or \u{d7} closes it. Everything keeps working while \
                 you read, so try things as you go.",
                Target::Center,
            ),
            Step::new(
                "The display",
                "Eight LED digits: the address field on the left and the data field on \
                 the right. After a reset the monitor shows a - prompt, waiting for a \
                 command. A running program can light the digits itself through the 8279.",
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
                "At the - prompt, keys 0\u{2013}9 start the command above them: EB and EW \
                 change memory, ER the registers, GO runs a program, ST single steps, \
                 IB, IW, OB and OW use ports, MV moves a block. ER and REG pick a \
                 register by the name under its key.",
                keys(&|k| matches!(k, Key::Hex(0..=9))),
            ),
            Step::new(
                "Field keys",
                "NEXT (,) ends a field and moves on; EXEC (.) finishes the command, and \
                 after GO runs the program. : separates segment from offset, + and \u{2212} \
                 add and subtract, and REG types a register's value.\n\
                 Keyboard: comma or Space, period or Enter, :, +, - and R.",
                keys(&|k| TOUR_FIELD.contains(&k)),
            ),
            Step::new(
                "RESET and INTR",
                "RESET restarts the 8086 in the monitor and keeps memory. INTR stops a \
                 running program and shows where it stopped.\n\
                 Keyboard: F12 and Esc (Esc closes this tour first).",
                keys(&|k| TOUR_SYSTEM.contains(&k)),
            ),
            Step::new(
                "Status line",
                "How much RAM is fitted and what the 8086 is doing: in the monitor (and \
                 which command), running or halted, at CS:IP. Below it, the last \
                 message, such as what was just loaded.",
                area(&[status.upcast_ref()]),
            ),
            Step::new(
                "Load a program",
                "Opens Intel HEX files, or raw binaries loaded at 0000:0100. Then press \
                 GO (2) and EXEC (.) to run it.",
                Target::Header(open_btn.clone().upcast()),
            ),
            Step::new(
                "Power",
                "Switches the SDK-86 off and on again, which clears memory and the terminal.",
                Target::Header(power_btn.clone().upcast()),
            ),
            Step::new(
                "Turbo",
                "Runs the 8086 20 times faster than its 2.46 MHz.",
                Target::Header(turbo_btn.clone().upcast()),
            ),
            Step::new(
                "Serial terminal",
                "The TTY button opens this terminal on the 8251A serial port. Click it to \
                 type to the program; Ctrl+Shift+V pastes. Click the board to use the \
                 keypad again.",
                area(&[crt.upcast_ref()]),
            )
            .on_enter(tty_open.clone()),
            Step::new(
                "Upper case",
                "Shown with the terminal. When ABC is on, letters typed or pasted into \
                 the terminal are sent as capitals.",
                Target::Header(upper_btn.clone().upcast()),
            )
            .on_enter(tty_open),
            Step::new(
                "Try it",
                "At the - prompt press 0 (EB), type 200 and press NEXT (,): the display \
                 shows the byte at 0000:0200. Type 12 and press NEXT to store it and go \
                 on to 0201; EXEC (.) ends.\n\
                 The ? button runs this tour again.",
                Target::Center,
            )
            .on_enter(tty_shut),
        ]);
        // Put the terminal back as it was.
        let before = Rc::new(Cell::new(false));
        {
            let (before, tty_btn) = (before.clone(), tty_btn.clone());
            tour.connect_start(move || before.set(tty_btn.is_active()));
        }
        {
            let tty_btn = tty_btn.clone();
            tour.connect_finish(move || tty_btn.set_active(before.get()));
        }
        let t = tour.clone();
        tour_btn.connect_clicked(move |_| t.start());
        tour.take_keys(&window);
    }

    // ---- physical keyboard drives the keypad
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
        let state = state.clone();
        upper_btn.connect_toggled(move |b| state.borrow_mut().upper = b.is_active());
    }
    {
        let (state, crt) = (state.clone(), crt.clone());
        power_btn.connect_clicked(move |_| {
            let mut st = state.borrow_mut();
            st.m = Sdk86::new(st.ram);
            st.screen = Screen::default();
            st.note = Some("Power cycled".into());
            crt.queue_draw();
        });
    }
    {
        let (state, window) = (state.clone(), window.clone());
        open_btn.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("8086 programs"));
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
        let crt = crt.clone();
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
            let was_running = !st.m.in_monitor();
            st.m.run((dt * CPU_HZ * speed) as u64);
            if was_running && st.m.in_monitor() {
                st.note = None;
            }
            if !st.m.bus.tx.is_empty() {
                let out = std::mem::take(&mut st.m.bus.tx);
                for b in out {
                    st.screen.put(b);
                }
                if std::mem::take(&mut st.screen.bell)
                    && let Some(d) = gdk::Display::default()
                {
                    d.beep();
                }
                crt.queue_draw();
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
        let tour = tour.clone();
        let windows = vec![("main", window.clone().upcast::<gtk::Window>())];
        let r = debug::serve(port, windows, DEBUG_HELP, move |c| {
            if c.name == "turbo" {
                // through the button, which updates the state itself
                turbo_btn.set_active(c.on_off(0)?);
                return Ok(String::new());
            }
            if c.name == "tour" {
                return tour_command(&tour, c);
            }
            debug_command(&mut state.borrow_mut(), c)
        });
        if let Err(e) = r {
            eprintln!("sdk86: can't open debug port {port}: {e}");
        }
    }

    window.present();
    // The first time, the tour starts by itself.
    tour.first_run("sdk86");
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

fn paste(window: &gtk::ApplicationWindow, state: &Rc<RefCell<State>>) {
    let clipboard = window.clipboard();
    let state = state.clone();
    glib::spawn_future_local(async move {
        if let Ok(Some(text)) = clipboard.read_text_future().await {
            let mut st = state.borrow_mut();
            let upper = st.upper;
            for c in text.chars().filter(char::is_ascii) {
                let b = match c {
                    '\n' => b'\r',
                    '\r' => continue,
                    c if upper => c.to_ascii_uppercase() as u8,
                    c => c as u8,
                };
                st.m.bus.rx.push_back(b);
            }
        }
    });
}

fn status_text(st: &State) -> String {
    let m = &st.m;
    let run = if m.in_monitor() {
        format!("monitor: {}", m.monitor_status())
    } else if m.cpu.halted {
        format!("halted at {:04X}:{:04X}", m.cpu.sregs[cpu::CS], m.cpu.ip)
    } else {
        format!("running  {:04X}:{:04X}", m.cpu.sregs[cpu::CS], m.cpu.ip)
    };
    let msg = m.message.as_ref().or(st.note.as_ref());
    format!(
        "{}K RAM | {run}\n{}",
        st.ram / 1024,
        msg.map(String::as_str).unwrap_or(" ")
    )
}

/// Draw eight seven-segment LEDs: the address field and the data field.
fn draw_display(cr: &cairo::Context, w: f64, h: f64, digits: &[u8; 8]) {
    cr.set_source_rgb(0.08, 0.025, 0.025);
    cr.paint().ok();

    let dh = h * 0.6;
    let dw = dh * 0.52;
    let pad = 22.0;
    let pitch = dw + pad;
    let group_gap = 40.0;
    let total = 8.0 * pitch - pad + group_gap;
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
peek ADDR [LEN]          dump memory; ADDR is physical or SEG:OFF (hex)
poke ADDR BYTE...        store bytes
key NAME...              press keys: 0-F exec(.) next(,) + - : reg reset intr
display                  what the LEDs show, then each digit's segments
type TEXT                send TEXT to the serial port (\\r \\n \\e \\xHH)
screen                   the terminal's text
load PATH[@[SEG:]OFF]    load a program
turbo on|off             run faster
tour [start|next|back|close]  run the UI tour, or say which step is shown";

fn key_by_name(name: &str) -> Option<Key> {
    Some(match name.to_ascii_lowercase().as_str() {
        "exec" | "." => Key::Exec,
        "next" | "," => Key::Next,
        "+" | "plus" => Key::Plus,
        "-" | "minus" => Key::Minus,
        ":" | "colon" => Key::Colon,
        "reg" => Key::Reg,
        "reset" => Key::Reset,
        "intr" => Key::Intr,
        n if n.len() == 1 => Key::Hex(u8::from_str_radix(n, 16).ok()?),
        _ => return None,
    })
}

/// A physical address, or SEG:OFF.
fn address(s: &str) -> Result<u32, String> {
    match s.split_once(':') {
        Some((seg, off)) => Ok(cpu::phys(
            debug::parse_num(seg)? as u16,
            debug::parse_num(off)? as u16,
        )),
        None => Ok(debug::parse_num(s)? & 0xF_FFFF),
    }
}

fn debug_command(st: &mut State, c: &debug::Command) -> debug::Reply {
    use cpu::{AX, BP, BX, CS, CX, DI, DS, DX, ES, SI, SP, SS};
    match c.name.as_str() {
        "status" => Ok(status_text(st)),
        "regs" => {
            let p = &st.m.cpu;
            let (r, sr) = (&p.regs, &p.sregs);
            Ok(format!(
                "AX={:04X} BX={:04X} CX={:04X} DX={:04X} SP={:04X} BP={:04X} SI={:04X} DI={:04X}\n\
                 CS={:04X} DS={:04X} SS={:04X} ES={:04X} IP={:04X} FLAGS={:04X} HALT={}",
                r[AX],
                r[BX],
                r[CX],
                r[DX],
                r[SP],
                r[BP],
                r[SI],
                r[DI],
                sr[CS],
                sr[DS],
                sr[SS],
                sr[ES],
                p.ip,
                p.flags,
                p.halted as u8
            ))
        }
        "peek" => {
            let a = address(c.arg(0)?)?;
            let bytes: Vec<u8> = (0..peek_len(c)?)
                .map(|i| st.m.bus.peek((a + i) & 0xF_FFFF))
                .collect();
            Ok(debug::hex_dump(a, &bytes))
        }
        "poke" => {
            let a = address(c.arg(0)?)?;
            if c.args.len() < 2 {
                return Err("poke ADDR BYTE...".into());
            }
            for (i, v) in c.args[1..].iter().enumerate() {
                let v = debug::parse_num(v)?;
                st.m.bus.poke((a + i as u32) & 0xF_FFFF, v as u8);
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
        "type" => {
            let bytes = debug::unescape(c.rest)?;
            let n = bytes.len();
            st.m.bus.rx.extend(bytes);
            Ok(format!("{n} bytes queued"))
        }
        "screen" => Ok(st.screen.text()),
        "load" => {
            let (path, at) = loader::split_address(c.rest.trim());
            let r = loader::load_program(&mut st.m, &path, at);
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
            "+" => gdk::Key::plus,
            "=" => gdk::Key::equal,
            "-" => gdk::Key::minus,
            ":" => gdk::Key::colon,
            ";" => gdk::Key::semicolon,
            n if n.len() == 1 => gdk::Key::from_name(n.to_lowercase()).expect(n),
            n => gdk::Key::from_name(n).expect(n),
        }
    }

    #[test]
    fn every_key_has_a_tooltip() {
        for (r, row) in KEYPAD.iter().enumerate() {
            for (c, &(text, cmd, reg, k, _)) in row.iter().enumerate() {
                let t = key_tip(k);
                let (_, plain, _) = gtk::pango::parse_markup(&t, '\0').expect(&t);
                assert!(plain.contains("\nKeyboard: "), "{plain}");
                // every shortcut named really presses this key
                let shortcut = plain.rsplit("Keyboard: ").next().unwrap();
                for name in shortcut.split(" or ").flat_map(|s| s.split(", ")) {
                    assert_eq!(map_key(named_key(name)), Some(k), "{r},{c}: {plain}");
                }
                // the command and register printed on the key are explained
                for word in [cmd, reg] {
                    assert!(plain.contains(word), "{text}: {plain}");
                }
            }
        }
        assert!(key_tip(Key::Hex(0xB)).starts_with("<b>Hex key B</b>"));
        assert!(key_tip(Key::Hex(2)).contains("GO: run"));
    }

    /// Where a key sits on the keypad, as (row, column).
    fn place(key: Key) -> Option<(usize, usize)> {
        KEYPAD.iter().enumerate().find_map(|(r, row)| {
            row.iter()
                .position(|&(_, _, _, k, _)| k == key)
                .map(|c| (r, c))
        })
    }

    #[test]
    fn tour_groups_are_keypad_blocks() {
        let hex: Vec<Key> = (0..16).map(Key::Hex).collect();
        let groups: [&[Key]; 3] = [&hex, &TOUR_FIELD, &TOUR_SYSTEM];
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
        // the command keys, 0-9, all have a command printed on them
        for d in 0..10 {
            let (r, c) = place(Key::Hex(d)).unwrap();
            assert!(!KEYPAD[r][c].1.is_empty(), "{d}");
        }
    }
}
