use retro_common::mos6502 as cpu;
mod colour;
mod inspect;
mod kim;
mod loader;
mod riot;
mod symbols;

use glib::translate::IntoGlib;
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use kim::{KEY_AD, KEY_DA, KEY_GO, KEY_PC, KEY_PLUS, Key, Kim};
use retro_common::asm6502::Tok;
use retro_common::tour::{Step, Target, Tour};
use retro_common::{asm6502, debug, tip};
use std::cell::{Cell, RefCell};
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
.kim-code .code-list {
    background: #10140f; color: #b8e0b0; font-family: monospace; font-size: 12px;
    padding: 4px 6px;
}
.kim-code label { color: #d8e8d8; }
.kim-code .code-pane:focus > .code-list { box-shadow: inset 0 0 0 2px #4f7fb5; }
.kim-code .code-regs {
    background: #10140f; font-family: monospace; font-size: 12px; padding: 4px 6px;
}
.kim-code .mem-pane:focus > .code-list { box-shadow: inset 0 0 0 2px #4f7fb5; }
.kim-code .mem-info { font-family: monospace; font-size: 12px; }
.kim-code .error { color: #ff9a8a; }
.kim-tty textview, .kim-tty textview text {
    background: #f4f0e0; color: #202020; font-family: monospace; font-size: 13px;
}
"#;

struct Config {
    rom_dir: Option<PathBuf>,
    expand: bool,
    program: Option<String>,
    debug: Option<u16>,
    /// `--assemble SRC [OUT]`: assemble and exit.
    assemble: Option<(PathBuf, Option<PathBuf>)>,
    /// `--disassemble FILE[@ADDR]`: disassemble and exit.
    disassemble: Option<String>,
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
    /// The loaded program's labels, for the disassembler.
    names: symbols::Names,
    /// Code panel: show the code at the PC (or the monitor's address)?
    follow: bool,
    /// The address of the code panel's top line.
    view: u16,
    /// Where the line assembler puts the next instruction.
    asm_at: u16,
    /// The instruction picked in the code panel, by click or arrow keys.
    cursor: Option<u16>,
    /// Registers at each stop, to mark what a step changed.
    regs: inspect::RegTrack,
    /// The memory panel.
    mem: inspect::MemView,
    /// Why the last change in the memory panel didn't happen.
    mem_note: Option<String>,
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
        assemble: None,
        disassemble: None,
    };
    let mut args = std::env::args().skip(1).peekable();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--rom-dir" => cfg.rom_dir = Some(args.next().ok_or("--rom-dir needs a value")?.into()),
            "--expand" => cfg.expand = true,
            "--debug" => cfg.debug = Some(debug::port_arg("--debug", args.next())?),
            "--assemble" => {
                let src = args.next().ok_or("--assemble needs a source file")?;
                let out = args.next_if(|a| !a.starts_with('-')).map(PathBuf::from);
                cfg.assemble = Some((src.into(), out));
            }
            "--disassemble" => {
                cfg.disassemble = Some(args.next().ok_or("--disassemble needs a file")?)
            }
            "-h" | "--help" => {
                println!(
                    "usage: kim1 [--rom-dir DIR] [--expand] [--debug PORT] [PROGRAM[@ADDR]]\n\
                            kim1 --assemble SOURCE [OUT.ptp|OUT.hex]\n\
                            kim1 --disassemble PROGRAM[@ADDR]\n\n\
                     PROGRAM: 6502 assembly (.asm, .s), KIM paper tape (.ptp), Intel HEX\n\
                     (.hex) or raw binary (raw binaries load at $0200 unless @ADDR is given).\n\
                     --assemble     print a listing; write paper tape or Intel HEX if OUT is given\n\
                     --disassemble  print the program as 6502 code\n\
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
    let done = |r: Result<(), String>| match r {
        Ok(()) => glib::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kim1: {e}");
            glib::ExitCode::FAILURE
        }
    };
    if let Some((src, out)) = &cfg.assemble {
        return done(cli_assemble(src, out.as_deref()));
    }
    if let Some(p) = &cfg.disassemble {
        return done(cli_disassemble(p));
    }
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

/// What a keypad key does, and the PC keys that press it (as in
/// [`map_key`]).
fn key_tip(key: Key) -> String {
    let (name, what, keys) = match key {
        Key::Pad(KEY_GO) => (
            "GO: run",
            "Runs the program from the address shown. With SST on, runs one instruction.",
            "Enter, G or F5",
        ),
        Key::Stop => (
            "ST: stop",
            "Stops the running program and shows the address where it stopped.",
            "Esc or S",
        ),
        Key::Reset => (
            "RS: reset",
            "Resets the 6502 and returns to the monitor. Memory is kept.",
            "R or F12",
        ),
        Key::Pad(KEY_AD) => (
            "AD: address",
            "The hex keys now type an address, in the left four digits.",
            "F1 or [",
        ),
        Key::Pad(KEY_DA) => (
            "DA: data",
            "The hex keys now type the byte at the address shown, storing it in memory.",
            "F2 or ]",
        ),
        Key::Pad(KEY_PC) => (
            "PC: program counter",
            "Shows the address where the program stopped, so GO carries on from there.",
            "F3 or P",
        ),
        Key::Pad(KEY_PLUS) => ("+: next", "Steps on to the next address.", "Space, + or F4"),
        Key::Pad(d) => {
            let c = format!("{d:X}");
            return tip(
                &format!("Hex key {c}"),
                &format!(
                    "Types the digit {c}, into the address after AD or into the data after DA.\nKeyboard: {c}"
                ),
            );
        }
    };
    tip(name, &format!("{what}\nKeyboard: {keys}"))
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
        names: symbols::Names::default(),
        follow: true,
        view: CODE_FIRST,
        asm_at: 0x0200,
        cursor: None,
        regs: inspect::RegTrack::default(),
        mem: inspect::MemView::default(),
        mem_note: None,
    };
    if let Some(p) = &cfg.program {
        let (path, addr) = loader::split_address(p);
        let r = loader::load_program(&mut state.kim, &path, addr);
        state.note = Some(loaded(&mut state, r, ""));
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
    open_btn.set_tooltip_markup(Some(&tip(
        "Load a program",
        "6502 assembly (.asm), KIM paper tape (.ptp), Intel HEX or binary. Then press GO.",
    )));
    let power_btn = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_btn.set_tooltip_markup(Some(&tip(
        "Power",
        "Switches the KIM-1 off and on again, which clears memory.",
    )));
    let turbo_btn = gtk::ToggleButton::with_label("Turbo");
    turbo_btn.set_tooltip_markup(Some(&tip(
        "Turbo",
        "Runs the 6502 25 times faster than its 1 MHz.",
    )));
    let mem_btn = gtk::ToggleButton::with_label("Memory");
    mem_btn.set_tooltip_markup(Some(&tip(
        "Memory panel",
        "Shows memory as hex and text. Click a byte and type hex digits to change it.",
    )));
    let code_btn = gtk::ToggleButton::with_label("Code");
    code_btn.set_tooltip_markup(Some(&tip(
        "Code panel",
        "Shows the registers, the disassembly around the PC and a line assembler.",
    )));
    let tty_btn = gtk::ToggleButton::with_label("TTY");
    tty_btn.set_tooltip_markup(Some(&tip(
        "Teletype",
        "Shows the serial terminal, for programs that use OUTCH and GETCH (built-in monitor only).",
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
    for b in [&mem_btn, &code_btn, &tty_btn, &turbo_btn] {
        b.set_focusable(false);
        header.pack_end(b);
    }
    window.set_titlebar(Some(&header));

    // ---- display
    let display = gtk::DrawingArea::new();
    display.set_content_width(6 * 64 + 40 + 40);
    display.set_content_height(124);
    display.add_css_class("kim-display");
    display.set_tooltip_markup(Some(&tip(
        "LED display",
        "The left four digits show an address, the right two the byte stored there. \
         A running program can light the digits itself.",
    )));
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
            label.set_tooltip_markup(Some(&key_tip(key)));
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
    sst_box.set_tooltip_markup(Some(&tip(
        "SST: single step",
        "When on, the KIM-1 stops after each instruction and shows the next address: \
         press GO to run one more.",
    )));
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
    tty_view.set_tooltip_markup(Some(&tip(
        "Teletype output",
        "What programs print with the monitor's OUTCH routine.",
    )));
    let tty_entry = gtk::Entry::builder()
        .placeholder_text("Type and press Enter to send")
        .build();
    tty_entry.set_tooltip_markup(Some(&tip(
        "Teletype input",
        "Type a line and press Enter to send it, ending with a carriage return. \
         Programs read it with GETCH.",
    )));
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
    status.set_tooltip_markup(Some(&tip(
        "Status",
        "The monitor in use, whether the 6502 is running and where, and the last message.",
    )));
    status.set_xalign(0.0);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_max_width_chars(44);

    // ---- code panel: disassembly and a line assembler
    // A label rather than a TextView: the listing changes many times a
    // second while a program runs, and a TextView lays out its lines in the
    // background, so some frames were drawn with lines cut off.
    let code_view = gtk::Label::builder()
        .xalign(0.0)
        .yalign(0.0)
        .css_classes(["code-list"])
        .build();
    code_view.set_size_request(300, CODE_LINES as i32 * 17);
    let view_entry = gtk::Entry::builder()
        .placeholder_text("Address")
        .max_width_chars(8)
        .width_chars(8)
        .build();
    view_entry.set_tooltip_markup(Some(&tip(
        "Go to address",
        "Type an address from 0200 to 03FF in hex and press Enter to show the code there. \
         The listing covers 0200\u{2013}03FF, the RAM free for programs.",
    )));
    let follow = gtk::CheckButton::with_label("Follow PC");
    follow.set_active(true);
    follow.set_tooltip_markup(Some(&tip(
        "Follow PC",
        "Keep the listing on the instruction at the PC as the program runs, or on the \
         monitor's address while it has control. Clicking a line turns this off.",
    )));
    let view_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    view_row.append(&view_entry);
    view_row.append(&follow);
    let asm_label = gtk::Label::new(Some("Assemble at 0200:"));
    asm_label.set_xalign(0.0);
    asm_label.set_tooltip_markup(Some(&tip(
        "Assembly address",
        "Where the next instruction goes. It moves on after each one.",
    )));
    let asm_entry = gtk::Entry::builder()
        .placeholder_text("LDA #$01   or   0300: JSR SCANDS")
        .build();
    asm_entry.set_tooltip_markup(Some(&tip(
        "Line assembler",
        "Type one 6502 instruction and press Enter to store it at the address above. \
         Start with an address and a colon (0300:) to put it somewhere else. \
         Numbers are decimal unless they start with $. KIM-1 names such as SCANDS work.",
    )));
    let asm_msg = gtk::Label::new(Some(" "));
    asm_msg.set_tooltip_markup(Some(&tip(
        "Result",
        "The instruction just stored, with its bytes, or what was wrong with it.",
    )));
    asm_msg.set_xalign(0.0);
    asm_msg.set_ellipsize(gtk::pango::EllipsizeMode::End);
    asm_msg.set_max_width_chars(36);
    let code_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    code_box.add_css_class("kim-code");
    code_box.append(&view_row);
    let regs_label = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["code-regs"])
        .build();
    regs_label.set_tooltip_markup(Some(&tip(
        "Registers",
        "The program counter, accumulator, index registers, stack pointer and \
         processor status, with each flag lit when set: Negative, oVerflow, Break, \
         Decimal, Interrupt disable, Zero, Carry. While the monitor has control these \
         are the registers it saved at 00EF\u{2013}00F5, which GO loads back: change \
         them there in the memory panel. After a step or a stop, what changed is \
         highlighted.",
    )));
    code_box.append(&regs_label);
    // The listing takes clicks and the arrow keys, so it sits in a box that
    // can hold the keyboard focus (a plain label can't).
    let code_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
    code_pane.add_css_class("code-pane");
    code_pane.set_focusable(true);
    code_pane.set_tooltip_markup(Some(&tip(
        "Disassembly",
        "> and the green bar mark the instruction at the PC.\n\
         Click a line to put the cursor (blue) on it, then:\n\
         \u{2191} \u{2193}  previous or next instruction\n\
         PgUp PgDn  a screenful\n\
         Enter  edit the instruction\n\
         Home or Esc  follow the PC again",
    )));
    code_pane.append(&code_view);
    code_box.append(&code_pane);
    code_box.append(&asm_label);
    code_box.append(&asm_entry);
    code_box.append(&asm_msg);
    code_box.set_visible(false);
    {
        let code_box = code_box.clone();
        code_btn.connect_toggled(move |b| code_box.set_visible(b.is_active()));
    }
    {
        let state = state.clone();
        follow.connect_toggled(move |b| {
            let mut st = state.borrow_mut();
            st.follow = b.is_active();
            if st.follow {
                st.cursor = None;
            }
        });
    }
    {
        let (state, follow) = (state.clone(), follow.clone());
        view_entry.connect_activate(move |e| {
            let Ok(a) = u16::from_str_radix(e.text().trim().trim_start_matches('$'), 16) else {
                e.add_css_class("error");
                return;
            };
            if !in_code(a) {
                e.add_css_class("error");
                return;
            }
            e.remove_css_class("error");
            follow.set_active(false);
            let mut st = state.borrow_mut();
            st.view = a;
            set_cursor(&mut st, a);
        });
    }
    // Set when Enter in the listing opened an instruction for editing.
    let editing = Rc::new(Cell::new(false));
    {
        let (state, asm_msg) = (state.clone(), asm_msg.clone());
        let (editing, code_pane) = (editing.clone(), code_pane.clone());
        asm_entry.connect_activate(move |e| {
            let r = assemble_into(&mut state.borrow_mut(), e.text().trim());
            match r {
                Ok(line) => {
                    asm_msg.remove_css_class("error");
                    asm_msg.set_text(line.trim_end());
                    e.set_text("");
                    if editing.take() {
                        let mut st = state.borrow_mut();
                        let next = st.asm_at;
                        set_cursor(&mut st, next);
                        drop(st);
                        code_pane.grab_focus();
                    }
                }
                Err(err) => {
                    asm_msg.add_css_class("error");
                    asm_msg.set_text(&err);
                }
            }
        });
    }

    // What a click or key in the listing does; the debug port's `code`
    // command goes through here too.
    let code_act: Rc<dyn Fn(CodeAct)> = {
        let (state, follow, asm_entry) = (state.clone(), follow.clone(), asm_entry.clone());
        let editing = editing.clone();
        Rc::new(move |a: CodeAct| {
            let (following, edit) = {
                let mut st = state.borrow_mut();
                let edit = code_action(&mut st, a);
                (st.follow, edit)
            };
            // the toggled handler borrows the state: it's free again here
            if follow.is_active() != following {
                follow.set_active(following);
            }
            if let Some(text) = edit {
                editing.set(true);
                asm_entry.set_text(&text);
                asm_entry.grab_focus();
                asm_entry.select_region(0, -1);
            }
        })
    };
    {
        let click = gtk::GestureClick::new();
        let (act, pane, label) = (code_act.clone(), code_pane.clone(), code_view.clone());
        click.connect_pressed(move |_, _, x, y| {
            pane.grab_focus();
            let Some(p) =
                pane.compute_point(&label, &gtk::graphene::Point::new(x as f32, y as f32))
            else {
                return;
            };
            let (_, top) = label.layout_offsets();
            let (_, height) = label.layout().pixel_size();
            let lines = label.text().lines().count();
            if let Some(i) = line_at(p.y() as f64 - top as f64, height as f64, lines) {
                act(CodeAct::Line(i));
            }
        });
        code_pane.add_controller(click);
    }
    {
        let keys = gtk::EventControllerKey::new();
        let (act, window) = (code_act.clone(), window.clone());
        keys.connect_key_pressed(move |_, keyval, _, mods| {
            use gdk::Key as K;
            if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            let a = match keyval {
                K::Up | K::KP_Up => CodeAct::Up,
                K::Down | K::KP_Down => CodeAct::Down,
                K::Page_Up | K::KP_Page_Up => CodeAct::PageUp,
                K::Page_Down | K::KP_Page_Down => CodeAct::PageDown,
                K::Home | K::KP_Home => CodeAct::Follow,
                K::Return | K::KP_Enter => CodeAct::Edit,
                K::Escape => {
                    act(CodeAct::Follow);
                    gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
                    return glib::Propagation::Stop;
                }
                // everything else still works the keypad
                _ => return glib::Propagation::Proceed,
            };
            act(a);
            glib::Propagation::Stop
        });
        code_pane.add_controller(keys);
    }

    // ---- memory panel
    let mem_entry = gtk::Entry::builder()
        .placeholder_text("Address")
        .max_width_chars(8)
        .width_chars(8)
        .build();
    mem_entry.set_tooltip_markup(Some(&tip(
        "Go to address",
        "Type an address in hex and press Enter to show memory there.",
    )));
    let mem_follow = gtk::CheckButton::with_label("Follow monitor");
    mem_follow.set_active(true);
    mem_follow.set_tooltip_markup(Some(&tip(
        "Follow monitor",
        "Keep the monitor's address (the one on the display) in view while it has \
         control. Clicking a byte turns this off.",
    )));
    let mem_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    mem_row.append(&mem_entry);
    mem_row.append(&mem_follow);
    let mem_view = gtk::Label::builder()
        .xalign(0.0)
        .yalign(0.0)
        .css_classes(["code-list"])
        .build();
    let mem_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
    mem_pane.add_css_class("mem-pane");
    mem_pane.set_focusable(true);
    mem_pane.set_tooltip_markup(Some(&tip(
        "Memory",
        "Eight bytes a line, in hex and as text. Bright bytes have just changed; green \
         is the monitor's address. -- marks I/O registers and addresses with nothing \
         fitted.\n\
         Click a byte, then:\n\
         0\u{2013}9 A\u{2013}F  type a new value (two digits)\n\
         \u{2190} \u{2192} \u{2191} \u{2193}  move a byte or a line\n\
         PgUp PgDn  a screenful\n\
         Esc  drop half a byte, or follow the monitor again",
    )));
    mem_pane.append(&mem_view);
    let mem_info = gtk::Label::new(Some(" "));
    mem_info.add_css_class("mem-info");
    mem_info.set_xalign(0.0);
    mem_info.set_wrap(true);
    mem_info.set_max_width_chars(40);
    mem_info.set_tooltip_markup(Some(&tip(
        "Byte",
        "The address at the cursor (or the monitor's address), its name if it has one, \
         its value in hex and decimal, and what is there.",
    )));
    let mem_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    mem_box.add_css_class("kim-code");
    mem_box.append(&mem_row);
    mem_box.append(&mem_pane);
    mem_box.append(&mem_info);
    mem_box.set_visible(false);
    {
        let mem_box = mem_box.clone();
        mem_btn.connect_toggled(move |b| mem_box.set_visible(b.is_active()));
    }
    {
        let state = state.clone();
        mem_follow.connect_toggled(move |b| {
            let Ok(mut st) = state.try_borrow_mut() else {
                return;
            };
            if b.is_active() {
                st.mem.act_follow();
            } else {
                st.mem.follow = false;
            }
        });
    }
    // What a click or key in the memory view does; the debug port's `mem`
    // command goes through here too.
    let mem_act: Rc<dyn Fn(inspect::MemAct) -> Result<(), String>> = {
        let (state, mem_follow) = (state.clone(), mem_follow.clone());
        Rc::new(move |a| {
            let (r, follow) = {
                let mut st = state.borrow_mut();
                let st = &mut *st;
                let r = st.mem.act(&mut st.kim, a);
                st.mem_note = r.clone().err();
                (r, st.mem.follow)
            };
            if mem_follow.is_active() != follow {
                mem_follow.set_active(follow);
            }
            r
        })
    };
    {
        let act = mem_act.clone();
        mem_entry.connect_activate(move |e| {
            match u16::from_str_radix(e.text().trim().trim_start_matches('$'), 16) {
                Ok(a) => {
                    e.remove_css_class("error");
                    act(inspect::MemAct::Goto(a)).ok();
                }
                Err(_) => e.add_css_class("error"),
            }
        });
    }
    {
        let click = gtk::GestureClick::new();
        let (act, pane, label) = (mem_act.clone(), mem_pane.clone(), mem_view.clone());
        click.connect_pressed(move |_, _, x, y| {
            pane.grab_focus();
            let Some(p) =
                pane.compute_point(&label, &gtk::graphene::Point::new(x as f32, y as f32))
            else {
                return;
            };
            let (ox, oy) = label.layout_offsets();
            let scale = gtk::pango::SCALE as f64;
            let (inside, index, _) = label.layout().xy_to_index(
                ((p.x() as f64 - ox as f64) * scale) as i32,
                ((p.y() as f64 - oy as f64) * scale) as i32,
            );
            if !inside {
                return;
            }
            let text = label.text();
            let before = &text[..(index as usize).min(text.len())];
            let line = before.matches('\n').count();
            let col = before.len() - before.rfind('\n').map_or(0, |n| n + 1);
            act(inspect::MemAct::Click(line, col)).ok();
        });
        mem_pane.add_controller(click);
    }
    {
        let keys = gtk::EventControllerKey::new();
        let (act, state, window) = (mem_act.clone(), state.clone(), window.clone());
        keys.connect_key_pressed(move |_, keyval, _, mods| {
            use gdk::Key as K;
            use inspect::MemAct as M;
            if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                return glib::Propagation::Proceed;
            }
            let page = (inspect::MEM_ROWS * inspect::MEM_COLS) as i32;
            let row = inspect::MEM_COLS as i32;
            let a = match keyval {
                K::Left | K::KP_Left => M::Move(-1),
                K::Right | K::KP_Right => M::Move(1),
                K::Up | K::KP_Up => M::Move(-row),
                K::Down | K::KP_Down => M::Move(row),
                K::Page_Up | K::KP_Page_Up => M::Move(-page),
                K::Page_Down | K::KP_Page_Down => M::Move(page),
                K::Home | K::KP_Home => M::Follow,
                K::BackSpace => M::Cancel,
                K::Escape => {
                    if state.borrow().mem.pending.is_some() {
                        M::Cancel
                    } else {
                        act(M::Follow).ok();
                        gtk::prelude::GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
                        return glib::Propagation::Stop;
                    }
                }
                _ => match keyval.to_unicode().and_then(|c| c.to_digit(16)) {
                    Some(d) => M::Digit(d as u8),
                    // everything else still works the keypad
                    None => return glib::Propagation::Proceed,
                },
            };
            act(a).ok();
            glib::Propagation::Stop
        });
        mem_pane.add_controller(keys);
    }

    let left = gtk::Box::new(gtk::Orientation::Vertical, 18);
    left.set_hexpand(true);
    left.append(&display);
    left.append(&grid);
    left.append(&status);
    let board = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    board.add_css_class("kim-board");
    board.append(&left);
    board.append(&code_box);
    board.append(&mem_box);
    board.append(&tty_box);
    let (tour, tour_layer) = Tour::new(&board);
    window.set_child(Some(&tour_layer));

    // ---- the tour
    {
        let keys = |pick: &dyn Fn(Key) -> bool| -> Vec<gtk::Widget> {
            key_widgets
                .iter()
                .filter(|(k, _)| pick(*k))
                .map(|(_, w)| w.clone().upcast())
                .collect()
        };
        let area = |ws: &[&gtk::Widget]| Target::Area(ws.iter().map(|w| (*w).clone()).collect());
        let show = |b: &gtk::ToggleButton, on: bool| {
            let b = b.clone();
            move || b.set_active(on)
        };
        let (code_open, code_shut) = (show(&code_btn, true), show(&code_btn, false));
        let (tty_open, tty_shut) = (show(&tty_btn, true), show(&tty_btn, false));
        let (mem_open, mem_shut) = (show(&mem_btn, true), show(&mem_btn, false));
        tour.set_steps(vec![
            Step::new(
                "Welcome to the KIM-1",
                "This short tour shows the parts of the emulator. Use Next and Back, \
                 or the arrow keys; Esc or \u{d7} closes it. Everything keeps working while \
                 you read, so try things as you go.",
                Target::Center,
            ),
            Step::new(
                "The display",
                "Six LED digits. The left four show an address and the right two the \
                 byte stored there. A running program can light them itself, as the \
                 counter example does.",
                area(&[display.upcast_ref()]),
            ),
            Step::new(
                "Hex keys",
                "Type addresses and data in hex. Your keyboard's 0\u{2013}9 and A\u{2013}F do the same.",
                Target::Area(keys(&|k| matches!(k, Key::Pad(c) if c < 0x10))),
            ),
            Step::new(
                "Entry keys",
                "AD: the hex keys change the address. DA: they change the byte there, \
                 which stores it in memory. +: on to the next address. PC: back to \
                 where the program stopped.\n\
                 Keyboard: F1 or [, F2 or ], Space or +, F3 or P.",
                Target::Area(keys(&|k| {
                    matches!(k, Key::Pad(c) if [KEY_AD, KEY_DA, KEY_PC, KEY_PLUS].contains(&c))
                })),
            ),
            Step::new(
                "Run and stop",
                "GO runs the program at the address shown. ST stops it and shows where \
                 it stopped. RS resets the computer and keeps memory.\n\
                 Keyboard: Enter or G, Esc or S, F12 or R.",
                Target::Area(keys(&|k| {
                    matches!(k, Key::Stop | Key::Reset) || k == Key::Pad(KEY_GO)
                })),
            ),
            Step::new(
                "Single step",
                "With SST on, each press of GO runs one instruction and then shows the \
                 next address, so you can follow a program step by step.",
                area(&[sst_box.upcast_ref()]),
            ),
            Step::new(
                "Status line",
                "Which monitor is in use, whether a program is running and where, and \
                 messages such as what was just loaded.",
                area(&[status.upcast_ref()]),
            ),
            Step::new(
                "Load a program",
                "Opens 6502 assembly (.asm), KIM paper tape (.ptp), Intel HEX or binary \
                 files. Assembly is assembled as it loads. Then press GO to run it.",
                Target::Header(open_btn.clone().upcast()),
            ),
            Step::new(
                "Power",
                "Switches the KIM-1 off and on again, which clears memory.",
                Target::Header(power_btn.clone().upcast()),
            ),
            Step::new(
                "Turbo",
                "Runs the 6502 25 times faster than its 1 MHz.",
                Target::Header(turbo_btn.clone().upcast()),
            ),
            Step::new(
                "Code panel",
                "The Code button opens this panel: the registers at the top, then the \
                 program around the PC, with > on the current instruction. Below it, \
                 type an instruction such as LDA #$01 and press Enter to store it in \
                 memory. Click a line to put a cursor on it: the arrow keys move it, \
                 Enter edits that instruction, and Home goes back to the PC.",
                area(&[code_box.upcast_ref()]),
            )
            .on_enter({
                let (tty_shut, mem_shut, code_open) =
                    (tty_shut.clone(), mem_shut.clone(), code_open.clone());
                move || {
                    tty_shut();
                    mem_shut();
                    code_open();
                }
            }),
            Step::new(
                "Memory panel",
                "The Memory button opens this panel: memory as hex and text, following \
                 the monitor's address. Bytes a program has just changed are bright. \
                 Click a byte and type two hex digits to change it; the arrow keys and \
                 PgUp/PgDn move around.",
                area(&[mem_box.upcast_ref()]),
            )
            .on_enter({
                let (tty_shut, code_shut, mem_open) =
                    (tty_shut.clone(), code_shut.clone(), mem_open.clone());
                move || {
                    tty_shut();
                    code_shut();
                    mem_open();
                }
            }),
            Step::new(
                "Teletype",
                "The TTY button opens the teletype. Programs that print with the \
                 monitor's OUTCH show up here, and what you type in the box goes to \
                 GETCH. It needs the built-in monitor.",
                area(&[tty_box.upcast_ref()]),
            )
            .on_enter({
                let mem_shut = mem_shut.clone();
                move || {
                    code_shut();
                    mem_shut();
                    tty_open();
                }
            }),
            Step::new(
                "Try it",
                "Press AD and type 0200, then DA and type A9: you've stored $A9 at \
                 $0200. Or load examples/counter.asm and press GO.\n\
                 The ? button runs this tour again.",
                Target::Center,
            )
            .on_enter(tty_shut),
        ]);
        // Put the panels back as they were.
        let panels = [code_btn.clone(), tty_btn.clone(), mem_btn.clone()];
        let before = Rc::new(Cell::new([false; 3]));
        {
            let (before, panels) = (before.clone(), panels.clone());
            tour.connect_start(move || before.set(panels.each_ref().map(|b| b.is_active())));
        }
        tour.connect_finish(move || {
            for (b, on) in panels.iter().zip(before.get()) {
                b.set_active(on);
            }
        });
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
                let r = loader::load_program(&mut st.kim, &path, None);
                st.note = Some(loaded(&mut st, r, " - press GO"));
            });
        });
    }

    // ---- emulation loop, paced by the frame clock
    {
        let state = state.clone();
        let status = status.clone();
        let tty_view = tty_view.clone();
        let (code_box, code_view, asm_label) =
            (code_box.clone(), code_view.clone(), asm_label.clone());
        let regs_label = regs_label.clone();
        let (mem_box, mem_view, mem_info) = (mem_box.clone(), mem_view.clone(), mem_info.clone());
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
            // tracked even while hidden, so the marks are right when shown
            let (regs, before) = {
                let st = &mut *st;
                st.mem.update(&st.kim, now);
                st.regs.update(&st.kim)
            };
            if mem_box.is_visible() {
                let point = st.kim.in_monitor().then(|| st.kim.point() & 0x1FFF);
                let markup = st.mem.markup(&st.kim, point, now);
                if mem_view.label() != markup {
                    mem_view.set_markup(&markup);
                }
                let (info, bad) = match &st.mem_note {
                    Some(n) => (n.clone(), true),
                    None => (st.mem.info(&st.kim, &st.names), false),
                };
                if mem_info.text() != info {
                    mem_info.set_text(&info);
                }
                if bad != mem_info.has_css_class("error") {
                    if bad {
                        mem_info.add_css_class("error");
                    } else {
                        mem_info.remove_css_class("error");
                    }
                }
            }
            if code_box.is_visible() {
                let markup = inspect::regs_markup(regs, before);
                if regs_label.label() != markup {
                    regs_label.set_markup(&markup);
                }
                code_view_start(&mut st);
                let markup = disasm_markup(&st);
                if code_view.label() != markup {
                    code_view.set_markup(&markup);
                }
                let label = format!("Assemble at {:04X}:", st.asm_at);
                if asm_label.text() != label {
                    asm_label.set_text(&label);
                }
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
        let (code_btn, tty_btn) = (code_btn.clone(), tty_btn.clone());
        let tour = tour.clone();
        let code_act = code_act.clone();
        let (mem_act, mem_btn) = (mem_act.clone(), mem_btn.clone());
        let windows = vec![("main", window.clone().upcast::<gtk::Window>())];
        let r = debug::serve(port, windows, DEBUG_HELP, move |c| {
            if c.name == "turbo" {
                // through the button, which updates the state itself
                turbo_btn.set_active(c.on_off(0)?);
                return Ok(String::new());
            }
            match c.name.as_str() {
                "code" => {
                    let a = match c.args.first().map(|a| a.to_ascii_lowercase()).as_deref() {
                        None => None,
                        Some("up") => Some(CodeAct::Up),
                        Some("down") => Some(CodeAct::Down),
                        Some("pgup") => Some(CodeAct::PageUp),
                        Some("pgdn") => Some(CodeAct::PageDown),
                        Some("home") => Some(CodeAct::Follow),
                        Some("enter") => Some(CodeAct::Edit),
                        Some("line") => {
                            let n = c.args.get(1).ok_or("code line N (0 is the top line)")?;
                            Some(CodeAct::Line(
                                n.parse().map_err(|_| format!("bad line {n}"))?,
                            ))
                        }
                        Some(a) => {
                            return Err(format!(
                                "code up|down|pgup|pgdn|home|enter|line N, not {a}"
                            ));
                        }
                    };
                    if let Some(a) = a {
                        code_act(a);
                    }
                    let st = state.borrow();
                    return Ok(match st.cursor {
                        Some(c) => format!("cursor {c:04X}, view from {:04X}", st.view),
                        None => "following the PC".into(),
                    });
                }
                "mem" => {
                    use inspect::MemAct as M;
                    let page = (inspect::MEM_ROWS * inspect::MEM_COLS) as i32;
                    let row = inspect::MEM_COLS as i32;
                    let word = c.args.first().map(|a| a.to_ascii_lowercase());
                    let acts: Vec<M> = match word.as_deref() {
                        None => vec![],
                        Some("left") => vec![M::Move(-1)],
                        Some("right") => vec![M::Move(1)],
                        Some("up") => vec![M::Move(-row)],
                        Some("down") => vec![M::Move(row)],
                        Some("pgup") => vec![M::Move(-page)],
                        Some("pgdn") => vec![M::Move(page)],
                        Some("home") => vec![M::Follow],
                        Some("esc") => vec![M::Cancel],
                        Some("goto") => vec![M::Goto(c.num(1)? as u16)],
                        Some("click") => vec![M::Click(
                            c.num(1)? as usize,
                            c.args
                                .get(2)
                                .and_then(|n| n.parse().ok())
                                .ok_or("mem click LINE COL")?,
                        )],
                        Some("type") => c
                            .arg(1)?
                            .chars()
                            .map(|ch| ch.to_digit(16).map(|d| M::Digit(d as u8)))
                            .collect::<Option<_>>()
                            .ok_or("mem type takes hex digits")?,
                        Some(a) => {
                            return Err(format!(
                                "mem [goto ADDR|left|right|up|down|pgup|pgdn|home|esc|type HEX|click LINE COL], not {a}"
                            ));
                        }
                    };
                    for a in acts {
                        mem_act(a)?;
                    }
                    let st = state.borrow();
                    return Ok(match word {
                        None => format!(
                            "{}\n{}",
                            st.mem.text(&st.kim),
                            st.mem.info(&st.kim, &st.names)
                        ),
                        Some(_) => match st.mem.cursor {
                            Some(c) => format!("cursor {c:04X}, top {:04X}", st.mem.top),
                            None => format!("following the monitor, top {:04X}", st.mem.top),
                        },
                    });
                }
                "tour" => {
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
                "show" => {
                    let btn = match c.arg(0)?.to_ascii_lowercase().as_str() {
                        "code" => &code_btn,
                        "tty" => &tty_btn,
                        "mem" | "memory" => &mem_btn,
                        p => return Err(format!("no panel named {p} (code, mem, tty)")),
                    };
                    btn.set_active(c.on_off(1)?);
                    return Ok(String::new());
                }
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
    // The first time, the tour starts by itself.
    tour.first_run("kim1");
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
disasm [ADDR] [N]        N instructions (default 16) from ADDR (default: the
                         PC, or the monitor's address while it has control)
asm [ADDR:] INSTRUCTION  assemble one line, at ADDR or after the last one
show code|mem|tty on|off  show or hide a side panel
tour [start|next|back|close]  run the UI tour, or say which step is shown
mem [goto ADDR|left|right|up|down|pgup|pgdn|home|esc|type HEX|click LINE COL]
                         the memory panel, as its keys and clicks work; with
                         nothing after it, the bytes shown
code [up|down|pgup|pgdn|home|enter|line N]  move the code panel's cursor as
                         its keys and clicks do; say where it is
load PATH[@ADDR]         load a program (.asm source is assembled)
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
            // in the monitor, the program's registers are the ones it saved
            let p = inspect::Regs::of(&st.kim);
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
            let r = loader::load_program(&mut st.kim, &path, addr);
            let ok = r.is_ok();
            let note = loaded(st, r, "");
            st.note = Some(note.clone());
            if ok { Ok(note) } else { Err(note) }
        }
        "disasm" => {
            let start = match c.args.first() {
                Some(a) => debug::parse_num(a)? as u16,
                None => code_focus(st),
            };
            let n = match c.args.get(1) {
                Some(v) => debug::parse_num(v)?.min(256) as usize,
                None => 16,
            };
            Ok(disasm_text(st, start, n))
        }
        "asm" => assemble_into(st, c.rest.trim()),
        _ => Err(format!("unknown command {} (try help)", c.name)),
    }
}

/// Instructions shown in the code panel.
const CODE_LINES: usize = 24;

/// Note a load, and keep an assembled program's labels for the
/// disassembler.
fn loaded(st: &mut State, r: Result<loader::Loaded, String>, hint: &str) -> String {
    match r {
        Ok(l) => {
            st.names.set_program(&l.labels);
            st.asm_at = l.start;
            format!("Loaded {} bytes at ${:04X}{hint}", l.bytes, l.start)
        }
        Err(e) => format!("Load failed: {e}"),
    }
}

/// Where the code is "now": the PC, or the monitor's address while the
/// monitor has control.
fn code_focus(st: &State) -> u16 {
    if st.kim.in_monitor() {
        st.kim.point()
    } else {
        st.kim.cpu.pc
    }
}

/// The code panel lists the RAM free for programs: zero page and the
/// stack sit below it.
const CODE_FIRST: u16 = 0x0200;
const CODE_LAST: u16 = 0x03FF;

fn in_code(a: u16) -> bool {
    (CODE_FIRST..=CODE_LAST).contains(&a)
}

fn instr_len(st: &State, a: u16) -> u16 {
    let kim = &st.kim;
    asm6502::disassemble(&mut |x| kim.bus.peek(x), a, &|_| None)
        .bytes
        .len() as u16
}

/// Where each line of the code panel starts: the range disassembled from
/// its first byte. Instructions are 1 to 3 bytes long, so an address can
/// fall inside one; the cursor, the PC and the top line always start a
/// line of their own, dropping the instruction they fall inside.
fn code_starts(st: &State) -> Vec<u16> {
    let mut anchors: Vec<u16> = [st.cursor, Some(code_focus(st)), Some(st.view)]
        .into_iter()
        .flatten()
        .filter(|a| in_code(*a))
        .collect();
    anchors.sort_unstable();
    anchors.dedup();
    let mut anchors = anchors.into_iter().peekable();
    let mut out = Vec::new();
    let mut p = CODE_FIRST as u32;
    while p <= CODE_LAST as u32 {
        let len = instr_len(st, p as u16) as u32;
        while anchors.next_if(|a| *a as u32 <= p).is_some() {}
        if let Some(&a) = anchors.peek()
            && (a as u32) < p + len
        {
            p = a as u32;
            continue;
        }
        out.push(p as u16);
        p += len;
    }
    out
}

/// The line holding `a`: the last one starting at or before it.
fn line_of(starts: &[u16], a: u16) -> usize {
    starts.partition_point(|s| *s <= a).saturating_sub(1)
}

/// The lowest the top line can go: the last screenful.
fn last_top(starts: &[u16]) -> usize {
    starts.len().saturating_sub(CODE_LINES)
}

/// The code panel's top address. Following, the view moves only when the
/// focus leaves the lines shown (the last few don't count), so a loop
/// doesn't make it jump; a PC outside the range leaves it where it is.
fn code_view_start(st: &mut State) -> u16 {
    let starts = code_starts(st);
    let mut top = line_of(&starts, st.view);
    if st.follow {
        let f = code_focus(st);
        if in_code(f) {
            let i = line_of(&starts, f);
            if i < top || i >= top + CODE_LINES - 4 {
                top = i;
            }
        }
    }
    st.view = starts[top.min(last_top(&starts))];
    st.view
}

/// The lines the code panel shows.
fn code_lines(st: &State) -> Vec<asm6502::Line> {
    let starts = code_starts(st);
    let kim = &st.kim;
    starts[line_of(&starts, st.view)..]
        .iter()
        .take(CODE_LINES)
        .map(|&a| asm6502::disassemble(&mut |x| kim.bus.peek(x), a, &|x| st.names.name(x)))
        .collect()
}

fn disasm_lines(st: &State, start: u16, n: usize) -> Vec<asm6502::Line> {
    let kim = &st.kim;
    asm6502::disassemble_range(&mut |a| kim.bus.peek(a), start, n, &|a| st.names.name(a))
}

/// Disassembly with `>` on the line at the PC (or the monitor's address).
fn disasm_text(st: &State, start: u16, n: usize) -> String {
    marked(st, &disasm_lines(st, start, n))
}

fn marked(st: &State, lines: &[asm6502::Line]) -> String {
    let focus = code_focus(st);
    let mut out = String::new();
    for l in lines {
        let mark = if l.addr == focus { '>' } else { ' ' };
        out += &format!("{mark}{}\n", l.format());
    }
    out
}

/// The code panel's lines, coloured, with the cursor's line lit.
fn disasm_markup(st: &State) -> String {
    marked(st, &code_lines(st))
        .lines()
        .map(|l| {
            let addr = l.get(1..5).and_then(|a| u16::from_str_radix(a, 16).ok());
            let picked = addr.is_some() && addr == st.cursor;
            colour::markup(l, l.starts_with('>'), picked)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Something done in the code panel's listing.
#[derive(Clone, Copy, Debug)]
enum CodeAct {
    Up,
    Down,
    PageUp,
    PageDown,
    /// Drop the cursor and follow the PC again.
    Follow,
    /// Edit the instruction under the cursor.
    Edit,
    /// A click on this line, counting from 0 at the top.
    Line(usize),
}

/// Do `a`. For [`CodeAct::Edit`], returns the instruction's text for the
/// line assembler.
fn code_action(st: &mut State, a: CodeAct) -> Option<String> {
    // the keys start from the line at the PC
    if st.cursor.is_none()
        && matches!(
            a,
            CodeAct::Up | CodeAct::Down | CodeAct::PageUp | CodeAct::PageDown
        )
    {
        let start = code_view_start(st);
        let f = code_focus(st);
        let shown = code_lines(st);
        let at = shown.iter().find(|l| l.addr == f).map_or(start, |l| l.addr);
        set_cursor(st, at);
    }
    let page = CODE_LINES as i32 - 1;
    match a {
        CodeAct::Up => move_cursor(st, -1),
        CodeAct::Down => move_cursor(st, 1),
        CodeAct::PageUp => move_cursor(st, -page),
        CodeAct::PageDown => move_cursor(st, page),
        CodeAct::Follow => {
            st.cursor = None;
            st.follow = true;
        }
        CodeAct::Edit => {
            let c = st.cursor?;
            st.asm_at = c;
            return Some(disasm_lines(st, c, 1)[0].text.clone());
        }
        CodeAct::Line(i) => {
            if let Some(l) = code_lines(st).get(i) {
                let a = l.addr;
                set_cursor(st, a);
            }
        }
    }
    None
}

/// Which line a click `y` pixels below the top of the text falls on.
fn line_at(y: f64, height: f64, lines: usize) -> Option<usize> {
    if lines == 0 || y < 0.0 || y >= height {
        return None;
    }
    Some(((y / (height / lines as f64)) as usize).min(lines - 1))
}

/// Move the cursor `by` lines (up if negative), staying in the range.
fn move_cursor(st: &mut State, by: i32) {
    let Some(c) = st.cursor else { return };
    let starts = code_starts(st);
    let i = (line_of(&starts, c) as i64 + by as i64).clamp(0, starts.len() as i64 - 1);
    set_cursor(st, starts[i as usize]);
}

/// Put the cursor on `addr` (kept in the range), stop following the PC,
/// and scroll as little as shows its line.
fn set_cursor(st: &mut State, addr: u16) {
    let addr = addr.clamp(CODE_FIRST, CODE_LAST);
    st.cursor = Some(addr);
    st.follow = false;
    st.asm_at = addr;
    let starts = code_starts(st);
    let i = line_of(&starts, addr);
    let mut top = line_of(&starts, st.view);
    if i < top {
        top = i;
    } else if i >= top + CODE_LINES {
        top = i + 1 - CODE_LINES;
    }
    st.view = starts[top.min(last_top(&starts))];
}

/// The line assembler: `[ADDR:] INSTRUCTION`. Stores the bytes and
/// returns the disassembled result.
fn assemble_into(st: &mut State, text: &str) -> Result<String, String> {
    let mut text = text;
    if let Some((a, rest)) = text.split_once(':')
        && let Ok(addr) = u16::from_str_radix(a.trim().trim_start_matches('$'), 16)
    {
        st.asm_at = addr;
        text = rest.trim();
    }
    if text.is_empty() {
        return Ok(format!("next address {:04X}", st.asm_at));
    }
    let at = st.asm_at;
    let bytes = asm6502::assemble_line(text, at, &|n| st.names.lookup(n)).map_err(|e| {
        // Addresses on the KIM are hex, but the assembler reads 302 as decimal.
        let bare_number = text
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '$')
            .any(|w| w.len() > 1 && w.chars().all(|c| c.is_ascii_digit()));
        if bare_number && !e.starts_with("unknown") {
            format!("{e} (numbers without $ are decimal)")
        } else {
            e
        }
    })?;
    for (i, b) in bytes.iter().enumerate() {
        st.kim.bus.poke(at.wrapping_add(i as u16), *b);
    }
    st.asm_at = at.wrapping_add(bytes.len() as u16);
    let line = asm6502::Line {
        addr: at,
        bytes,
        text: asm6502::disassemble(&mut |a| st.kim.bus.peek(a), at, &|a| st.names.name(a)).text,
    };
    Ok(line.format())
}

/// `kim1 --assemble SRC [OUT]`
fn cli_assemble(src: &std::path::Path, out: Option<&std::path::Path>) -> Result<(), String> {
    let text = std::fs::read_to_string(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let a = asm6502::assemble(&text, &symbols::lookup).map_err(|errs| {
        errs.iter()
            .map(|e| format!("{}: {e}", src.display()))
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let tty = colour::terminal();
    for l in a.listing.lines() {
        match tty {
            true => println!("{}", colour::ansi_line(l, colour::LISTING_SRC)),
            false => println!("{l}"),
        }
    }
    if !a.symbols.is_empty() {
        println!("\nSymbols:");
        for (n, v) in &a.symbols {
            let (n, v) = (format!("{n:<12}"), format!("{v:04X}"));
            match tty {
                true => println!(
                    "  {} {}",
                    colour::ansi_piece(Tok::Label, &n),
                    colour::ansi_piece(Tok::Address, &v)
                ),
                false => println!("  {n} {v}"),
            }
        }
    }
    println!(
        "\n{} bytes{}",
        a.bytes(),
        a.start
            .map(|s| format!(", start {s:04X}"))
            .unwrap_or_default()
    );
    if let Some(out) = out {
        let ext = out
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let data = match ext.as_str() {
            "hex" | "ihx" => loader::write_intel_hex(&a.chunks),
            "ptp" | "pap" => loader::write_paper_tape(&a.chunks),
            _ => return Err(format!("{}: write .ptp or .hex", out.display())),
        };
        std::fs::write(out, data).map_err(|e| format!("{}: {e}", out.display()))?;
        println!("wrote {}", out.display());
    }
    Ok(())
}

/// `kim1 --disassemble FILE[@ADDR]`
fn cli_disassemble(arg: &str) -> Result<(), String> {
    let (path, addr) = loader::split_address(arg);
    let (parts, _, labels) = loader::read_program(&path, addr)?;
    // paper tape and Intel HEX split code into short records: join the
    // ones that follow on
    let mut records: Vec<(u16, Vec<u8>)> = Vec::new();
    for (a, d) in parts {
        match records.last_mut() {
            Some((b, prev)) if b.wrapping_add(prev.len() as u16) == a => prev.extend(d),
            _ => records.push((a, d)),
        }
    }
    let mut mem = vec![0u8; 0x10000];
    for (a, d) in &records {
        for (i, b) in d.iter().enumerate() {
            mem[a.wrapping_add(i as u16) as usize] = *b;
        }
    }
    let mut names = symbols::Names::default();
    names.set_program(&labels);
    let tty = colour::terminal();
    // the source starts at column `src`
    let say = |line: &str, src: usize| match tty {
        true => println!("{}", colour::ansi_line(line, src)),
        false => println!("{line}"),
    };
    for (a, d) in &records {
        let end = *a as u32 + d.len() as u32;
        say(&format!("; {:04X}-{:04X}", a, end - 1), 0);
        let mut pc = *a as u32;
        while pc < end {
            if let Some(n) = labels.iter().find(|(_, v)| **v as u32 == pc).map(|l| l.0) {
                say(&format!("{n}:"), 0);
            }
            let l = asm6502::disassemble(&mut |x| mem[x as usize], pc as u16, &|x| names.name(x));
            say(&l.format(), colour::LISTING_SRC);
            pc += l.bytes.len() as u32;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            kim: Kim::new(None, false),
            rom: None,
            rom_src: None,
            expand: false,
            frame: [[0.0; 7]; 6],
            last: None,
            turbo: false,
            held: HashSet::new(),
            note: None,
            key_queue: VecDeque::new(),
            next_key: 0,
            names: symbols::Names::default(),
            follow: true,
            view: CODE_FIRST,
            asm_at: 0x0200,
            cursor: None,
            regs: inspect::RegTrack::default(),
            mem: inspect::MemView::default(),
            mem_note: None,
        }
    }

    #[test]
    fn line_assembler() {
        let mut st = state();
        assert_eq!(
            assemble_into(&mut st, "300: LDX #5").unwrap(),
            "0300  A2 05     LDX #$05"
        );
        assert_eq!(
            assemble_into(&mut st, "dex").unwrap(),
            "0302  CA        DEX"
        );
        let e = assemble_into(&mut st, "BNE 302").unwrap_err();
        assert!(e.ends_with("(numbers without $ are decimal)"), "{e}");
        assert_eq!(
            assemble_into(&mut st, "BNE $302").unwrap(),
            "0303  D0 FD     BNE $0302"
        );
        assert_eq!(
            assemble_into(&mut st, "JMP START").unwrap(),
            "0305  4C 4F 1C  JMP START"
        );
        assert_eq!(st.kim.bus.peek(0x303), 0xD0);
        assert_eq!(st.asm_at, 0x308);
    }

    fn counter() -> State {
        let mut st = state();
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/counter.asm");
        let r = loader::load_program(&mut st.kim, &p, None);
        loaded(&mut st, r, "");
        code_view_start(&mut st);
        st
    }

    #[test]
    fn clicking_and_moving_the_cursor() {
        let mut st = counter();
        // counter: 0200 CLD, 0201 LDA #0, 0203 STA, 0205 STA, 0207 STA, 0209 LDA #
        code_action(&mut st, CodeAct::Line(2));
        assert_eq!(st.cursor, Some(0x0203));
        assert!(!st.follow);
        assert_eq!(st.asm_at, 0x0203);
        code_action(&mut st, CodeAct::Down);
        code_action(&mut st, CodeAct::Down);
        assert_eq!(st.cursor, Some(0x0207));
        for want in [0x0205, 0x0203, 0x0201, 0x0200] {
            code_action(&mut st, CodeAct::Up);
            assert_eq!(st.cursor, Some(want));
        }
        assert_eq!(st.view, 0x0200);
        // 0200 is as far up as it goes
        code_action(&mut st, CodeAct::Up);
        code_action(&mut st, CodeAct::PageUp);
        assert_eq!(st.cursor, Some(0x0200));
        assert_eq!(st.view, 0x0200);
        // the picked line is lit
        let m = disasm_markup(&st);
        assert!(m.lines().next().unwrap().contains("#2f4a6e"), "{m}");
        // a page down and back
        code_action(&mut st, CodeAct::Line(0));
        assert_eq!(st.cursor, Some(0x0200));
        code_action(&mut st, CodeAct::PageDown);
        let down = st.cursor.unwrap();
        assert!(down > 0x0228, "{down:04X}");
        let shown = code_lines(&st);
        assert!(shown.iter().any(|l| l.addr == down));
        assert_eq!(
            shown.last().unwrap().addr,
            down,
            "a page down shows the cursor at the bottom"
        );
        code_action(&mut st, CodeAct::PageUp);
        assert_eq!(st.cursor, Some(0x0200));
        // Enter: the instruction, ready for the line assembler
        assert_eq!(st.view, 0x0200);
        code_action(&mut st, CodeAct::Line(1));
        assert_eq!(
            code_action(&mut st, CodeAct::Edit).as_deref(),
            Some("LDA #$00")
        );
        assert_eq!(st.asm_at, 0x0201);
        assemble_into(&mut st, "LDA #$05").unwrap();
        assert_eq!(st.kim.bus.peek(0x0202), 0x05);
        // Home: back to following
        code_action(&mut st, CodeAct::Follow);
        assert!(st.follow && st.cursor.is_none());
    }

    #[test]
    fn the_listing_stays_in_0200_to_03ff() {
        let mut st = counter();
        // all the way down
        for _ in 0..40 {
            code_action(&mut st, CodeAct::PageDown);
        }
        let c = st.cursor.unwrap();
        assert!(c <= CODE_LAST && c > CODE_LAST - 3, "{c:04X}");
        let shown = code_lines(&st);
        assert_eq!(shown.len(), CODE_LINES, "a full screen at the bottom");
        assert_eq!(shown.last().unwrap().addr, c);
        assert!(shown.iter().all(|l| in_code(l.addr)));
        code_action(&mut st, CodeAct::Down);
        assert_eq!(st.cursor, Some(c));
        // all the way up again
        for _ in 0..40 {
            code_action(&mut st, CodeAct::PageUp);
        }
        assert_eq!((st.cursor, st.view), (Some(0x0200), 0x0200));
        // addresses outside are pulled in
        set_cursor(&mut st, 0x01F8);
        assert_eq!((st.cursor, st.view), (Some(0x0200), 0x0200));
        set_cursor(&mut st, 0x1C00);
        assert_eq!(st.cursor, Some(CODE_LAST));
        // following an address outside the range leaves the view alone (in
        // the monitor, the focus is the monitor's address)
        code_action(&mut st, CodeAct::Follow);
        st.view = 0x0300;
        st.kim.set_point(0x1C00);
        assert_eq!(code_view_start(&mut st), 0x0300);
    }

    #[test]
    fn a_cursor_inside_an_instruction_starts_a_line() {
        let mut st = counter();
        // 0201 is LDA #$00: 0202 is its operand
        set_cursor(&mut st, 0x0202);
        let shown = code_lines(&st);
        let addrs: Vec<u16> = shown.iter().take(3).map(|l| l.addr).collect();
        assert_eq!(addrs, vec![0x0200, 0x0202, 0x0203]);
        code_action(&mut st, CodeAct::Up);
        assert_eq!(st.cursor, Some(0x0200));
    }

    #[test]
    fn keys_start_from_the_pc() {
        let mut st = counter();
        code_action(&mut st, CodeAct::Down);
        assert_eq!(st.cursor, Some(0x0201));
    }

    #[test]
    fn going_up_through_code_not_shown() {
        let mut st = counter();
        // jump the view away, then put the cursor on 0216 (LDA INH)
        st.view = 0x0300;
        set_cursor(&mut st, 0x0216);
        assert_eq!(st.view, 0x0216);
        for want in [0x0215, 0x0214, 0x0212, 0x0210, 0x020D, 0x020B, 0x0209] {
            code_action(&mut st, CodeAct::Up);
            assert_eq!(st.cursor, Some(want));
        }
    }

    #[test]
    fn every_key_has_a_tooltip() {
        let mut keys: Vec<Key> = (0..16).map(Key::Pad).collect();
        keys.extend([
            Key::Pad(KEY_GO),
            Key::Pad(KEY_AD),
            Key::Pad(KEY_DA),
            Key::Pad(KEY_PC),
            Key::Pad(KEY_PLUS),
            Key::Stop,
            Key::Reset,
        ]);
        for k in keys {
            let t = key_tip(k);
            let (_, plain, _) = gtk::pango::parse_markup(&t, '\0').expect(&t);
            assert!(plain.contains("\nKeyboard: "), "{plain}");
            // the shortcuts named really press this key
            let shortcut = plain.rsplit("Keyboard: ").next().unwrap();
            let first = shortcut.split([',', ' ']).next().unwrap();
            let keyval = match first {
                "Enter" => gdk::Key::Return,
                "Esc" => gdk::Key::Escape,
                "Space" => gdk::Key::space,
                "F1" => gdk::Key::F1,
                "F2" => gdk::Key::F2,
                "F3" => gdk::Key::F3,
                "R" => gdk::Key::R,
                c => gdk::Key::from_name(c.to_lowercase()).expect(c),
            };
            assert_eq!(map_key(keyval), Some(k), "{plain}");
        }
        assert!(key_tip(Key::Pad(0xB)).starts_with("<b>Hex key B</b>"));
    }

    #[test]
    fn clicks_find_their_line() {
        assert_eq!(line_at(-1.0, 240.0, 24), None);
        assert_eq!(line_at(0.0, 240.0, 24), Some(0));
        assert_eq!(line_at(25.0, 240.0, 24), Some(2));
        assert_eq!(line_at(239.9, 240.0, 24), Some(23));
        assert_eq!(line_at(240.0, 240.0, 24), None);
        assert_eq!(line_at(5.0, 240.0, 0), None);
    }

    #[test]
    fn code_view_follows_without_jumping() {
        let mut st = state();
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/counter.asm");
        let r = loader::load_program(&mut st.kim, &p, None);
        loaded(&mut st, r, "");
        // in the monitor, the view follows its address
        assert_eq!(code_view_start(&mut st), 0x0200);
        assert!(disasm_text(&st, 0x0200, 1).starts_with(">0200"));
        st.kim.key_down(Key::Pad(KEY_GO));
        st.kim.key_up(Key::Pad(KEY_GO));
        for _ in 0..50 {
            st.kim.run(10_007);
            // the loop at 0209-022B stays inside the first lines shown
            assert_eq!(code_view_start(&mut st), 0x0200, "PC {:04X}", st.kim.cpu.pc);
        }
        assert!(disasm_text(&st, 0x0212, 1).contains("BNE show"));
    }
}
