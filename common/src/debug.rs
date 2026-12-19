//! A line-based TCP control port for debugging and scripting.
//!
//! Start a machine with `--debug PORT`, then talk to it with `nc
//! localhost PORT` or a script. Each request is one line: a command and
//! its arguments separated by spaces. Each reply is zero or more lines of
//! output followed by a final line, `ok` or `error: <reason>`.
//!
//! The port only listens on 127.0.0.1. Commands run on the GTK main loop
//! between frames, so they see and change the same state as the window.

use gtk::prelude::*;
use gtk::{gdk, glib};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

/// Commands every machine understands, handled here.
pub const COMMON_HELP: &str = "\
help                     this list
ping                     reply ok
sleep MS                 wait (on this connection only)
screenshot PATH [WINDOW] save a window as PNG (WINDOW: see below)
quit                     close the emulator";

struct Request {
    line: String,
    reply: mpsc::Sender<String>,
}

/// What a machine's command handler gets: the command word (lower case),
/// its arguments, and the raw text after the command word.
pub struct Command<'a> {
    pub name: String,
    pub args: Vec<&'a str>,
    pub rest: &'a str,
}

impl Command<'_> {
    pub fn arg(&self, i: usize) -> Result<&str, String> {
        self.args
            .get(i)
            .copied()
            .ok_or_else(|| format!("{} needs more arguments (see help)", self.name))
    }

    pub fn num(&self, i: usize) -> Result<u32, String> {
        parse_num(self.arg(i)?)
    }

    pub fn on_off(&self, i: usize) -> Result<bool, String> {
        match self.arg(i)?.to_ascii_lowercase().as_str() {
            "on" | "1" | "true" | "up" => Ok(true),
            "off" | "0" | "false" | "down" => Ok(false),
            a => Err(format!("expected on or off, got {a}")),
        }
    }
}

/// The result of a machine command: its output (possibly empty) or an
/// error message.
pub type Reply = Result<String, String>;

/// Hex by default (`1F`, `$1F`, `1Fh`, `0x1F`); `#31` is decimal.
pub fn parse_num(s: &str) -> Result<u32, String> {
    let t = s.trim();
    let r = if let Some(d) = t.strip_prefix('#') {
        d.parse::<u32>().ok()
    } else {
        let h = t
            .strip_prefix("0x")
            .or_else(|| t.strip_prefix("0X"))
            .or_else(|| t.strip_prefix('$'))
            .or_else(|| t.strip_suffix(['h', 'H']))
            .unwrap_or(t);
        u32::from_str_radix(h, 16).ok()
    };
    r.ok_or_else(|| format!("not a number: {s}"))
}

/// Turn `\r`, `\n`, `\t`, `\e`, `\\` and `\xHH` into bytes.
pub fn unescape(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut it = s.bytes();
    while let Some(b) = it.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match it.next() {
            Some(b'r') => out.push(b'\r'),
            Some(b'n') => out.push(b'\n'),
            Some(b't') => out.push(b'\t'),
            Some(b'e') => out.push(0x1B),
            Some(b'\\') => out.push(b'\\'),
            Some(b'x') => {
                let h: Vec<u8> = it.by_ref().take(2).collect();
                let h = std::str::from_utf8(&h).unwrap_or("");
                out.push(u8::from_str_radix(h, 16).map_err(|_| format!("bad escape \\x{h}"))?);
            }
            Some(c) => return Err(format!("unknown escape \\{}", c as char)),
            None => out.push(b'\\'),
        }
    }
    Ok(out)
}

/// A hex dump, 16 bytes a line.
pub fn hex_dump(start: u32, bytes: &[u8]) -> String {
    let mut s = String::new();
    for (i, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
        let text: String = chunk
            .iter()
            .map(|&b| {
                if (0x20..0x7F).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        s += &format!(
            "{:04X}: {:<47}  {text}\n",
            start as usize + i * 16,
            hex.join(" ")
        );
    }
    s
}

/// Best guess at what a seven-segment digit shows (segments a-g in bits
/// 0-6, decimal point in bit 7, which becomes a trailing `.`).
pub fn seg_char(bits: u8) -> String {
    const GLYPHS: [(u8, char); 30] = [
        (0x00, ' '),
        (0x3F, '0'),
        (0x06, '1'),
        (0x5B, '2'),
        (0x4F, '3'),
        (0x66, '4'),
        (0x6D, '5'),
        (0x7D, '6'),
        (0x07, '7'),
        (0x7F, '8'),
        (0x6F, '9'),
        (0x77, 'A'),
        (0x7C, 'b'),
        (0x39, 'C'),
        (0x5E, 'd'),
        (0x79, 'E'),
        (0x71, 'F'),
        (0x40, '-'),
        (0x73, 'P'),
        (0x76, 'H'),
        (0x38, 'L'),
        (0x50, 'r'),
        (0x5C, 'o'),
        (0x1C, 'u'),
        (0x3E, 'U'),
        (0x08, '_'),
        (0x74, 'h'),
        (0x58, 'c'),
        (0x7B, 'e'),
        (0x6E, 'y'),
    ];
    let c = GLYPHS
        .iter()
        .find(|(b, _)| *b == bits & 0x7F)
        .map(|g| g.1)
        .unwrap_or('?');
    if bits & 0x80 != 0 {
        format!("{c}.")
    } else {
        c.to_string()
    }
}

/// Look for `--debug PORT` in a machine's arguments.
pub fn port_arg(flag: &str, value: Option<String>) -> Result<u16, String> {
    value
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| format!("{flag} needs a port number"))
}

/// Listen on 127.0.0.1:`port` and run each request through `handle` on
/// the GTK main loop. `windows` names the windows `screenshot` can save;
/// the first is the default. `help` lists the machine's own commands.
pub fn serve<F>(
    port: u16,
    windows: Vec<(&'static str, gtk::Window)>,
    help: &'static str,
    mut handle: F,
) -> std::io::Result<()>
where
    F: FnMut(&Command) -> Reply + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    eprintln!("debug port listening on 127.0.0.1:{port}");
    let (tx, rx) = mpsc::channel::<Request>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || connection(stream, tx));
        }
    });
    let names: Vec<&str> = windows.iter().map(|w| w.0).collect();
    let help = format!("{COMMON_HELP}\n  windows: {}\n{help}", names.join(", "));
    glib::timeout_add_local(Duration::from_millis(5), move || {
        while let Ok(req) = rx.try_recv() {
            let reply = run(&req.line, &windows, &help, &mut handle);
            let text = match reply {
                Ok(out) if out.is_empty() || out.ends_with('\n') => format!("{out}ok\n"),
                Ok(out) => format!("{out}\nok\n"),
                Err(e) => format!("error: {e}\n"),
            };
            req.reply.send(text).ok();
        }
        glib::ControlFlow::Continue
    });
    Ok(())
}

