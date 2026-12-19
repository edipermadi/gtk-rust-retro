mod loader;
mod machine;
mod monitor;
mod screen;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use machine::{Apple1, CPU_HZ};
use retro_common::tour::{Step, Target, Tour};
use retro_common::{debug, tip};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

const TURBO: f64 = 25.0;

const CSS: &str = r#"
.a1-board { background: #2a2622; padding: 16px; }
.a1-crt { border-radius: 14px; border: 8px solid #141312; }
.a1-status { color: #d8d0c0; font-family: monospace; font-size: 12px; }
"#;

struct Config {
    ram_kb: u32,
    rom: Option<PathBuf>,
    basic: Option<PathBuf>,
    program: Option<String>,
    debug: Option<u16>,
}

struct State {
    m: Apple1,
    cfg_rom: Option<[u8; 256]>,
    ram_kb: u32,
    last: Option<Instant>,
    turbo: bool,
    note: Option<String>,
}

fn parse_args() -> Result<Config, String> {
    let mut cfg = Config {
        ram_kb: 4,
        rom: None,
        basic: None,
        program: None,
        debug: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--ram" => {
                let v = args.next().ok_or("--ram needs a value")?;
                cfg.ram_kb = v
                    .trim_end_matches(['K', 'k'])
                    .parse()
                    .ok()
                    .filter(|k| (4..=48).contains(k))
                    .ok_or("--ram takes 4 to 48 (KB)")?;
            }
            "--rom" => cfg.rom = Some(args.next().ok_or("--rom needs a file")?.into()),
            "--basic" => cfg.basic = Some(args.next().ok_or("--basic needs a file")?.into()),
            "--debug" => cfg.debug = Some(debug::port_arg("--debug", args.next())?),
            "-h" | "--help" => {
                println!(
                    "usage: apple1 [--ram KB] [--rom FILE] [--basic FILE] [--debug PORT] [PROGRAM[@ADDR]]\n\n\
                     PROGRAM: Woz Monitor hex text (.txt), Intel HEX (.hex) or raw binary\n\
                     (raw binaries load at $0280 unless @ADDR is given).\n\
                     --ram KB      RAM from $0000 (4-48, default 4), plus 4K at $E000\n\
                     --rom FILE    a 256-byte monitor PROM image instead of the built-in monitor\n\
                     --basic FILE  a 4K image to load at $E000 (start it with E000R)\n\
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
            eprintln!("apple1: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    let app = gtk::Application::builder()
        .application_id("io.github.edipermadi.Apple1")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| build_ui(app, &cfg));
    app.run_with_args::<&str>(&[])
}

fn load_note(r: Result<loader::Loaded, String>) -> String {
    match r {
        Ok(l) => format!(
            "Loaded {} bytes at {:04X} - type {:X}R (or just R) and Return",
            l.bytes, l.start, l.start
        ),
        Err(e) => format!("Load failed: {e}"),
    }
}

/// The ASCII code a key sends, as on the Apple-1 keyboard (upper case).
fn key_code(keyval: gdk::Key, mods: gdk::ModifierType) -> Option<u8> {
    use gdk::Key as K;
    let c = match keyval {
        K::Return | K::KP_Enter => 0x0D,
        K::BackSpace => b'_', // the monitor's rub-out
        K::Escape => 0x1B,
        _ => {
            let c = keyval.to_unicode()?;
            if !c.is_ascii() {
                return None;
            }
            let c = c.to_ascii_uppercase() as u8;
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                if !c.is_ascii_alphabetic() {
                    return None;
                }
                c & 0x1F
            } else {
                c
            }
        }
    };
    Some(c)
}

fn build_ui(app: &gtk::Application, cfg: &Config) {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("no display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let mut notes = Vec::new();
    let rom = match &cfg.rom {
        Some(p) => match loader::read_rom(p) {
            Ok(r) => Some(r),
            Err(e) => {
                notes.push(format!("ROM not used: {e}"));
                None
            }
        },
        None => None,
    };
    let mut state = State {
        m: Apple1::new(cfg.ram_kb, rom),
        cfg_rom: rom,
        ram_kb: cfg.ram_kb,
        last: None,
        turbo: false,
        note: None,
    };
    if let Some(p) = &cfg.basic {
        notes.push(match loader::load_program(&mut state.m, p, Some(0xE000)) {
            Ok(_) => "BASIC loaded at E000 - type E000R".to_string(),
            Err(e) => format!("BASIC not loaded: {e}"),
        });
    }
    if let Some(p) = &cfg.program {
        let (path, addr) = loader::split_address(p);
        notes.push(load_note(loader::load_program(&mut state.m, &path, addr)));
    }
    state.note = (!notes.is_empty()).then(|| notes.join("; "));
    let state = Rc::new(RefCell::new(state));

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("Apple-1")
        .resizable(false)
        .build();

    // ---- header bar
    let header = gtk::HeaderBar::new();
    let open_btn = gtk::Button::from_icon_name("document-open-symbolic");
    open_btn.set_tooltip_markup(Some(&tip(
        "Load a program",
        "Monitor hex text (.txt), Intel HEX or binary. Then run it from the monitor, \
         for example with 280R.",
    )));
    let power_btn = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_btn.set_tooltip_markup(Some(&tip(
        "Power",
        "Switches the Apple-1 off and on again, which clears memory.",
    )));
    let reset_btn = gtk::Button::with_label("Reset");
    reset_btn.set_tooltip_markup(Some(&tip(
        "RESET key",
        "Stops the program and returns to the monitor's \\ prompt. Memory is kept.\nKeyboard: F12",
    )));
    let clear_btn = gtk::Button::with_label("Clear Screen");
    clear_btn.set_tooltip_markup(Some(&tip(
        "CLEAR SCREEN key",
        "Clears the display, as the real key does. The program keeps running.\nKeyboard: F11",
    )));
    let turbo_btn = gtk::ToggleButton::with_label("Turbo");
    turbo_btn.set_tooltip_markup(Some(&tip(
        "Turbo",
        "Runs the 6502 25 times faster than its 1 MHz. The display speeds up too: \
         the real one prints about 60 characters a second.",
    )));
    let tour_btn = gtk::Button::with_label("?");
    tour_btn.set_tooltip_markup(Some(&tip(
        "Tour",
        "A short walk through the parts of the emulator.",
    )));
    for b in [
        open_btn.upcast_ref::<gtk::Widget>(),
        power_btn.upcast_ref(),
        reset_btn.upcast_ref(),
        clear_btn.upcast_ref(),
        tour_btn.upcast_ref(),
    ] {
        b.set_focusable(false);
        header.pack_start(b);
    }
    turbo_btn.set_focusable(false);
    header.pack_end(&turbo_btn);
    window.set_titlebar(Some(&header));

    // ---- display
    let crt = gtk::DrawingArea::new();
    let (w, h) = screen::size();
    crt.set_content_width(w);
    crt.set_content_height(h);
    crt.add_css_class("a1-crt");
    crt.set_tooltip_markup(Some(&tip(
        "Display and keyboard",
        "40 columns by 24 lines, upper case only, as on the Apple-1. Type to send keys: \
         letters go in as capitals, Backspace sends _ (the monitor's rub-out), \
         and Ctrl+Shift+V pastes text as if typed.",
    )));
    let started = Instant::now();
    {
        let state = state.clone();
        crt.set_draw_func(move |_, cr, _, _| {
            let blink = (started.elapsed().as_millis() / 500).is_multiple_of(2);
            screen::draw(cr, &state.borrow().m.bus.screen, blink);
        });
    }

    // Open the window with the real two-line text, so it's sized for it.
    let status = gtk::Label::new(Some(&status_text(&state.borrow())));
    status.add_css_class("a1-status");
    status.set_tooltip_markup(Some(&tip(
        "Status",
        "The memory fitted, which monitor is in use or the PC of the running program, \
         and the last message.",
    )));
    status.set_xalign(0.0);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_max_width_chars(60);

    let board = gtk::Box::new(gtk::Orientation::Vertical, 10);
    board.add_css_class("a1-board");
    board.append(&crt);
    board.append(&status);
    let (tour, tour_layer) = Tour::new(&board);
    window.set_child(Some(&tour_layer));
    tour.set_steps(vec![
        Step::new(
            "Welcome to the Apple-1",
            "This short tour shows the parts of the emulator. Use Next and Back, or the \
             arrow keys; Esc or \u{d7} closes it. Everything keeps working while you read, \
             so try things as you go.",
            Target::Center,
        ),
        Step::new(
            "Display and keyboard",
            "40 columns by 24 lines of upper-case text, printed at the Apple-1's own pace \
             of 60 characters a second. Type to send keys: Backspace is _ (the monitor's \
             rub-out), and Ctrl+Shift+V pastes text as if typed.",
            Target::Area(vec![crt.clone().upcast()]),
        ),
        Step::new(
            "The monitor",
            "The \\ prompt is the monitor. Type an address to see a byte (0280), a range to \
             see many (0280.028F), an address, a colon and bytes to store them \
             (0280: A9 00), or an address and R to run a program there (0280R). \
             End each line with Return.",
            Target::Area(vec![crt.clone().upcast()]),
        ),
        Step::new(
            "Status line",
            "The memory fitted, which monitor is in use or the PC of a running program, \
             and the last message.",
            Target::Area(vec![status.clone().upcast()]),
        ),
        Step::new(
            "Load a program",
            "Opens monitor hex text (.txt), Intel HEX or binary files. Then run the program \
             from the monitor, for example with 280R.",
            Target::Header(open_btn.clone().upcast()),
        ),
        Step::new(
            "Power",
            "Switches the Apple-1 off and on again, which clears memory.",
            Target::Header(power_btn.clone().upcast()),
        ),
        Step::new(
            "RESET",
            "The Apple-1's RESET key: stops the program and returns to the monitor's \\ \
             prompt. Memory is kept. Keyboard: F12.",
            Target::Header(reset_btn.clone().upcast()),
        ),
        Step::new(
            "CLEAR SCREEN",
            "The CLEAR SCREEN key: clears the display. The program keeps running. \
             Keyboard: F11.",
            Target::Header(clear_btn.clone().upcast()),
        ),
        Step::new(
            "Turbo",
            "Runs the 6502 25 times faster than its 1 MHz, printing included.",
            Target::Header(turbo_btn.clone().upcast()),
        ),
        Step::new(
            "Try it",
            "Type 0280: A9 C1 20 EF FF 4C 1F FF and Return to store a tiny program, then \
             0280R and Return to run it. It prints A with the monitor's ECHO routine and \
             goes back to the monitor.\nThe ? button runs this tour again.",
            Target::Center,
        ),
    ]);
    {
        let t = tour.clone();
        tour_btn.connect_clicked(move |_| t.start());
    }
    tour.take_keys(&window);

    // ---- keyboard
    let keys = gtk::EventControllerKey::new();
    {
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
            match keyval {
                gdk::Key::F12 => st.m.reset(),
                gdk::Key::F11 => st.m.bus.screen.clear(),
                _ => match key_code(keyval, mods) {
                    Some(c) => st.m.type_key(c),
                    None => return glib::Propagation::Proceed,
                },
            }
            glib::Propagation::Stop
        });
    }
    window.add_controller(keys);

    // ---- header actions
    {
        let state = state.clone();
        turbo_btn.connect_toggled(move |b| state.borrow_mut().turbo = b.is_active());
    }
    {
        let state = state.clone();
        reset_btn.connect_clicked(move |_| state.borrow_mut().m.reset());
    }
    {
        let state = state.clone();
        clear_btn.connect_clicked(move |_| state.borrow_mut().m.bus.screen.clear());
    }
    {
        let state = state.clone();
        power_btn.connect_clicked(move |_| {
            let mut st = state.borrow_mut();
            st.m = Apple1::new(st.ram_kb, st.cfg_rom);
            st.note = Some("Power cycled".into());
        });
    }
    {
        let (state, window) = (state.clone(), window.clone());
        open_btn.connect_clicked(move |_| {
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Apple-1 programs"));
            for p in [
                "*.txt", "*.hex", "*.ihx", "*.bin", "*.TXT", "*.HEX", "*.BIN",
            ] {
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
        crt.add_tick_callback(move |da, _| {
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
            let text = status_text(&st);
            if status.text() != text {
                status.set_text(&text);
            }
            da.queue_draw();
            glib::ControlFlow::Continue
        });
    }

    if let Some(port) = cfg.debug {
        let (state, turbo_btn, tour) = (state.clone(), turbo_btn.clone(), tour.clone());
        let windows = vec![("main", window.clone().upcast::<gtk::Window>())];
        let r = debug::serve(port, windows, DEBUG_HELP, move |c| {
            if c.name == "tour" {
                match c.args.first().map(|a| a.to_ascii_lowercase()).as_deref() {
                    Some("start") => tour.start(),
                    Some("next") => tour.next(),
                    Some("back") => tour.back(),
                    Some("close") => tour.close(),
                    None | Some("status") => {}
                    Some(a) => return Err(format!("tour start|next|back|close, not {a}")),
                }
                return Ok(match tour.current() {
                    Some((i, n, title)) => format!("step {} of {n}: {title}", i + 1),
                    None => "not running".into(),
                });
            }
            if c.name == "turbo" {
                // through the button, which updates the state itself
                turbo_btn.set_active(c.on_off(0)?);
                return Ok(String::new());
            }
            debug_command(&mut state.borrow_mut(), c)
        });
        if let Err(e) = r {
            eprintln!("apple1: can't open debug port {port}: {e}");
        }
    }

    window.present();
    // The first time, the tour starts by itself.
    tour.first_run("apple1");
}

fn paste(window: &gtk::ApplicationWindow, state: &Rc<RefCell<State>>) {
    let clipboard = window.clipboard();
    let state = state.clone();
    glib::spawn_future_local(async move {
        if let Ok(Some(text)) = clipboard.read_text_future().await {
            let mut st = state.borrow_mut();
            for c in text.replace("\r\n", "\n").chars() {
                match c {
                    '\n' => st.m.type_key(0x0D),
                    c if c.is_ascii() && !c.is_ascii_control() => st.m.type_key(c as u8),
                    _ => {}
                }
            }
        }
    });
}

fn status_text(st: &State) -> String {
    let m = &st.m;
    let ram = format!("{}K+4K RAM", st.ram_kb);
    let run = if m.in_monitor() {
        if m.builtin_monitor() {
            format!("built-in monitor: {}", m.monitor_status())
        } else {
            "monitor PROM".to_string()
        }
    } else {
        format!("running  PC {:04X}", m.cpu.pc)
    };
    let msg = m.message.as_ref().or(st.note.as_ref());
    format!("{ram} | {run}\n{}", msg.map(String::as_str).unwrap_or(" "))
}

const DEBUG_HELP: &str = "\
machine commands:
status                   the status line
regs                     CPU registers
peek ADDR [LEN]          dump memory (LEN default 10h; numbers are hex)
poke ADDR BYTE...        store bytes (RAM only)
type TEXT                type on the keyboard (\\r for Return, \\e, \\xHH)
screen                   the display's text
reset                    the RESET key
clear                    the CLEAR SCREEN key
load PATH[@ADDR]         load a program
turbo on|off             run 25x faster
tour [start|next|back|close]  run the UI tour, or say which step is shown";

fn debug_command(st: &mut State, c: &debug::Command) -> debug::Reply {
    match c.name.as_str() {
        "status" => Ok(status_text(st)),
        "regs" => {
            let p = &st.m.cpu;
            Ok(format!(
                "PC={:04X} A={:02X} X={:02X} Y={:02X} SP={:02X} P={:02X}",
                p.pc, p.a, p.x, p.y, p.sp, p.p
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
                st.m.bus.poke(a.wrapping_add(i as u32) as u16, v as u8);
            }
            Ok(String::new())
        }
        "type" => {
            let bytes = debug::unescape(c.rest)?;
            let n = bytes.len();
            for b in bytes {
                st.m.type_key(b);
            }
            Ok(format!("{n} keys queued"))
        }
        "screen" => Ok(st.m.bus.screen.text()),
        "reset" => {
            st.m.reset();
            Ok(String::new())
        }
        "clear" => {
            st.m.bus.screen.clear();
            Ok(String::new())
        }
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
