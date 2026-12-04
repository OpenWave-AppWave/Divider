//! Screenshot and file paste, the parts free of GPUI (spec 012 contracts/desktop.md): what the
//! clipboard holds, which keys take an image paste, the items an image or a set of files
//! becomes (BMP/TIFF converted to PNG), the job that uploads and pastes them through the
//! pane's host client, and the words the pane shows.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use divider_client::{Client, Error, PasteUpload, code, over_limit, sniff_mime};

/// The setting "image paste on Ctrl+V and Alt+V" for this process (`desktop.json`
/// `image_paste_keys`), read by every terminal's key handler.
static IMAGE_PASTE_KEYS: AtomicBool = AtomicBool::new(true);

pub fn image_paste_keys() -> bool {
    IMAGE_PASTE_KEYS.load(Ordering::Relaxed)
}

pub fn set_image_paste_keys(on: bool) {
    IMAGE_PASTE_KEYS.store(on, Ordering::Relaxed);
}

/// Progress shows once a job has run this long.
pub const PROGRESS_AFTER: Duration = Duration::from_millis(300);

/// Image formats a clipboard may offer (GPUI's `ImageFormat`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImgFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Svg,
    Bmp,
    Tiff,
    Ico,
    Pnm,
}

impl ImgFormat {
    fn name(self) -> &'static str {
        match self {
            ImgFormat::Png => "PNG",
            ImgFormat::Jpeg => "JPEG",
            ImgFormat::Webp => "WebP",
            ImgFormat::Gif => "GIF",
            ImgFormat::Svg => "SVG",
            ImgFormat::Bmp => "BMP",
            ImgFormat::Tiff => "TIFF",
            ImgFormat::Ico => "ICO",
            ImgFormat::Pnm => "PNM",
        }
    }
}

/// One clipboard entry, as the toolkit reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipEntry {
    Text(String),
    Paths(Vec<PathBuf>),
    Image { format: ImgFormat, bytes: Vec<u8> },
}

/// What a paste gesture finds in the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardContent {
    Text(String),
    Files(Vec<PathBuf>),
    Image { format: ImgFormat, bytes: Vec<u8> },
    Nothing,
}

impl ClipboardContent {
    /// An image or files: uploaded, not typed.
    pub fn is_upload(&self) -> bool {
        matches!(
            self,
            ClipboardContent::Files(_) | ClipboardContent::Image { .. }
        )
    }
}

/// Text (any non-empty string) wins, then copied files, then an image.
pub fn classify(entries: impl IntoIterator<Item = ClipEntry>) -> ClipboardContent {
    let (mut files, mut image) = (None, None);
    for e in entries {
        match e {
            ClipEntry::Text(t) if !t.is_empty() => return ClipboardContent::Text(t),
            ClipEntry::Text(_) => {}
            ClipEntry::Paths(p) => {
                files.get_or_insert_with(Vec::new).extend(p);
            }
            ClipEntry::Image { format, bytes } => {
                image.get_or_insert(ClipboardContent::Image { format, bytes });
            }
        }
    }
    match (files, image) {
        (Some(f), _) if !f.is_empty() => ClipboardContent::Files(f),
        (_, Some(i)) => i,
        _ => ClipboardContent::Nothing,
    }
}

/// Modifiers of a key press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
}

/// Ctrl+V, and Alt+V except on macOS (where Option types characters).
pub fn is_image_paste_key(key: &str, m: KeyMods, macos: bool) -> bool {
    key == "v"
        && !m.shift
        && !m.platform
        && ((m.control && !m.alt) || (!macos && m.alt && !m.control))
}

/// Whether Ctrl+V / Alt+V is taken for an upload instead of reaching the program: only with
/// the setting on and an image or files (no text) in the clipboard (FR-009, SC-002).
pub fn takes_key(
    key: &str,
    m: KeyMods,
    macos: bool,
    setting: bool,
    content: &ClipboardContent,
) -> bool {
    setting && is_image_paste_key(key, m, macos) && content.is_upload()
}

/// Where an item's bytes are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemBytes {
    Ready(Vec<u8>),
    /// Read from disk when the item's turn comes.
    File(PathBuf),
}

