//! The local terminal: raw mode, keyboard bytes, size, prompts and status
//! colours. Windows console specifics live here only.

use std::io::{IsTerminal, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use divider_client::{Prompt, Prompter};
use tokio::sync::{Mutex, mpsc};
use zeroize::Zeroize;

/// Keyboard bytes from a reader thread, shared by the attach loop and
/// prompts (a prompt takes the lock while it reads a line). The thread
/// starts on the first read, so a command that never prompts leaves the
/// terminal to programs it runs (`$EDITOR`, spec 020).
#[derive(Clone)]
pub struct Input(Arc<Mutex<Option<mpsc::UnboundedReceiver<Vec<u8>>>>>);

impl Input {
    pub fn start() -> Input {
        Input(Arc::new(Mutex::new(None)))
    }

    fn reader() -> mpsc::UnboundedReceiver<Vec<u8>> {
        let (tx, rx) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let mut stdin = std::io::stdin();
            // std's Windows console reader strips a trailing Ctrl+Z (0x1A)
            // and reports a lone one as a 0-byte read: on a console that is
            // a key press, not end of input.
            let console_ctrl_z = cfg!(windows) && stdin.is_terminal();
            let mut buf = [0u8; 4096];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) if console_ctrl_z => {
                        if tx.send(vec![0x1a]).is_err() {
                            return;
                        }
                    }
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        rx
    }

    /// The next chunk of input; `None` at end of input.
    pub async fn recv(&self) -> Option<Vec<u8>> {
        self.0
            .lock()
            .await
            .get_or_insert_with(Self::reader)
            .recv()
            .await
    }
}

static RAW_USERS: AtomicUsize = AtomicUsize::new(0);

/// Raw mode while alive (nested guards are fine); a no-op without a tty.
pub struct RawMode {
    active: bool,
}

impl RawMode {
    pub fn enable() -> RawMode {
        if !std::io::stdin().is_terminal() {
            return RawMode { active: false };
        }
        if RAW_USERS.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = crossterm::terminal::enable_raw_mode();
            #[cfg(windows)]
            windows_vt(true);
        }
        RawMode { active: true }
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if self.active && RAW_USERS.fetch_sub(1, Ordering::SeqCst) == 1 {
            #[cfg(windows)]
            windows_vt(false);
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }
}

/// Keys as VT sequences on stdin, VT sequences honoured on stdout, and
/// UTF-8 code pages both ways, so bytes pass through unchanged as on Unix
/// terminals. The previous code pages come back on drop.
#[cfg(windows)]
fn windows_vt(on: bool) {
    use std::sync::atomic::AtomicU32;
    use windows_sys::Win32::System::Console::{
        GetConsoleCP, GetConsoleOutputCP, SetConsoleCP, SetConsoleOutputCP,
    };
    const CP_UTF8: u32 = 65001;
    static SAVED: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    unsafe {
        if on {
            SAVED[0].store(GetConsoleCP(), Ordering::SeqCst);
            SAVED[1].store(GetConsoleOutputCP(), Ordering::SeqCst);
            SetConsoleCP(CP_UTF8);
            SetConsoleOutputCP(CP_UTF8);
        } else {
            let (input, output) = (
                SAVED[0].load(Ordering::SeqCst),
                SAVED[1].load(Ordering::SeqCst),
            );
            if input != 0 {
                SetConsoleCP(input);
            }
            if output != 0 {
                SetConsoleOutputCP(output);
            }
        }
    }
    use crossterm_winapi::{ConsoleMode, Handle};
    const ENABLE_VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    let set = |handle: std::io::Result<Handle>, flag: u32| {
        if let Ok(h) = handle {
            let mode = ConsoleMode::from(h);
            if let Ok(m) = mode.mode() {
                let _ = mode.set_mode(if on { m | flag } else { m & !flag });
            }
        }
    };
    set(Handle::current_in_handle(), ENABLE_VIRTUAL_TERMINAL_INPUT);
    if on {
        set(
            Handle::current_out_handle(),
            ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        );
    }
}

/// The local terminal size, 80x24 when unknown.
pub fn size() -> (u16, u16) {
    match crossterm::terminal::size() {
        Ok((c, r)) if c > 0 && r > 0 => (c, r),
        _ => (80, 24),
    }
}

