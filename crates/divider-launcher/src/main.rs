// Divider.exe (spec 013 contracts/desktop-install.md "Launcher"): starts the current version;
// on a version's first start waits up to 30 s for the app's confirmation and rolls back a
// version that exits or hangs. Never runs longer than that.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use divider_launcher::state::{self, Start};

const WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(250);

fn main() -> ExitCode {
    let mut previous = false;
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| {
            let flag = a == "--previous";
            previous |= flag;
            !flag
        })
        .collect();
    let Some(root) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    else {
        message("Divider cannot find its own folder.");
        return ExitCode::from(1);
    };
    match run(&root, previous, &args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            message(&e);
            ExitCode::from(1)
        }
    }
}

fn run(root: &Path, previous: bool, args: &[String]) -> Result<(), String> {
    let start = state::plan(root, previous)?;
    let mut child = spawn(root, &start, args)?;
    if !start.probation {
        return Ok(());
    }
    let deadline = Instant::now() + wait();
    loop {
        std::thread::sleep(POLL);
        if state::confirmed(root, &start.folder) {
            return Ok(());
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    // A confirmation may land just as the app exits normally.
    if state::confirmed(root, &start.folder) {
        return Ok(());
    }
    let back = state::roll_back(root)?;
    spawn(root, &back, args).map(drop)
}

/// The confirmation budget; debug builds take `DIVIDER_LAUNCHER_WAIT_MS` (tests).
fn wait() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("DIVIDER_LAUNCHER_WAIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    WAIT
}

fn spawn(root: &Path, start: &Start, args: &[String]) -> Result<Child, String> {
    let dir: PathBuf = root.join(&start.folder);
    let exe = dir.join(state::APP_EXE);
    let mut cmd = Command::new(&exe);
    cmd.args(args)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(v) = &start.rolled_back {
        cmd.arg("--rolled-back").arg(v);
    }
    cmd.spawn()
        .map_err(|e| format!("Divider could not start {}: {e}", exe.display()))
}

#[cfg(windows)]
fn message(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            hwnd: *mut core::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, caption) = (wide(text), wide("Divider"));
    const MB_ICONERROR: u32 = 0x10;
    // SAFETY: both strings are NUL-terminated UTF-16 and outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn message(text: &str) {
    eprintln!("divider-launcher: {text}");
}