/// One file to upload and paste.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteItem {
    pub label: String,
    pub mime: &'static str,
    pub name: Option<String>,
    pub size: u64,
    pub bytes: ItemBytes,
}

/// An image from the clipboard: PNG, JPEG, WebP and GIF as they are, BMP and TIFF as PNG,
/// anything else refused.
pub fn image_item(format: ImgFormat, bytes: Vec<u8>) -> Result<PasteItem, String> {
    let (mime, bytes) = match format {
        ImgFormat::Png => ("image/png", bytes),
        ImgFormat::Jpeg => ("image/jpeg", bytes),
        ImgFormat::Webp => ("image/webp", bytes),
        ImgFormat::Gif => ("image/gif", bytes),
        ImgFormat::Bmp | ImgFormat::Tiff => ("image/png", to_png(format, &bytes)?),
        f => {
            return Err(format!(
                "This image format ({}) cannot be pasted; copy it as PNG",
                f.name()
            ));
        }
    };
    Ok(PasteItem {
        label: "image".into(),
        mime,
        name: None,
        size: bytes.len() as u64,
        bytes: ItemBytes::Ready(bytes),
    })
}

fn to_png(format: ImgFormat, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let f = match format {
        ImgFormat::Bmp => image::ImageFormat::Bmp,
        _ => image::ImageFormat::Tiff,
    };
    let img = image::load_from_memory_with_format(bytes, f)
        .map_err(|e| format!("Cannot read the {} image: {e}", format.name()))?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("Cannot convert the image to PNG: {e}"))?;
    Ok(out.into_inner())
}

/// A file to upload: kind from its first bytes, size from the disk.
fn file_item(path: &Path) -> Result<PasteItem, String> {
    use std::io::Read;
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let cannot = |e: std::io::Error| format!("Cannot read {name}: {e}");
    let mut f = std::fs::File::open(path).map_err(cannot)?;
    let size = f.metadata().map_err(cannot)?.len();
    let mut head = [0u8; 12];
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]).map_err(cannot)? {
            0 => break,
            k => n += k,
        }
    }
    Ok(PasteItem {
        label: name.clone(),
        mime: sniff_mime(&head[..n]),
        name: Some(name),
        size,
        bytes: ItemBytes::File(path.to_owned()),
    })
}

/// The items a clipboard (or a drop) becomes, in order, and a message for each one left out
/// (folders, unreadable files, image formats agents cannot read).
pub fn items(content: ClipboardContent) -> (Vec<PasteItem>, Vec<String>) {
    let mut notes = Vec::new();
    let items = match content {
        ClipboardContent::Image { format, bytes } => match image_item(format, bytes) {
            Ok(i) => vec![i],
            Err(e) => {
                notes.push(e);
                Vec::new()
            }
        },
        ClipboardContent::Files(paths) => paths
            .iter()
            .filter_map(|p| {
                if p.is_dir() {
                    let name = p
                        .file_name()
                        .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into());
                    notes.push(format!("{name} is a folder; drop files"));
                    return None;
                }
                file_item(p).map_err(|e| notes.push(e)).ok()
            })
            .collect(),
        ClipboardContent::Text(_) | ClipboardContent::Nothing => Vec::new(),
    };
    (items, notes)
}

/// The first item over its size limit, as a message (checked before any upload).
pub fn check_limits(items: &[PasteItem]) -> Result<(), String> {
    items
        .iter()
        .find_map(|i| over_limit(&i.label, i.mime, i.size))
        .map_or(Ok(()), Err)
}

/// Where a running job is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    /// The item being uploaded (0-based) and how many the job has.
    pub item: usize,
    pub items: usize,
    pub label: String,
    pub sent: u64,
    pub total: u64,
    /// The item is an image (wording only).
    pub image: bool,
}

fn mb(n: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let v = n as f64 / (1024.0 * 1024.0);
    format!("{v:.1}")
}

/// "Uploading image · 1.2 of 3.4 MB", "Uploading 2 of 3 files · 0.4 of 8.0 MB".
pub fn progress_text(p: &Progress) -> String {
    let what = if p.items > 1 {
        format!("{} of {} files", p.item + 1, p.items)
    } else if p.image {
        "image".into()
    } else {
        "file".into()
    };
    format!("Uploading {what} · {} of {} MB", mb(p.sent), mb(p.total))
}