/// Writes to stdout and flushes (attach output must not wait in a buffer).
pub fn write_out(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.flush();
    // std refuses non-UTF-8 bytes on a Windows console (programs may split
    // a character across reads, or not print UTF-8 at all): write the raw
    // bytes to the handle; the console decodes them (UTF-8 code page).
    #[cfg(windows)]
    if std::io::stdout().is_terminal() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        let handle = out.as_raw_handle();
        let mut file =
            std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_handle(handle) });
        if file.write_all(bytes).is_ok() {
            return;
        }
    }
    if out.write_all(bytes).is_err() {
        // Never drop a chunk silently: show what can be shown.
        let _ = out.write_all(String::from_utf8_lossy(bytes).as_bytes());
    }
    let _ = out.flush();
}

/// Messages from divider itself go to stderr, with CRLF so they render in
/// raw mode too.
pub fn note(text: &str) {
    let mut err = std::io::stderr().lock();
    let _ = write!(err, "{}\r\n", text.replace('\n', "\r\n"));
    let _ = err.flush();
}

/// Prompts on the local terminal, reading from the shared input.
pub fn prompter(input: Input) -> Prompter {
    Arc::new(move |p: Prompt| {
        let input = input.clone();
        Box::pin(async move { ask(&input, &p).await })
    })
}

async fn ask(input: &Input, p: &Prompt) -> Option<String> {
    let mut line = read_line(input, &p.text, p.is_secret()).await?;
    Some(String::from_utf8_lossy(&line).into_owned()).inspect(|_| line.zeroize())
}

/// A line typed on the terminal with echo off (vault passwords, values,
/// recovery keys); `None` on Ctrl+C/Ctrl+D or end of input. The typed bytes
/// are wiped from the read buffer.
pub async fn secret(input: &Input, text: &str) -> Option<divider_client::Secret> {
    let mut line = read_line(input, text, true).await?;
    match String::from_utf8(std::mem::take(&mut line)) {
        Ok(s) => Some(divider_client::Secret::new(s)),
        Err(e) => {
            e.into_bytes().zeroize();
            None
        }
    }
}

/// A line typed on the terminal with echo on.
pub async fn line(input: &Input, text: &str) -> Option<String> {
    let line = read_line(input, text, false).await?;
    Some(String::from_utf8_lossy(&line).trim().to_owned())
}

async fn read_line(input: &Input, text: &str, secret: bool) -> Option<Vec<u8>> {
    let _raw = RawMode::enable();
    let mut err = std::io::stderr();
    let _ = write!(err, "\r\n{} ", text.trim_end().replace('\n', "\r\n"));
    let _ = err.flush();
    // Room for any password without a reallocation leaving copies behind.
    let mut line: Vec<u8> = Vec::with_capacity(4096);
    let mut guard = input.0.lock().await;
    let rx = guard.get_or_insert_with(Input::reader);
    'read: loop {
        let Some(mut chunk) = rx.recv().await else {
            line.zeroize();
            return None;
        };
        let mut done = false;
        for &b in &chunk {
            match b {
                b'\r' | b'\n' => {
                    done = true;
                    break;
                }
                0x03 | 0x04 => {
                    let _ = write!(err, "\r\n");
                    line.zeroize();
                    chunk.zeroize();
                    return None;
                }
                0x7f | 0x08 => {
                    if line.pop().is_some() && !secret {
                        let _ = write!(err, "\x08 \x08");
                    }
                }
                _ => {
                    line.push(b);
                    if !secret {
                        let _ = err.write_all(&[b]);
                    }
                }
            }
        }
        chunk.zeroize();
        let _ = err.flush();
        if done {
            break 'read;
        }
    }
    let _ = write!(err, "\r\n");
    let _ = err.flush();
    Some(line)
}

/// A status word in its Pryzmat band colour (DESIGN.md: CLI colours only
/// status words), plain when stdout is not a terminal or `NO_COLOR` is set.
pub fn status_word(word: &str, band: Band) -> String {
    if !std::io::stdout().is_terminal() || std::env::var_os("NO_COLOR").is_some() {
        return word.to_owned();
    }
    let truecolor = std::env::var("COLORTERM").is_ok_and(|c| c == "truecolor" || c == "24bit");
    let (rgb, ansi256) = match band {
        Band::Blue => ((0x5b, 0xc8, 0xff), 81),
        Band::Amber => ((0xff, 0xb5, 0x47), 215),
        Band::Green => ((0x6f, 0xe3, 0xa0), 115),
        Band::Red => ((0xff, 0x6b, 0x8a), 204),
    };
    if truecolor {
        format!("\x1b[38;2;{};{};{}m{word}\x1b[39m", rgb.0, rgb.1, rgb.2)
    } else {
        format!("\x1b[38;5;{ansi256}m{word}\x1b[39m")
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Band {
    /// working
    Blue,
    /// blocked: needs you
    Amber,
    /// done
    Green,
    /// error
    Red,
}
