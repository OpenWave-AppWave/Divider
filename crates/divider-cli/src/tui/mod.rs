//! `divider tui` (spec 005): a full-screen client of one host's daemon with
//! live panes in spaces, tabs and splits, a sidebar of sessions and their
//! status, mouse-first with a prefix key and a hint bar.
//!
//! This module owns the host terminal (raw mode, alternate screen, mouse,
//! paste, focus reports, keyboard enhancement — restored on every exit, panics
//! included), the one stdin reader, the connection and the frame pacing; the
//! state machine is `app.rs`, drawing `view.rs`.

mod app;
mod changes;
mod config;
mod finder;
mod history;
mod keys;
mod layout;
mod pane;
mod ports;
mod theme;
mod vault;
mod view;

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen};
use divider_client::{Client, ConnectOptions, Error, Prompt, PromptPolicy, Prompter};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::{mpsc, oneshot};

use crate::target::Target;
use app::{App, Msg};

/// Frames at most this often while output streams…
const FRAME: Duration = Duration::from_millis(16);
/// …and this often right after the owner typed (echo latency, SC-001).
const FRAME_TYPING: Duration = Duration::from_millis(4);
const TYPING: Duration = Duration::from_millis(100);
/// Messages handled between two frames at most (a flooding pane cannot
/// starve the screen).
const BATCH: usize = 512;

pub struct Options {
    pub target: Target,
    /// Shown in the tab bar.
    pub host_label: String,
    pub prefix: Option<String>,
    pub ssh_config: Option<PathBuf>,
    pub host_binaries: Option<PathBuf>,
}

/// Runs the TUI until the owner quits.
pub async fn run(opts: Options) -> Result<ExitCode, Error> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        eprintln!("divider: tui needs a terminal");
        return Ok(ExitCode::from(2));
    }
    let cfg = match config::load(config::path().as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("divider: {e}");
            return Ok(ExitCode::from(2));
        }
    };
    let prefix = match opts.prefix.as_deref().or(cfg.prefix.as_deref()) {
        None => keys::Chord::DEFAULT,
        Some(p) => match keys::Chord::parse(p) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("divider: {e}");
                return Ok(ExitCode::from(2));
            }
        },
    };
    let theme = theme::Theme {
        tokens: cfg.theme.tokens(std::env::var("COLORFGBG").ok().as_deref()),
        depth: theme::Depth::detect(|k| std::env::var(k).ok()),
    };
    // Before the screen: a malformed settings file is reported on stderr.
    let idle_lock = vault::idle_lock();
    // Vault project locations name hosts by address; inside a session the
    // daemon is this machine's.
    let vault_host = match &opts.target {
        Target::Host(h) => h.clone(),
        Target::Session(_) => "local".to_owned(),
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    let screen = Screen::enter().map_err(Error::Io)?;
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            while let Ok(ev) = crossterm::event::read() {
                if tx.send(Msg::Term(ev)).is_err() {
                    return;
                }
            }
        });
    }
    tokio::spawn(connect(
        opts.target,
        opts.ssh_config,
        opts.host_binaries,
        tx.clone(),
    ));

    let mut terminal =
        Terminal::new(CrosstermBackend::new(std::io::stdout())).map_err(Error::Io)?;
    let app_tx = tx.clone();
    let mut app = App::new(opts.host_label, theme, prefix, tx);
    app.vault_host = vault_host;
    app.idle_lock = idle_lock;
    app.update_notice = crate::update::notice(crate::update::read_cache().as_ref());
    {
        let tx = app_tx.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(cache) = crate::update::refresh_cache_if_stale() {
                let _ = tx.send(Msg::UpdateNotice(crate::update::notice(Some(&cache))));
            }
        });
    }
    let mut last_frame = Instant::now() - FRAME;
    let result = loop {
        let typing = app.last_input.elapsed() < TYPING;
        let gap = if typing { FRAME_TYPING } else { FRAME };
        let mut wake = app.deadline();
        if app.needs_draw {
            wake = wake.min(last_frame + gap);
        }
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(m) => app.handle(m),
                None => break Ok(()),
            },
            _ = tokio::time::sleep_until(wake.into()) => {}
        }
        for _ in 0..BATCH {
            match rx.try_recv() {
                Ok(m) => app.handle(m),
                Err(_) => break,
            }
        }
        app.tick();
        if let Some(e) = app.failed.take() {
            break Err(e);
        }
        if app.quit {
            break Ok(());
        }
        if app.needs_draw && last_frame.elapsed() >= gap {
            // One frame is one update on terminals that support mode 2026
            // (no tearing); others ignore the sequences.
            let _ = crossterm::queue!(
                terminal.backend_mut(),
                crossterm::terminal::BeginSynchronizedUpdate
            );
            if let Err(e) = terminal.draw(|f| app.draw(f)) {
                break Err(Error::Io(e));
            }
            let _ = crossterm::execute!(
                terminal.backend_mut(),
                crossterm::terminal::EndSynchronizedUpdate
            );
            if !app.out.is_empty() {
                let out = terminal.backend_mut();
                let _ = out.write_all(&std::mem::take(&mut app.out));
                let _ = out.flush();
            }
            app.needs_draw = false;
            last_frame = Instant::now();
        }
    };
    app.shutdown().await;
    drop(terminal);
    drop(screen);
    result.map(|()| ExitCode::SUCCESS)
}

/// Connects in the background; SSH prompts come back as messages and are
/// answered in the TUI's prompt line (research R12).
async fn connect(
    target: Target,
    ssh_config: Option<PathBuf>,
    host_binaries: Option<PathBuf>,
    tx: mpsc::UnboundedSender<Msg>,
) {
    let prompts = tx.clone();
    let prompter: Prompter = Arc::new(move |p: Prompt| {
        let tx = prompts.clone();
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            tx.send(Msg::Prompt(p, reply)).ok()?;
            answer.await.ok().flatten()
        })
    });
    let client = match target {
        Target::Host(host) => {
            let mut o = ConnectOptions::new(host);
            if let Some(cfg) = ssh_config {
                o.ssh_args = vec![OsString::from("-F"), cfg.into_os_string()];
            }
            o.host_binaries = host_binaries;
            // Prompts on the first attempt only; reconnects never prompt
            // (`^B R` allows them again, spec 011 R4).
            o.prompts = PromptPolicy::Initial;
            Client::connect(o, prompter).await
        }
        Target::Session(socket) => crate::target::session_client(socket).await,
    };
    let _ = tx.send(Msg::Connected(client));
}

/// The host terminal in TUI mode while alive.
struct Screen {
    keyboard: bool,
}

impl Screen {
    fn enter() -> std::io::Result<Screen> {
        crossterm::terminal::enable_raw_mode()?;
        let keyboard = matches!(
            crossterm::terminal::supports_keyboard_enhancement(),
            Ok(true)
        );
        let mut out = std::io::stdout();
        crossterm::execute!(
            out,
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            EnableFocusChange
        )?;
        if keyboard {
            crossterm::execute!(
                out,
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )?;
        }
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore(keyboard);
            previous(info);
        }));
        Ok(Screen { keyboard })
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        restore(self.keyboard);
    }
}

fn restore(keyboard: bool) {
    let mut out = std::io::stdout();
    if keyboard {
        let _ = crossterm::execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = crossterm::execute!(
        out,
        DisableFocusChange,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
    let _ = crossterm::terminal::disable_raw_mode();
}
