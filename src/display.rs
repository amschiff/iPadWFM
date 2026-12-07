use super::*;
#[cfg(target_os = "macos")]
use std::ffi::CString;
use std::{io::Read, sync::OnceLock};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Clone, Copy)]
pub enum Event {
    Key(u8),
    Size(usize, usize),
}
static INPUT: OnceLock<UnboundedSender<Event>> = OnceLock::new();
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
    unsafe { meter_window() }
}
pub fn present(gui: bool, s: &str) {
    present_table(gui, s, 0, 0, 0, false);
}
pub fn present_table(gui: bool, s: &str, rows: usize, cursor: usize, pages: usize, detail: bool) {
    #[cfg(target_os = "macos")]
    if gui {
        let text = CString::new(s.replace('\0', "")).unwrap();
        unsafe { meter_frame(text.as_ptr(), rows, cursor, pages, detail) };
        return;
    }
    let _ = (gui, rows, cursor, pages, detail);
    let mut out = io::stdout().lock();
    if out.is_terminal() {
        let _ = write!(out, "\x1b[H\x1b[J");
    }
    let _ = writeln!(out, "{s}");
    let _ = out.flush();
}

pub struct Keys(Option<libc::termios>);
impl Keys {
    pub fn start() -> Self {
        if !io::stdin().is_terminal() {
            return Self(None);
        }
        let mut t = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(0, &mut t) } != 0 {
            return Self(None);
        }
        let saved = t;
        t.c_lflag &= !(libc::ICANON | libc::ECHO);
        t.c_cc[libc::VMIN] = 1;
        t.c_cc[libc::VTIME] = 0;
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
            unsafe { libc::tcsetattr(0, libc::TCSANOW, t) };
        }
    }
}
pub fn tty_size() -> (usize, usize) {
    let mut sz: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut sz) } == 0 && sz.ws_row > 0 && sz.ws_col > 0 {
        (sz.ws_row as usize, sz.ws_col as usize)
    } else {
        (24, 80)
    }
}

#[derive(Default)]
pub struct Browser {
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
