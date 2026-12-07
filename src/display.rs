//! Display adapters, input events, and navigation state for both interfaces.
//!
//! Native callbacks enqueue events rather than mutating capture state. AppKit
//! copies rendered strings before dispatching them to its main thread.

#[cfg(target_os = "macos")]
use std::ffi::CString;
use std::{
    io::{self, IsTerminal, Read, Write},
    sync::OnceLock,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Clone, Copy)]
/// Normalized input from AppKit or the terminal reader.
pub enum Event {
    Key(u8),
    Size(usize, usize),
}
static INPUT: OnceLock<UnboundedSender<Event>> = OnceLock::new();
pub const HELP: &str = include_str!("../HELP.txt");

// These static NUL-terminated strings remain valid for every AppKit call.
#[unsafe(no_mangle)]
pub extern "C" fn meter_help() -> *const libc::c_char {
    concat!(include_str!("../HELP.txt"), "\0").as_ptr().cast()
}
#[unsafe(no_mangle)]
pub extern "C" fn meter_licenses() -> *const libc::c_char {
    concat!(include_str!("../THIRD_PARTY_LICENSES.txt"), "\0")
        .as_ptr()
        .cast()
}
/// Initialize the process-wide input channel once, before starting either UI.
pub fn input() -> UnboundedReceiver<Event> {
    let (tx, rx) = unbounded_channel();
    INPUT.set(tx).ok();
    rx
}
fn send(e: Event) {
    if let Some(tx) = INPUT.get() {
        let _ = tx.send(e);
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn meter_key(c: i32) {
    send(Event::Key(c as u8));
}
#[unsafe(no_mangle)]
pub extern "C" fn meter_size(rows: i32, cols: i32) {
    send(Event::Size(rows.max(6) as usize, cols.max(30) as usize));
}
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn meter_window();
    fn meter_frame(
        text: *const libc::c_char,
        rows: usize,
        cursor: usize,
        pages: usize,
        detail: bool,
    );
}
#[cfg(target_os = "macos")]
pub fn window() {
    // SAFETY: called once on the main thread; AppKit runs until application exit.
    unsafe { meter_window() }
}
pub fn present(gui: bool, s: &str) {
    present_table(gui, s, 0, 0, 0, false);
}
pub fn present_table(gui: bool, s: &str, rows: usize, cursor: usize, pages: usize, detail: bool) {
    #[cfg(target_os = "macos")]
    if gui {
        let text = CString::new(s.replace('\0', "")).unwrap();
        // SAFETY: meter_frame copies the NUL-terminated string before returning.
        unsafe { meter_frame(text.as_ptr(), rows, cursor, pages, detail) };
        return;
    }
    let _ = (gui, rows, cursor, pages, detail);
    let mut out = io::stdout().lock();
    if out.is_terminal() {
        let _ = write!(out, "\x1b[H\x1b[J");
    }
    if out.is_terminal() {
        for (index, line) in s.lines().enumerate() {
            if index == 0 || line.contains("Process (MiB)") || line.contains("Remote IP (MiB)") {
                let _ = writeln!(out, "\x1b[1m{line}\x1b[0m");
            } else if line.starts_with("Page ") {
                let _ = writeln!(out, "\x1b[3m{line}\x1b[0m");
            } else {
                let _ = writeln!(out, "{line}");
            }
        }
    } else {
        let _ = writeln!(out, "{s}");
    }
    let _ = out.flush();
}

/// Restore terminal settings when the input session ends, including on errors.
pub struct Keys(Option<libc::termios>);
impl Keys {
    pub fn start() -> Self {
        if !io::stdin().is_terminal() {
            return Self(None);
        }
        // SAFETY: termios is a C structure with no invalid zero bit patterns;
        // tcgetattr initializes it before we inspect or change its fields.
        let mut t = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut t) } != 0 {
            return Self(None);
        }
        let saved = t;
        t.c_lflag &= !(libc::ICANON | libc::ECHO);
        t.c_cc[libc::VMIN] = 1;
        t.c_cc[libc::VTIME] = 0;
        // SAFETY: t was initialized by tcgetattr and remains live for the call.
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &t) } != 0 {
            return Self(None);
        }
        std::thread::spawn(|| {
            let Ok(mut stdin) = std::fs::File::open("/dev/tty") else {
                return;
            };
            let mut byte = [0];
            while stdin.read_exact(&mut byte).is_ok() {
                let mut c = byte[0];
                if c == 27 {
                    c = b'b';
                    let mut p = libc::pollfd {
                        fd: 0,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // Use unbuffered reads for the escape sequence as well.
                    // SAFETY: p is one initialized pollfd, matching the count.
                    if unsafe { libc::poll(&mut p, 1, 45) } > 0
                        && stdin.read_exact(&mut byte).is_ok()
                        && byte[0] == b'['
                        && stdin.read_exact(&mut byte).is_ok()
                    {
                        c = match byte[0] {
                            b'A' => b'k',
                            b'B' => b'j',
                            _ => 0,
                        };
                    }
                }
                send(Event::Key(c));
            }
        });
        Self(Some(saved))
    }
}
impl Drop for Keys {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            // SAFETY: t is the saved termios value read from this terminal.
            unsafe { libc::tcsetattr(0, libc::TCSANOW, t) };
        }
    }
}
pub fn tty_size() -> (usize, usize) {
    // SAFETY: winsize is a plain C structure; ioctl receives a writable buffer.
    let mut sz: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut sz) } == 0 && sz.ws_row > 0 && sz.ws_col > 0 {
        (sz.ws_row as usize, sz.ws_col as usize)
    } else {
        (24, 80)
    }
}