/// How a job ended badly: items pasted before, the item that failed and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub done: usize,
    pub items: usize,
    pub label: String,
    pub reason: String,
}

/// "Paste failed: <reason>", or "Pasted 2 of 3; report.pdf failed: <reason>".
pub fn failure_text(f: &Failure) -> String {
    if f.done == 0 {
        format!("Paste failed: {}", f.reason)
    } else {
        format!(
            "Pasted {} of {}; {} failed: {}",
            f.done, f.items, f.label, f.reason
        )
    }
}

/// What the owner reads for a client error.
pub fn reason(e: &Error, host: &str) -> String {
    match e {
        Error::Stream { message, .. } => message.clone(),
        Error::Rpc(r) if r.code == code::PASTE_UNSUPPORTED => {
            format!("{host} runs an older Divider that cannot receive pastes")
        }
        Error::Rpc(r) if r.code == code::EXITED => "the session has ended".into(),
        Error::Disconnected => format!("not connected to {host}"),
        Error::Rpc(r) => r.message.clone(),
        e => e.to_string(),
    }
}

/// What a running job reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobEvent {
    Progress(Progress),
    Done(Result<usize, Failure>),
}

/// Uploads and pastes `items` into `session` one by one (the session's daemon chooses each
/// text); the first failure stops the rest. Dropping the future cancels the upload in flight
/// and pastes nothing more.
pub async fn run_job(
    client: Client,
    host: String,
    session: String,
    items: Vec<PasteItem>,
    events: smol::channel::Sender<JobEvent>,
) {
    let n = items.len();
    for (i, item) in items.into_iter().enumerate() {
        let fail = |reason: String| {
            JobEvent::Done(Err(Failure {
                done: i,
                items: n,
                label: item.label.clone(),
                reason,
            }))
        };
        let bytes = match &item.bytes {
            ItemBytes::Ready(b) => b.clone(),
            ItemBytes::File(p) => match std::fs::read(p) {
                Ok(b) => b,
                Err(e) => {
                    let _ = events.try_send(fail(format!("cannot read it: {e}")));
                    return;
                }
            },
        };
        let image = item.mime.starts_with("image/");
        let upload = PasteUpload {
            session: &session,
            mime: item.mime,
            name: item.name.as_deref(),
            bytes: &bytes,
        };
        let result = client
            .paste_upload(upload, |sent, total| {
                let _ = events.try_send(JobEvent::Progress(Progress {
                    item: i,
                    items: n,
                    label: item.label.clone(),
                    sent,
                    total,
                    image,
                }));
            })
            .await;
        let pasted = match result {
            Ok(p) => client.paste_text(&session, &p.text).await.map(drop),
            Err(e) => Err(e),
        };
        if let Err(e) = pasted {
            let _ = events.try_send(fail(reason(&e, &host)));
            return;
        }
    }
    let _ = events.try_send(JobEvent::Done(Ok(n)));
}

/// "Paste 2 files into claude on vps".
pub fn drop_label(files: usize, name: &str, host: &str) -> String {
    let what = if files == 1 {
        "1 file".to_owned()
    } else {
        format!("{files} files")
    };
    format!("Paste {what} into {name} on {host}")
}

/// The palette entry for the setting, worded by its state.
pub fn toggle_label(on: bool) -> &'static str {
    if on {
        "Turn off image paste on Ctrl+V and Alt+V"
    } else {
        "Turn on image paste on Ctrl+V and Alt+V"
    }
}

/// One pane's paste jobs: one runs, the rest wait in order.
#[derive(Debug, Default)]
pub struct Queue<J> {
    waiting: std::collections::VecDeque<J>,
    running: bool,
}

impl<J> Queue<J> {
    /// Adds a job; returns it back when it should start now.
    pub fn push(&mut self, job: J) -> Option<J> {
        if self.running {
            self.waiting.push_back(job);
            None
        } else {
            self.running = true;
            Some(job)
        }
    }

    /// The running job ended; the next one to start, if any.
    pub fn finished(&mut self) -> Option<J> {
        let next = self.waiting.pop_front();
        self.running = next.is_some();
        next
    }

