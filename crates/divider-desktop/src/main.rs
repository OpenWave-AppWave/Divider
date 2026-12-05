// A GUI-subsystem program on Windows: no console window. `--bench` reports through files.
#![cfg_attr(windows, windows_subsystem = "windows")]

use divider_desktop::cli::{self, Command};

fn main() {
    // The exe doubles as ssh's SSH_ASKPASS helper for remote panes (client-api.md).
    if let Some(code) = divider_client::askpass_main() {
        std::process::exit(code);
    }
    match cli::parse(std::env::args().skip(1)) {
        Ok(Command::Run(options)) => divider_desktop::ui::run(options),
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
