mod loader;
mod machine;
mod panel;
use retro_common::tour::{Step, Target, Tour};
use retro_common::{debug, terminal, tip};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use machine::{Altair, Panel};
use panel::{Hit, Part};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
use terminal::Screen;

const CPU_HZ: f64 = 2_000_000.0;
const TURBO: f64 = 25.0;

const CSS: &str = r#"
.altair-board { background: #15192a; padding: 14px; }
.altair-panel { border-radius: 6px; border: 3px solid #0b0e18; }
.altair-crt { border-radius: 10px; border: 6px solid #2b2b2b; }
.altair-status { color: #c0c8d8; font-family: monospace; font-size: 12px; }
"#;

struct Config {
    ram_kb: usize,
    run: bool,
    program: Option<String>,
    debug: Option<u16>,
}

struct State {
    m: Altair,
    ram: usize,
    lights: Panel,
    pressed: Option<(usize, bool)>,
    screen: Screen,
    last: Option<Instant>,
    turbo: bool,
    upper: bool,
    note: Option<String>,
}

fn parse_args() -> Result<Config, String> {
    let mut cfg = Config {
        ram_kb: 64,
        run: false,
        program: None,
        debug: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--mem" => {
                let v = args.next().ok_or("--mem needs a value")?;
                cfg.ram_kb = v
                    .trim_end_matches(['K', 'k'])
                    .parse()
                    .ok()
                    .filter(|k| (1..=64).contains(k))
                    .ok_or("--mem takes 1 to 64 (KB)")?;
            }
            "--run" => cfg.run = true,
            "--debug" => cfg.debug = Some(debug::port_arg("--debug", args.next())?),
            "-h" | "--help" => {
                println!(
                    "usage: altair8800 [--mem KB] [--run] [--debug PORT] [PROGRAM[@ADDR]]\n\n\
                     PROGRAM: Intel HEX (.hex) or raw binary (loads at $0000\n\
                     unless @ADDR is given).\n\
                     --mem KB  RAM installed from $0000 (1-64, default 64)\n\
                     --run     start running the program at once\n\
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
            eprintln!("altair8800: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    let app = gtk::Application::builder()
        .application_id("io.github.edipermadi.Altair8800")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| build_ui(app, &cfg));
    app.run_with_args::<&str>(&[])
}

fn load_note(r: Result<loader::Loaded, String>, run: bool) -> String {
    match r {
        Ok(l) if run => format!("Loaded {} bytes at ${:04X}", l.bytes, l.start),
        Ok(l) => format!(
            "Loaded {} bytes at ${:04X} - switch to RUN to start",
            l.bytes, l.start
        ),
        Err(e) => format!("Load failed: {e}"),
    }
}

fn build_ui(app: &gtk::Application, cfg: &Config) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("no display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let ram = cfg.ram_kb * 1024;
    let mut state = State {
        m: Altair::new(ram),
        ram,
        lights: Panel::default(),
        pressed: None,
        screen: Screen::default(),
        last: None,
        turbo: false,
        upper: true,
        note: Some("Toggle in a program, or load one with the open button".into()),
    };
    if let Some(p) = &cfg.program {
        let (path, addr) = loader::split_address(p);
        let r = loader::load_program(&mut state.m, &path, addr);
        if r.is_ok() && cfg.run {
            state.m.start();
        }
        state.note = Some(load_note(r, cfg.run));
    }
    state.lights = state.m.panel();
    let state = Rc::new(RefCell::new(state));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Altair 8800")
        .resizable(false)
        .build();

    // ---- header bar
    let header = gtk::HeaderBar::new();
    let open_btn = gtk::Button::from_icon_name("document-open-symbolic");
    open_btn.set_tooltip_markup(Some(&tip(
        "Load program",
        "Loads an Intel HEX (.hex) or raw binary file into memory and stops the processor at its start. A binary loads at 0000h, or at ADDR if the file is named name@ADDR.bin.",
    )));
    let power_btn = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_btn.set_tooltip_markup(Some(&tip(
        "Power cycle",
        "Switches the computer off and on: memory, protection and the terminal are cleared. The address/data switches stay where they are.",
    )));
    let turbo_btn = gtk::ToggleButton::with_label("Turbo");
    turbo_btn.set_tooltip_markup(Some(&tip(
        "Turbo",
        "Runs the 8080 25 times faster than its real 2 MHz, for long programs.",
    )));
    let upper_btn = gtk::ToggleButton::with_label("ABC");
    upper_btn.set_active(true);
    upper_btn.set_tooltip_markup(Some(&tip(
        "Upper case (caps lock)",
        "When on, letters you type are sent to the computer as capitals, as most software of the time expects.",
    )));
    let term_btn = gtk::ToggleButton::with_label("Terminal");
    term_btn.set_active(true);
    term_btn.set_tooltip_markup(Some(&tip(
        "Terminal",
        "Shows or hides the window with the serial terminal (the screen and keyboard attached to the Altair).",
    )));
    let tour_btn = gtk::Button::with_label("?");
    tour_btn.set_tooltip_markup(Some(&tip(
        "Tour",
        "A short walk through the front panel and the buttons.",
    )));
    for b in [
        open_btn.upcast_ref::<gtk::Widget>(),
        power_btn.upcast_ref(),
        tour_btn.upcast_ref(),
    ] {
        b.set_focusable(false);
        header.pack_start(b);
    }
    for b in [&term_btn, &upper_btn, &turbo_btn] {
        b.set_focusable(false);
        header.pack_end(b);
    }
    window.set_titlebar(Some(&header));

    // ---- front panel
    let panel = gtk::DrawingArea::new();
    panel.set_content_width(panel::WIDTH);
    panel.set_content_height(panel::HEIGHT);
    panel.add_css_class("altair-panel");
    // Each switch and light has its own tooltip, found like a click.
    panel.set_has_tooltip(true);
    panel.connect_query_tooltip(|_, x, y, keyboard, tooltip| {
        let part = (!keyboard)
            .then(|| panel::describe(x as f64, y as f64))
            .flatten();
        tooltip.set_markup(Some(&part.unwrap_or_else(panel::overview)));
        true
    });
    {
        let state = state.clone();
        panel.set_draw_func(move |_, cr, _, _| {
            let st = state.borrow();
            panel::draw(cr, &st.lights, st.m.switches, st.pressed);
        });
    }
    let click = gtk::GestureClick::new();
    {
        let state = state.clone();
        click.connect_pressed(move |g, _, x, y| {
            let mut st = state.borrow_mut();
            match panel::hit(x, y) {
                Some(Hit::Switch(bit)) => {
                    let v = st.m.switches ^ (1 << bit);
                    st.m.set_switches(v);
                }
                Some(Hit::Control(i, up)) => {
                    st.pressed = Some((i, up));
                    control(&mut st, i, up);
                }
                None => return,
            }
            st.lights = st.m.panel();
            g.widget().unwrap().queue_draw();
        });
    }
    {
        let state = state.clone();
        let release = move |w: Option<gtk::Widget>| {
            state.borrow_mut().pressed = None;
            if let Some(w) = w {
                w.queue_draw();
            }
        };
        let r2 = release.clone();
        click.connect_released(move |g, _, _, _| release(g.widget()));
        click.connect_stopped(move |g| r2(g.widget()));
    }
    panel.add_controller(click);
    {
        let motion = gtk::EventControllerMotion::new();
        let panel2 = panel.clone();
        motion.connect_motion(move |_, x, y| {
            panel2.set_cursor_from_name(panel::hit(x, y).map(|_| "pointer"));
        });
        panel.add_controller(motion);
    }

    // ---- terminal
    let crt = gtk::DrawingArea::new();
    let (tw, th) = terminal::size();
    crt.set_content_width(tw);
    crt.set_content_height(th);
    crt.set_halign(gtk::Align::Center);
    crt.add_css_class("altair-crt");
    crt.set_tooltip_markup(Some(&tip(
        "Serial terminal",
        "An 80x24 terminal on the 88-2SIO serial board (ports 10h/11h; the older 88-SIO at 00h/01h works too).\nKeyboard: typing in either window goes to the serial port; Ctrl+letter sends a control code; Ctrl+Shift+V pastes.",
    )));
    {
        let state = state.clone();
        crt.set_draw_func(move |da, cr, _, _| {
            let focused = da
                .root()
                .and_downcast::<gtk::Window>()
                .is_some_and(|w| w.is_active());
            terminal::draw(cr, &state.borrow().screen, focused);
        });
    }
    // The terminal has its own window, like the real one beside the
    // computer: the panel and an 80x24 screen don't fit one laptop screen.
    let term_board = gtk::Box::new(gtk::Orientation::Vertical, 0);
    term_board.add_css_class("altair-board");
    term_board.append(&crt);
    let term_win = gtk::Window::builder()
        .title("Altair 8800 Terminal")
        .resizable(false)
        .hide_on_close(true)
        .child(&term_board)
        .build();
    {
        let term_win = term_win.clone();
        term_btn.connect_toggled(move |b| term_win.set_visible(b.is_active()));
    }
    {
        let term_btn = term_btn.clone();
        term_win.connect_visible_notify(move |w| term_btn.set_active(w.is_visible()));
    }
    {
        let term_win = term_win.clone();
        window.connect_destroy(move |_| term_win.destroy());
    }

    // ---- layout
    // Open the window with the real two-line text: a non-resizable window
    // may not grow later if the label starts empty (one line).
    let status = gtk::Label::new(Some(&status_text(&state.borrow())));
    status.add_css_class("altair-status");
    status.set_xalign(0.0);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_tooltip_markup(Some(&tip(
        "Status",
        "RUN or STOP, the 8080 registers (PC, A, BC, DE, HL, SP), HALT when halted, and the RAM fitted. The second line is the last message.",
    )));

    let board = gtk::Box::new(gtk::Orientation::Vertical, 12);
    board.add_css_class("altair-board");
    board.append(&panel);
    board.append(&status);
    let (tour, tour_layer) = Tour::new(&board);
    window.set_child(Some(&tour_layer));
    {
        let buttons = [
            open_btn.clone().upcast(),
            power_btn.clone().upcast(),
            turbo_btn.clone().upcast(),
            term_btn.clone().upcast(),
        ];
        tour.set_steps(tour_steps(&panel, &status, buttons.map(Target::Header)));
        let t = tour.clone();
        tour_btn.connect_clicked(move |_| t.start());
        tour.take_keys(&window);
    }

    // ---- keyboard goes to the serial port, from either window
    for target in [window.upcast_ref::<gtk::Window>(), &term_win] {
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
            if mods.intersects(M::ALT_MASK | M::SUPER_MASK) {
                return glib::Propagation::Proceed;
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
        target.add_controller(keys);
        let crt = crt.clone();
        target.connect_is_active_notify(move |_| crt.queue_draw());
    }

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
        let state = state.clone();
        power_btn.connect_clicked(move |_| {
            let mut st = state.borrow_mut();
            let switches = st.m.switches;
            st.m = Altair::new(st.ram);
            st.m.set_switches(switches);
            st.screen = Screen::default();
            st.note = Some("Power cycled".into());
        });
    }
    {
        let (state, window) = (state.clone(), window.clone());
        open_btn.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("8080 programs"));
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
                st.m.stop();
                let r = loader::load_program(&mut st.m, &path, None);
                st.note = Some(load_note(r, false));
            });
        });
    }

    // ---- emulation loop, paced by the frame clock
    {
        let state = state.clone();
        let status = status.clone();
        let crt = crt.clone();
        panel.add_tick_callback(move |da, _| {
            let mut st = state.borrow_mut();
            let now = Instant::now();
            let dt = st
                .last
                .map(|t| now.duration_since(t).as_secs_f64())
                .unwrap_or(0.0)
                .min(0.1);
            st.last = Some(now);
            let speed = if st.turbo { TURBO } else { 1.0 };
            st.m.run((dt * CPU_HZ * speed) as u64);
            st.lights = st.m.panel();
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
        let windows = vec![
            ("panel", window.clone().upcast::<gtk::Window>()),
            ("terminal", term_win.clone()),
        ];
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
            eprintln!("altair8800: can't open debug port {port}: {e}");
        }
    }

    window.present();
    if term_btn.is_active() {
        term_win.present();
    }
    // The first time, the tour starts by itself.
    tour.first_run("altair8800");
}

/// The tour's steps. `buttons` points at the header buttons: load,
/// power, turbo and terminal.
fn tour_steps(panel: &gtk::DrawingArea, status: &gtk::Label, buttons: [Target; 4]) -> Vec<Step> {
    let part = |p: Part| Target::Region(panel.clone().upcast(), panel::region(p));
    let [load, power, turbo, terminal] = buttons;
    vec![
        Step::new(
            "Welcome to the Altair 8800",
            "This short tour shows the parts of the emulator. Use Next and Back, \
             or the arrow keys; Esc or \u{d7} closes it. Everything keeps working while \
             you read, so try things as you go.",
            Target::Center,
        ),
        Step::new(
            "Address lights",
            "A15\u{2013}A0 show the address on the bus: while stopped, the address \
             being examined, which is where the program goes on. On the left, WAIT \
             is lit while the processor is stopped; HLDA stays dark.",
            part(Part::AddressLights),
        ),
        Step::new(
            "Status and data lights",
            "On the right, D7\u{2013}D0 show the byte on the data bus: while stopped, \
             the byte at the address shown. On the left, the status lights tell \
             what the 8080 is doing, such as MEMR (reading memory), HLTA (halted) \
             or INTE (interrupts on). Hover over a light to see what it means.",
            part(Part::StatusDataLights),
        ),
        Step::new(
            "Address and data switches",
            "Click a switch to flip it; up is 1. All 16 set an address for EXAMINE, \
             and 7\u{2013}0 set the byte for DEPOSIT. A program can read 15\u{2013}8, \
             the sense switches, with IN 0FFh.",
            part(Part::Switches),
        ),
        Step::new(
            "Stop, run and single step",
            "These switches spring back. Click the top half to push one up, the \
             bottom half to push it down. STOP halts the processor; RUN starts it \
             from the address shown. SINGLE STEP runs one instruction while stopped.",
            part(Part::RunControls),
        ),
        Step::new(
            "Examine and deposit",
            "EXAMINE goes to the address on the switches and shows the byte there; \
             EXAMINE NEXT steps on. DEPOSIT stores switches 7\u{2013}0 at the address \
             shown; DEPOSIT NEXT steps on first. Only while stopped.",
            part(Part::MemoryControls),
        ),
        Step::new(
            "Reset and protect",
            "RESET restarts the processor at 0000h and keeps memory; CLR clears the \
             I/O boards. PROTECT write-protects the 1K block holding the address \
             shown, and UNPROTECT frees it. The AUX switches do nothing here.",
            part(Part::OtherControls),
        ),
        Step::new(
            "Status line",
            "RUN or STOP, the 8080's registers, HALT when halted, and the RAM \
             fitted. The second line is the last message, such as what was loaded.",
            Target::Area(vec![status.clone().upcast()]),
        ),
        Step::new(
            "Load a program",
            "Loads an Intel HEX (.hex) or binary file and stops at its start, so \
             RUN runs it. Try examples/lights.hex.",
            load,
        ),
        Step::new(
            "Power",
            "Switches the computer off and on: memory, protection and the terminal \
             are cleared. The switches stay where they are.",
            power,
        ),
        Step::new(
            "Turbo and caps lock",
            "Turbo runs the 8080 25 times faster than its 2 MHz. ABC, beside it, \
             sends the letters you type as capitals, as most software of the time \
             expects.",
            turbo,
        ),
        Step::new(
            "Terminal",
            "Shows or hides the terminal: its own window, as the real one stood \
             beside the computer. Typing in either window goes to the serial port.",
            terminal,
        ),
        Step::new(
            "Try it",
            "Put all switches down and push EXAMINE: the address lights show 0000. \
             Set 01110110 (76h, HLT) on switches 7\u{2013}0 and push DEPOSIT: the data \
             lights show it. Push RUN, and HLTA lights.\n\
             The ? button runs this tour again.",
            Target::Center,
        ),
    ]
}

/// `tour [start|next|back|close]` on the debug port.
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

/// A control switch pushed up (`up`) or down.
fn control(st: &mut State, i: usize, up: bool) {
    let m = &mut st.m;
    match (i, up) {
        (0, true) => m.stop(),
        (0, false) => m.start(),
        (1, _) => m.single_step(),
        (2, true) => m.examine(),
        (2, false) => m.examine_next(),
        (3, true) => m.deposit(),
        (3, false) => m.deposit_next(),
        (4, true) => m.reset(),
        (4, false) => m.clear(),
        (5, on) => m.protect(on),
        _ => {}
    }
    st.note = match i {
        1..=3 | 5 if m.running => Some("Switch to STOP first".into()),
        3 if m.bus.is_protected(m.cpu.pc) => Some("That memory is protected".into()),
        _ => None,
    };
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
    let run = if m.running { "RUN " } else { "STOP" };
    let halt = if m.cpu.halted { "  HALT" } else { "" };
    let regs = format!(
        "{run}  PC {:04X}  A {:02X}  BC {:04X}  DE {:04X}  HL {:04X}  SP {:04X}{halt}",
        m.cpu.pc,
        m.cpu.a,
        m.cpu.bc(),
        m.cpu.de(),
        m.cpu.hl(),
        m.cpu.sp
    );
    let ram = format!("{}K RAM", st.ram / 1024);
    match &st.note {
        Some(n) => format!("{regs}   |  {ram}\n{n}"),
        None => format!("{regs}   |  {ram}\n "),
    }
}

const DEBUG_HELP: &str = "\
machine commands:
status                   the status line
regs                     CPU registers
peek ADDR [LEN]          dump memory (LEN default 10h; numbers are hex)
poke ADDR BYTE...        store bytes (ignores memory protect)
pc ADDR                  set the program counter
switches [VALUE]         show or set the 16 address/data switches
press NAME               push a control switch: stop run single-step examine examine-next
                         deposit deposit-next reset clr protect unprotect
lights                   the panel lights (1 lit, ~ glowing, 0 dark)
type TEXT                send TEXT to the serial port (\\r \\n \\e \\xHH)
screen                   the terminal's text
load PATH[@ADDR]         load a program
turbo on|off             run 25x faster
tour [start|next|back|close]  run the UI tour, or say which step is shown";

/// A control switch by the name on either side of it ("exam next",
/// "examine-next" and "EXAMINE_NEXT" all work).
fn control_by_name(name: &str) -> Result<(usize, bool), String> {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    };
    let want = norm(name);
    if want == "singlestep" || want == "step" {
        return Ok((1, true));
    }
    for (i, (up, down)) in panel::CONTROLS.iter().enumerate() {
        if norm(up) == want {
            return Ok((i, true));
        }
        if !down.is_empty() && norm(down) == want {
            return Ok((i, false));
        }
    }
    Err(format!("no control switch named {name}"))
}

fn debug_command(st: &mut State, c: &debug::Command) -> debug::Reply {
    match c.name.as_str() {
        "status" => Ok(status_text(st)),
        "regs" => {
            let p = &st.m.cpu;
            Ok(format!(
                "PC={:04X} SP={:04X} A={:02X} F={:02X} BC={:04X} DE={:04X} HL={:04X} INTE={} HALT={} RUN={}",
                p.pc,
                p.sp,
                p.a,
                p.psw(),
                p.bc(),
                p.de(),
                p.hl(),
                p.inte as u8,
                p.halted as u8,
                st.m.running as u8
            ))
        }
        "peek" => {
            let a = c.num(0)?;
            let n = match c.args.get(1) {
                Some(v) => debug::parse_num(v)?.min(0x1000),
                None => 16,
            };
            let bytes: Vec<u8> = (0..n)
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
                st.m.bus.load(a.wrapping_add(i as u32) as u16, v as u8);
            }
            Ok(String::new())
        }
        "pc" => {
            st.m.set_pc(c.num(0)? as u16);
            Ok(String::new())
        }
        "switches" => {
            if let Some(v) = c.args.first() {
                st.m.set_switches(debug::parse_num(v)? as u16);
            }
            Ok(format!("{:04X}", st.m.switches))
        }
        "press" => {
            let (i, up) = control_by_name(c.rest.trim())?;
            control(st, i, up);
            if !st.m.running {
                st.lights = st.m.panel();
            }
            Ok(st.note.clone().unwrap_or_default())
        }
        "lights" => {
            if !st.m.running {
                st.lights = st.m.panel();
            }
            let l = &st.lights;
            let bits = |v: &[f32]| -> String {
                v.iter()
                    .rev()
                    .map(|&x| match x {
                        x if x >= 0.5 => '1',
                        x if x > 0.0 => '~',
                        _ => '0',
                    })
                    .collect()
            };
            let on = |b: bool| b as u8;
            const NAMES: [&str; 8] = ["INTA", "WO", "STACK", "HLTA", "OUT", "M1", "INP", "MEMR"];
            let lit: Vec<&str> = (0..8)
                .filter(|&b| l.status[b] >= 0.5)
                .map(|b| NAMES[b])
                .collect();
            let mut out = format!("address {}\n", bits(&l.addr));
            out += &format!("data    {}\n", bits(&l.data));
            out += &format!("status  {}  ({})\n", bits(&l.status), lit.join(" "));
            out += &format!(
                "INTE {} PROT {} WAIT {}",
                on(l.inte),
                on(l.prot),
                on(l.wait)
            );
            Ok(out)
        }
        "type" => {
            let bytes = debug::unescape(c.rest)?;
            let n = bytes.len();
            st.m.bus.rx.extend(bytes);
            Ok(format!("{n} bytes queued"))
        }
        "screen" => Ok(st.screen.text()),
        "load" => {
            let (path, addr) = loader::split_address(c.rest.trim());
            let r = loader::load_program(&mut st.m, &path, addr);
            let ok = r.is_ok();
            let note = load_note(r, false);
            st.note = Some(note.clone());
            if ok { Ok(note) } else { Err(note) }
        }
        _ => Err(format!("unknown command {} (try help)", c.name)),
    }
}
