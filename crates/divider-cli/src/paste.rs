//! `divider paste` (spec 012 contracts/cli.md): run on the owner's computer,
//! uploads files (arguments, else the clipboard's copied files or image) to
//! a host and pastes their paths into a session there, without Enter.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::Args;
use divider_client::{
    Client, Error, PasteUpload, SessionInfo, SessionState, over_limit, sniff_mime,
};
use serde_json::json;

use crate::agent::{self, HostArg, exit};

pub const LONG_ABOUT: &str = "\
Paste an image or files into a session's prompt on HOST, without pressing Enter.
Run it on the computer where you copied the screenshot (e.g. while using the TUI over SSH).
Without FILE it pastes the clipboard: copied files, else the image (as PNG).
Without --to it pastes into the session you last typed into on HOST.
Files are kept on HOST for 24 hours (1 hour after the session ends); agents may keep their own
copy of an image in their transcript.";

#[derive(Args, Debug)]
pub struct PasteArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Session (id or name); default: the one you last typed into on HOST
    #[arg(long, value_name = "SESSION")]
    pub to: Option<String>,
    /// Files to paste, in order (default: the clipboard)
    #[arg(value_name = "FILE")]
    pub files: Vec<PathBuf>,
}

/// One file to upload.
#[derive(Debug, PartialEq, Eq)]
pub struct Item {
    label: String,
    name: Option<String>,
    mime: &'static str,
    bytes: Vec<u8>,
}

/// A failure before connecting: exit code and message.
type Refusal = (u8, String);

/// What a clipboard offers, as `divider paste` sees it.
pub trait ClipSource {
    fn files(&mut self) -> Option<Vec<PathBuf>>;
    /// PNG bytes of the image, if any.
    fn image_png(&mut self) -> Result<Option<Vec<u8>>, String>;
    fn has_text(&mut self) -> bool;
}

/// Files from paths, in order; folders are a usage error.
pub fn load_files(paths: &[PathBuf]) -> Result<Vec<Item>, Refusal> {
    paths.iter().map(|p| load_file(p)).collect()
}

fn load_file(path: &Path) -> Result<Item, Refusal> {
    if path.is_dir() {
        return Err((2, format!("{} is a folder; paste files", path.display())));
    }
    let bytes = std::fs::read(path)
        .map_err(|e| (exit::ERROR, format!("cannot read {}: {e}", path.display())))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    Ok(Item {
        label: name.clone(),
        mime: sniff_mime(&bytes),
        name: Some(name),
        bytes,
    })
}

/// The clipboard's items: copied files first, else the image.
pub fn from_clipboard(src: &mut dyn ClipSource) -> Result<Vec<Item>, Refusal> {
    if let Some(files) = src.files().filter(|f| !f.is_empty()) {
        return load_files(&files);
    }
    match src.image_png() {
        Ok(Some(png)) => {
            return Ok(vec![Item {
                label: "clipboard image".into(),
                name: None,
                mime: "image/png",
                bytes: png,
            }]);
        }
        Ok(None) => {}
        Err(e) => return Err((exit::ERROR, e)),
    }
    if src.has_text() {
        Err((
            exit::ERROR,
            "the clipboard holds text, not an image; paste it as usual".into(),
        ))
    } else {
        Err((
            exit::ERROR,
            "nothing to paste: the clipboard has no image or files".into(),
        ))
    }
}

/// The running session with the most recent owner input, if any had input.
pub fn last_typed(list: &[SessionInfo]) -> Option<&SessionInfo> {
    list.iter()
        .filter(|s| s.state == SessionState::Running && s.last_input_ms > 0)
        .max_by_key(|s| (s.last_input_ms, s.id))
}

fn mb(n: u64) -> String {
    format!("{:.1}", n as f64 / (1024.0 * 1024.0))
}