#[derive(Default)]
/// Keep selection stable while browsing; page-one wrap resumes live ranking.
pub struct Browser {
    pub help: bool,
    pub process: Option<String>,
    pub keys: Vec<String>,
    pub cursor: usize,
    pub frozen: bool,
    parent: Option<(Vec<String>, usize)>,
}
impl Browser {
    pub fn update(&mut self, ranked: Vec<String>) {
        if !self.frozen {
            self.keys = ranked;
        } else {
            // Some pending endpoints may disappear when their direction becomes known.
            let current: std::collections::HashSet<_> = ranked.iter().collect();
            self.keys.retain(|k| current.contains(k));
            if self.keys.is_empty() {
                self.frozen = false;
                self.keys = ranked;
            }
        }
        self.cursor = self.cursor.min(self.keys.len().saturating_sub(1));
    }
    pub fn key(&mut self, key: u8, limit: usize) {
        if key == b'?' {
            self.help = !self.help;
            return;
        }
        if self.help {
            if key == b'b' || key == 127 {
                self.help = false;
            }
            return;
        }
        let n = self.keys.len();
        match key {
            b' ' if n > 0 => {
                let next = (self.cursor / limit + 1) * limit;
                self.cursor = if next < n { next } else { 0 };
                self.frozen = self.cursor != 0;
            }
            b'j' if n > 0 => {
                self.frozen = true;
                self.cursor = (self.cursor + 1).min(n - 1);
            }
            b'k' if n > 0 => {
                self.frozen = true;
                self.cursor = self.cursor.saturating_sub(1);
            }
            b'\n' | b'\r' if self.process.is_none() && n > 0 => {
                self.process = Some(self.keys[self.cursor].clone());
                self.parent = Some((std::mem::take(&mut self.keys), self.cursor));
                self.cursor = 0;
                self.frozen = false;
            }
            b'b' | 127 if self.process.is_some() => {
                self.process = None;
                if let Some((keys, idx)) = self.parent.take() {
                    self.keys = keys;
                    self.cursor = idx;
                    self.frozen = true;
                }
            }
            _ => {}
        }
    }
}