    /// Cancel: the running job stops and the waiting ones are dropped.
    pub fn cancel(&mut self) -> usize {
        let dropped = self.waiting.len();
        self.waiting.clear();
        self.running = false;
        dropped
    }

    pub fn is_running(&self) -> bool {
        self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: KeyMods = KeyMods {
        control: true,
        alt: false,
        shift: false,
        platform: false,
    };
    const ALT: KeyMods = KeyMods {
        control: false,
        alt: true,
        shift: false,
        platform: false,
    };

    fn png_bytes() -> Vec<u8> {
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec()
    }

    #[test]
    fn classification_table() {
        let img = || ClipEntry::Image {
            format: ImgFormat::Png,
            bytes: png_bytes(),
        };
        let paths = || ClipEntry::Paths(vec!["/a.png".into(), "/b.txt".into()]);
        // Text wins over everything (a browser copy holds text and an image).
        assert_eq!(
            classify([img(), ClipEntry::Text("hi".into()), paths()]),
            ClipboardContent::Text("hi".into())
        );
        // Files before an image; every path kept, in order.
        assert_eq!(
            classify([img(), paths()]),
            ClipboardContent::Files(vec!["/a.png".into(), "/b.txt".into()])
        );
        assert!(matches!(classify([img()]), ClipboardContent::Image { .. }));
        // An empty string is no text.
        assert!(matches!(
            classify([ClipEntry::Text(String::new()), img()]),
            ClipboardContent::Image { .. }
        ));
        assert_eq!(classify([]), ClipboardContent::Nothing);
        assert_eq!(
            classify([ClipEntry::Paths(Vec::new())]),
            ClipboardContent::Nothing
        );
    }

    #[test]
    fn ctrl_v_and_alt_v_reach_the_program_unless_an_image_or_files_wait() {
        let image = ClipboardContent::Image {
            format: ImgFormat::Png,
            bytes: png_bytes(),
        };
        let files = ClipboardContent::Files(vec!["/a".into()]);
        let text = ClipboardContent::Text("x".into());
        // SC-002: text, nothing, or the setting off → the key goes to the encoder as before.
        for content in [&text, &ClipboardContent::Nothing] {
            for m in [CTRL, ALT] {
                assert!(!takes_key("v", m, false, true, content));
            }
        }
        for content in [&image, &files] {
            assert!(!takes_key("v", CTRL, false, false, content), "setting off");
            assert!(takes_key("v", CTRL, false, true, content));
            assert!(takes_key("v", ALT, false, true, content));
            // macOS: Option+V types a character; Cmd+V is the Paste action.
            assert!(!takes_key("v", ALT, true, true, content));
            assert!(takes_key("v", CTRL, true, true, content));
        }
        // Other keys and chords never.
        let shift = KeyMods {
            shift: true,
            ..CTRL
        };
        let both = KeyMods { alt: true, ..CTRL };
        for (key, m) in [
            ("v", shift),
            ("v", both),
            ("c", CTRL),
            ("v", KeyMods::default()),
        ] {
            assert!(!takes_key(key, m, false, true, &image), "{key} {m:?}");
        }
    }

    #[test]
    fn bmp_and_tiff_become_png_svg_is_refused() {
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        for (fmt, f) in [
            (image::ImageFormat::Bmp, ImgFormat::Bmp),
            (image::ImageFormat::Tiff, ImgFormat::Tiff),
        ] {
            let mut buf = std::io::Cursor::new(Vec::new());
            img.write_to(&mut buf, fmt).unwrap();
            let item = image_item(f, buf.into_inner()).unwrap();
            assert_eq!(item.mime, "image/png");
            let ItemBytes::Ready(png) = &item.bytes else {
                panic!("ready bytes");
            };
            assert!(png.starts_with(b"\x89PNG"));
            let back = image::load_from_memory(png).unwrap().to_rgba8();
            assert_eq!(back.dimensions(), (3, 2));
            assert_eq!(back.get_pixel(1, 1), &image::Rgba([10, 20, 30, 255]));
        }
        let item = image_item(ImgFormat::Jpeg, b"\xff\xd8\xffjpeg".to_vec()).unwrap();
        assert_eq!(
            (item.mime, item.bytes),
            ("image/jpeg", ItemBytes::Ready(b"\xff\xd8\xffjpeg".to_vec())),
            "passed on unchanged"
        );
        assert_eq!(
            image_item(ImgFormat::Svg, b"<svg/>".to_vec()).unwrap_err(),
            "This image format (SVG) cannot be pasted; copy it as PNG"
        );
        assert!(image_item(ImgFormat::Bmp, b"not a bmp".to_vec()).is_err());
    }

    #[test]
    fn a_drop_of_two_files_and_a_folder_gives_two_items_and_one_note() {
        let dir =
            std::env::temp_dir().join(format!("divider-desktop-paste-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("a.png"), png_bytes()).unwrap();
        std::fs::write(dir.join("b.txt"), b"notes").unwrap();
        let (items, notes) = items(ClipboardContent::Files(vec![
            dir.join("b.txt"),
            dir.join("folder"),
            dir.join("a.png"),
        ]));
        assert_eq!(
            items
                .iter()
                .map(|i| (i.label.as_str(), i.mime, i.size))
                .collect::<Vec<_>>(),
            [
                ("b.txt", "application/octet-stream", 5),
                ("a.png", "image/png", png_bytes().len() as u64)
            ]
        );
        assert_eq!(notes, ["folder is a folder; drop files"]);
        assert_eq!(check_limits(&items), Ok(()));
        let big = PasteItem {
            size: 34 << 20,
            ..items[1].clone()
        };
        assert_eq!(
            check_limits(&[items[0].clone(), big]).unwrap_err(),
            "a.png is 34 MB; the limit is 20 MB"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn queue_runs_jobs_in_order_and_cancel_drops_the_rest() {
        let mut q = Queue::default();
        assert_eq!(q.push(1), Some(1), "starts at once");
        assert_eq!(q.push(2), None, "a second Ctrl+V waits");
        assert_eq!(q.push(3), None);
        assert_eq!(q.finished(), Some(2));
        assert!(q.is_running());
        assert_eq!(q.cancel(), 1, "3 dropped");
        assert!(!q.is_running());
        assert_eq!(q.finished(), None);
        assert_eq!(q.push(4), Some(4));
        assert_eq!(q.finished(), None);
        assert!(!q.is_running());
    }

    #[test]
    fn words() {
        let mut p = Progress {
            item: 0,
            items: 1,
            label: "image".into(),
            sent: 1_258_291,
            total: 3_565_158,
            image: true,
        };
        assert_eq!(progress_text(&p), "Uploading image · 1.2 of 3.4 MB");
        p.image = false;
        assert_eq!(progress_text(&p), "Uploading file · 1.2 of 3.4 MB");
        p.item = 1;
        p.items = 3;
        assert_eq!(progress_text(&p), "Uploading 2 of 3 files · 1.2 of 3.4 MB");
        let f = Failure {
            done: 0,
            items: 1,
            label: "image".into(),
            reason: "image is 25 MB; the limit is 20 MB".into(),
        };
        assert_eq!(
            failure_text(&f),
            "Paste failed: image is 25 MB; the limit is 20 MB"
        );
        let f = Failure {
            done: 2,
            items: 3,
            label: "report.pdf".into(),
            reason: "checksum mismatch".into(),
        };
        assert_eq!(
            failure_text(&f),
            "Pasted 2 of 3; report.pdf failed: checksum mismatch"
        );
        assert_eq!(
            drop_label(2, "claude", "vps"),
            "Paste 2 files into claude on vps"
        );
        assert_eq!(
            drop_label(1, "shell", "vps"),
            "Paste 1 file into shell on vps"
        );
        assert_eq!(
            toggle_label(true),
            "Turn off image paste on Ctrl+V and Alt+V"
        );
        assert_eq!(
            toggle_label(false),
            "Turn on image paste on Ctrl+V and Alt+V"
        );
        let e = Error::Rpc(divider_client::RpcError::new(code::PASTE_UNSUPPORTED, "x"));
        assert_eq!(
            reason(&e, "vps"),
            "vps runs an older Divider that cannot receive pastes"
        );
    }
}