pub async fn run(hosts: &crate::Connector, a: &PasteArgs) -> Result<ExitCode, Error> {
    let items = if a.files.is_empty() {
        clipboard::read().and_then(|mut c| from_clipboard(&mut c))
    } else {
        load_files(&a.files)
    };
    let items = match items {
        Ok(i) => i,
        Err((code, message)) => return Ok(agent::fail(code, &message)),
    };
    for i in &items {
        if let Some(m) = over_limit(&i.label, i.mime, i.bytes.len() as u64) {
            return Ok(agent::fail(exit::ERROR, &m));
        }
    }
    let client = hosts.connect(a.host.host.clone()).await?;
    let host = a.host.host.as_deref().unwrap_or("this host");
    if !client.can_paste() {
        return Ok(agent::fail(
            exit::ERROR,
            &format!("{host} runs an older Divider that cannot receive pastes"),
        ));
    }
    let list = client.list_sessions().await?;
    let target = match &a.to {
        Some(to) => list
            .iter()
            .find(|s| s.id.to_string() == *to || s.name == *to)
            .ok_or_else(|| (exit::NOT_FOUND, format!("no session {to:?}"))),
        None => last_typed(&list).ok_or_else(|| {
            (
                exit::NEEDS_TARGET,
                "no session has had input yet; name one with --to SESSION".to_owned(),
            )
        }),
    };
    let target = match target {
        Ok(t) => t.clone(),
        Err((code, message)) => return Ok(agent::fail(code, &message)),
    };
    let mut done = Vec::new();
    for item in &items {
        let r = tokio::select! {
            r = paste_one(&client, &target, item) => r,
            _ = tokio::signal::ctrl_c() => {
                clear_progress();
                eprintln!("divider: cancelled");
                return Ok(ExitCode::from(130));
            }
        };
        match r {
            Ok(path) => {
                if !agent::json_out() {
                    println!(
                        "pasted {} into {} (id {}): {path}",
                        item.label, target.name, target.id
                    );
                }
                done.push(json!({"label": item.label, "path": path, "size": item.bytes.len()}));
            }
            Err(e) => {
                let code = agent::error_code(&e);
                let message = match &e {
                    Error::Stream { message, .. } => message.clone(),
                    e => agent::error_message(e),
                };
                crate::term::note(&format!("divider: {}: {message}", item.label));
                if agent::json_out() {
                    println!(
                        "{}",
                        json!({"error": {"code": exit::name(code), "message": message},
                            "files": done})
                    );
                }
                return Ok(ExitCode::from(code));
            }
        }
    }
    if agent::json_out() {
        println!(
            "{}",
            json!({"session": target.id, "name": target.name, "files": done})
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Uploads and pastes one item; its host path.
async fn paste_one(client: &Client, target: &SessionInfo, item: &Item) -> Result<String, Error> {
    let session = target.id.to_string();
    let started = Instant::now();
    let tty = std::io::stderr().is_terminal();
    let mut shown = false;
    let pasted = client
        .paste_upload(
            PasteUpload {
                session: &session,
                mime: item.mime,
                name: item.name.as_deref(),
                bytes: &item.bytes,
            },
            |sent, total| {
                if tty && started.elapsed().as_secs() >= 1 {
                    shown = true;
                    eprint!(
                        "\r\x1b[Kuploading {} · {} of {} MB",
                        item.label,
                        mb(sent),
                        mb(total)
                    );
                }
            },
        )
        .await;
    if shown {
        clear_progress();
    }
    let pasted = pasted?;
    client.paste_text(&session, &pasted.text).await?;
    Ok(pasted.path)
}

fn clear_progress() {
    if std::io::stderr().is_terminal() {
        eprint!("\r\x1b[K");
    }
}

/// The local clipboard: arboard on Windows and Linux (X11, Wayland).
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
mod clipboard {
    use std::path::PathBuf;

    use super::{ClipSource, Refusal, exit};

    pub struct Arboard(arboard::Clipboard);

    pub fn read() -> Result<Arboard, Refusal> {
        arboard::Clipboard::new().map(Arboard).map_err(|_| {
            (
                exit::ERROR,
                "no clipboard on this machine; run divider paste on the computer where you \
                 copied the image"
                    .into(),
            )
        })
    }

    impl ClipSource for Arboard {
        fn files(&mut self) -> Option<Vec<PathBuf>> {
            self.0.get().file_list().ok()
        }

        fn image_png(&mut self) -> Result<Option<Vec<u8>>, String> {
            let Ok(img) = self.0.get_image() else {
                return Ok(None);
            };
            super::encode_png(img.width as u32, img.height as u32, &img.bytes).map(Some)
        }

        fn has_text(&mut self) -> bool {
            self.0.get_text().is_ok_and(|t| !t.is_empty())
        }
    }
}

/// macOS: the CLI is cross-built without AppKit (research.md decision 6).
#[cfg(target_os = "macos")]
mod clipboard {
    use std::path::PathBuf;

    use super::{ClipSource, Refusal, exit};

    pub enum NoClipboard {}

    pub fn read() -> Result<NoClipboard, Refusal> {
        Err((
            exit::ERROR,
            "reading the clipboard is not supported on macOS yet; give the files to paste".into(),
        ))
    }

    impl ClipSource for NoClipboard {
        fn files(&mut self) -> Option<Vec<PathBuf>> {
            match *self {}
        }
        fn image_png(&mut self) -> Result<Option<Vec<u8>>, String> {
            match *self {}
        }
        fn has_text(&mut self) -> bool {
            match *self {}
        }
    }
}

/// RGBA pixels → PNG.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(rgba))
        .map_err(|e| format!("cannot encode the clipboard image: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        files: Option<Vec<PathBuf>>,
        image: Option<Vec<u8>>,
        text: bool,
    }

    impl ClipSource for Fake {
        fn files(&mut self) -> Option<Vec<PathBuf>> {
            self.files.clone()
        }
        fn image_png(&mut self) -> Result<Option<Vec<u8>>, String> {
            Ok(self.image.clone())
        }
        fn has_text(&mut self) -> bool {
            self.text
        }
    }

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("divider-paste-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn clipboard_classification() {
        let d = dir();
        std::fs::write(d.join("a.txt"), b"hello").unwrap();
        // Copied files win over an image; order kept; MIME sniffed.
        std::fs::write(d.join("b.png"), b"\x89PNG\r\n\x1a\nxx").unwrap();
        let mut f = Fake {
            files: Some(vec![d.join("b.png"), d.join("a.txt")]),
            image: Some(vec![1]),
            text: true,
        };
        let items = from_clipboard(&mut f).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|i| (i.label.as_str(), i.mime))
                .collect::<Vec<_>>(),
            [
                ("b.png", "image/png"),
                ("a.txt", "application/octet-stream")
            ]
        );
        // An image with text beside it (a browser copy) is the image here.
        let mut f = Fake {
            image: Some(b"png".to_vec()),
            text: true,
            ..Fake::default()
        };
        let items = from_clipboard(&mut f).unwrap();
        assert_eq!(
            (items[0].label.as_str(), items[0].name.as_deref()),
            ("clipboard image", None)
        );
        // Text only, nothing.
        let mut f = Fake {
            text: true,
            ..Fake::default()
        };
        assert_eq!(
            from_clipboard(&mut f).unwrap_err().1,
            "the clipboard holds text, not an image; paste it as usual"
        );
        assert_eq!(
            from_clipboard(&mut Fake::default()).unwrap_err().1,
            "nothing to paste: the clipboard has no image or files"
        );
        // A folder is a usage error (exit 2).
        let e = load_files(&[d.join("a.txt"), d.clone()]).unwrap_err();
        assert_eq!(e.0, 2);
        assert!(e.1.ends_with("is a folder; paste files"), "{}", e.1);
        let e = load_files(&[d.join("missing")]).unwrap_err();
        assert_eq!(e.0, 1);
    }

    fn info(id: u64, last: u64, state: SessionState) -> SessionInfo {
        serde_json::from_value(json!({"id": id, "name": format!("s{id}"), "command": [],
            "cwd": "/", "cols": 80, "rows": 24, "state": state, "exit_code": null,
            "created_ms": 1, "last_activity_ms": 1, "attached": 0, "seq": 0,
            "last_input_ms": last}))
        .unwrap()
    }

    #[test]
    fn target_is_the_last_typed_running_session() {
        use SessionState::{Exited, Running};
        let list = [
            info(1, 50, Running),
            info(2, 90, Exited),
            info(3, 70, Running),
            info(4, 0, Running),
        ];
        assert_eq!(last_typed(&list).map(|s| s.id), Some(3));
        // Ties: the newer session.
        let list = [info(5, 70, Running), info(6, 70, Running)];
        assert_eq!(last_typed(&list).map(|s| s.id), Some(6));
        // Nobody typed yet.
        assert!(last_typed(&[info(7, 0, Running)]).is_none());
    }

    #[test]
    fn rgba_becomes_a_png() {
        let png = encode_png(2, 1, &[255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(encode_png(2, 2, &[0; 4]).is_err(), "short pixel data");
    }
}
