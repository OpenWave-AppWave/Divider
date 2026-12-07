// A GUI-subsystem program on Windows: no console window. `--bench` reports through files.
#![cfg_attr(windows, windows_subsystem = "windows")]

use divider_desktop::cli::{self, Command};

fn main() {
    // The exe doubles as ssh's SSH_ASKPASS helper for remote panes (client-api.md).
    if let Some(code) = divider_client::askpass_main() {
        std::process::exit(code);
    }
    match cli::parse(std::env::args().skip(1)) {
        Ok(Command::Run(options)) => {
            log_panics();
            divider_desktop::ui::run(options);
        }
        Ok(Command::Help) => message(cli::USAGE, false),
        Ok(Command::Version) => message(
            &format!("divider-desktop {}", divider_client::version::VERSION),
            false,
        ),
        Err(error) => {
            message(&format!("{error}\n\n{}", cli::USAGE), true);
            std::process::exit(2);
        }
    }
}

/// Panics also go to `crash.log` beside `desktop.json`: a GUI program on Windows has no
/// stderr, so a crash would otherwise leave nothing to report.
fn log_panics() {
    let Some(path) = divider_desktop::settings::path().map(|p| p.with_file_name("crash.log"))
    else {
        return;
    };
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write as _;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let _ = writeln!(
                file,
                "[{secs}] divider-desktop {}: {info}",
                divider_client::version::VERSION
            );
        }
        default(info);
    }));
}

/// Shows `text`: a message box on Windows (there is no console), stderr elsewhere.
fn message(text: &str, error: bool) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
        };
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(text), wide("Divider"));
        let icon = if error {
            MB_ICONERROR
        } else {
            MB_ICONINFORMATION
        };
        // SAFETY: NUL-terminated UTF-16 strings that outlive the call; no owner window.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | icon,
            )
        };
    }
    #[cfg(not(windows))]
    {
        let _ = error;
        eprintln!("{text}");
    }
}