fn run<F>(line: &str, windows: &[(&str, gtk::Window)], help: &str, handle: &mut F) -> Reply
where
    F: FnMut(&Command) -> Reply,
{
    let line = line.trim_start();
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let cmd = Command {
        name: word.to_ascii_lowercase(),
        args: rest.split_whitespace().collect(),
        rest,
    };
    match cmd.name.as_str() {
        "help" => Ok(help.to_string()),
        "ping" => Ok(String::new()),
        "quit" => {
            for (_, w) in windows {
                w.close();
            }
            Ok(String::new())
        }
        "screenshot" => {
            let path = cmd.arg(0)?;
            let win = match cmd.args.get(1) {
                None => &windows[0].1,
                Some(n) => {
                    &windows
                        .iter()
                        .find(|w| w.0.eq_ignore_ascii_case(n))
                        .ok_or_else(|| format!("no window named {n}"))?
                        .1
                }
            };
            screenshot(win, path)
        }
        _ => handle(&cmd),
    }
}

/// Render a window (at the screen's scale) to a PNG file.
pub fn screenshot(win: &gtk::Window, path: &str) -> Reply {
    if !win.is_visible() {
        return Err("that window is hidden".into());
    }
    let (w, h) = (win.width(), win.height());
    let paintable = gtk::WidgetPaintable::new(Some(win));
    let snap = gtk::Snapshot::new();
    let scale = win.scale_factor() as f32;
    snap.scale(scale, scale);
    gdk::prelude::PaintableExt::snapshot(&paintable, &snap, w as f64, h as f64);
    let node = snap.to_node().ok_or("nothing to draw")?;
    let renderer = win.renderer().ok_or("window has no renderer")?;
    let texture = renderer.render_texture(&node, None);
    texture
        .save_to_png(path)
        .map_err(|e| format!("can't write {path}: {e}"))?;
    Ok(format!(
        "saved {}x{} to {path}",
        texture.width(),
        texture.height()
    ))
}

fn connection(stream: TcpStream, tx: mpsc::Sender<Request>) {
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let reply = match line.split_whitespace().collect::<Vec<_>>()[..] {
            ["sleep", ms] => match ms.parse::<u64>() {
                Ok(ms) => {
                    std::thread::sleep(Duration::from_millis(ms.min(60_000)));
                    "ok\n".to_string()
                }
                Err(_) => "error: sleep needs milliseconds\n".to_string(),
            },
            _ => {
                let (rtx, rrx) = mpsc::channel();
                if tx
                    .send(Request {
                        line: line.to_string(),
                        reply: rtx,
                    })
                    .is_err()
                {
                    break;
                }
                match rrx.recv() {
                    Ok(r) => r,
                    Err(_) => break,
                }
            }
        };
        if out.write_all(reply.as_bytes()).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(parse_num("1F"), Ok(0x1F));
        assert_eq!(parse_num("$2000"), Ok(0x2000));
        assert_eq!(parse_num("0x10"), Ok(16));
        assert_eq!(parse_num("FFh"), Ok(255));
        assert_eq!(parse_num("#31"), Ok(31));
        assert!(parse_num("xyz").is_err());
    }

    #[test]
    fn escapes() {
        assert_eq!(unescape(r"hi\r\n\x41\\").unwrap(), b"hi\r\nA\\");
        assert!(unescape(r"\q").is_err());
    }

    #[test]
    fn digits_and_dump() {
        assert_eq!(seg_char(0x5B), "2");
        assert_eq!(seg_char(0xF7), "A.");
        assert_eq!(seg_char(0x01), "?");
        assert!(hex_dump(0x2000, b"AB\x00").starts_with("2000: 41 42 00"));
    }
}
