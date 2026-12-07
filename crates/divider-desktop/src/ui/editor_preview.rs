//! A document's preview (spec 022 contracts/desktop.md "Opening files",
//! "Changes on disk"): which view a file gets, the bytes load with its
//! progress, the view switch, refreshes from the buffer and from disk, and
//! the HTML page's static server.

use std::time::{Duration, Instant};

use divider_client::ports::forward::Forwarder;
use divider_client::{Client, FileContent, ReadFile};
use gpui_kit::*;

use super::{Body, DocEvent, Document, error_text, run};
use crate::editor::text::EDIT_MAX_BYTES;
use crate::files::explorer::{name_of, parent_of};
use crate::files::human_size;
use crate::preview::{Confirmed, PREVIEW_MAX, PreviewKind, RENDER_TEXT_MAX, confirm};
use crate::settings::{HtmlView, Settings};
use crate::ui::editor_lsp::platform_of;
use crate::ui::preview::{ImageView, Job, MediaView, PreviewEvent, open_with_system_app};
use crate::ui::preview_pdf::PdfView;
use crate::ui::preview_table::TableView;
use crate::ui::preview_text::{RenderedEvent, RenderedView};

/// Nothing is drawn for this long while a preview loads, then a progress bar.
pub const LOADING_QUIET: Duration = Duration::from_millis(300);

/// Which part of a document with a text body and a preview is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Code,
    /// Markdown: editor and preview 50/50.
    Side,
    Rendered,
}

pub enum PreviewView {
    Image(Entity<ImageView>),
    Text(Entity<RenderedView>),
    Table(Entity<TableView>),
    Pdf(Entity<PdfView>),
    Media(Entity<MediaView>),
}

impl PreviewView {
    pub fn element(&self) -> AnyElement {
        match self {
            PreviewView::Image(v) => v.clone().into_any_element(),
            PreviewView::Text(v) => v.clone().into_any_element(),
            PreviewView::Table(v) => v.clone().into_any_element(),
            PreviewView::Pdf(v) => v.clone().into_any_element(),
            PreviewView::Media(v) => v.clone().into_any_element(),
        }
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            PreviewView::Image(v) => v.focus_handle(cx),
            PreviewView::Text(v) => v.read(cx).focus_handle(cx),
            PreviewView::Table(v) => v.focus_handle(cx),
            PreviewView::Pdf(v) => v.focus_handle(cx),
            PreviewView::Media(v) => v.focus_handle(cx),
        }
    }

    /// The path bar's facts.
    pub fn facts(&self, cx: &App) -> Vec<String> {
        match self {
            PreviewView::Image(v) => v.read(cx).facts(),
            PreviewView::Text(_) => Vec::new(),
            PreviewView::Table(v) => v.read(cx).facts(cx),
            PreviewView::Pdf(v) => v.read(cx).facts(),
            PreviewView::Media(v) => v.read(cx).facts(),
        }
    }

    /// The path bar's view controls.
    pub fn controls(&self, cx: &App) -> Vec<AnyElement> {
        match self {
            PreviewView::Image(v) => ImageView::controls(v, cx),
            PreviewView::Table(v) => TableView::controls(v, cx),
            PreviewView::Pdf(v) => PdfView::controls(v, cx),
            PreviewView::Text(_) | PreviewView::Media(_) => Vec::new(),
        }
    }

    /// A reload that kept the old content.
    pub fn reload_error(&self, cx: &App) -> Option<String> {
        match self {
            PreviewView::Image(v) => v.read(cx).reload_error().map(str::to_owned),
            PreviewView::Pdf(v) => v.read(cx).reload_error().map(str::to_owned),
            _ => None,
        }
    }
}

pub struct Preview {
    pub view: PreviewView,
    pub shown: Shown,
}

/// The HTML page's server on the host and its forward to this PC.
pub struct Served {
    pub id: u64,
    pub remote: u16,
    pub local: u16,
    pub url_path: String,
    pub forwarder: Forwarder,
}

impl Document {
    /// The view switch of this kind: (label, shown) segments.
    pub fn switch(&self) -> Vec<(&'static str, Shown)> {
        let code = matches!(self.body, Body::Editor(_) | Body::Large { .. });
        if self.preview.is_none() || !code {
            return Vec::new();
        }
        match self.kind {
            Some(PreviewKind::Markdown) if matches!(self.body, Body::Large { .. }) => {
                vec![("Code", Shown::Code), ("Preview", Shown::Rendered)]
            }
            Some(PreviewKind::Markdown) => vec![
                ("Code", Shown::Code),
                ("Side by side", Shown::Side),
                ("Preview", Shown::Rendered),
            ],
            Some(PreviewKind::Html) => vec![("Page", Shown::Rendered), ("Code", Shown::Code)],
            Some(PreviewKind::Svg) => vec![("Image", Shown::Rendered), ("Code", Shown::Code)],
            Some(PreviewKind::Csv { .. }) => {
                vec![("Table", Shown::Rendered), ("Code", Shown::Code)]
            }
            _ => Vec::new(),
        }
    }

    /// Whether the preview (alone or beside the editor) is on screen.
    pub fn preview_shown(&self) -> Option<&Preview> {
        self.preview
            .as_ref()
            .filter(|p| matches!(self.body, Body::Preview) || p.shown != Shown::Code)
    }

    /// Where focus goes when the tab is shown.
    pub fn preview_focus(&self, cx: &App) -> Option<FocusHandle> {
        let p = self.preview.as_ref()?;
        (matches!(self.body, Body::Preview) || p.shown == Shown::Rendered)
            .then(|| p.view.focus_handle(cx))
    }

    /// The switch was used (Code/Side persist for Markdown, Page/Code for HTML).
    pub fn set_shown(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.preview.as_mut() else {
            return;
        };
        p.shown = shown;
        let mut s = Settings::load();
        let persist = match (self.kind, shown) {
            (Some(PreviewKind::Markdown), Shown::Code | Shown::Side) => {
                s.preview.markdown_side = shown == Shown::Side;
                true
            }
            (Some(PreviewKind::Html), _) => {
                s.preview.html_view = if shown == Shown::Code {
                    HtmlView::Code
                } else {
                    HtmlView::Page
                };
                true
            }
            _ => false,
        };
        if persist && let Err(e) = s.save() {
            use gpui_kit::component::WindowExt as _;
            window.push_notification(format!("Setting not saved: {e}"), cx);
        }
        if shown != Shown::Code {
            self.refresh_now(cx);
        }
        cx.emit(DocEvent::Loaded);
        cx.notify();
    }

    /// Ctrl+K V on a Markdown document: Side by side ↔ Code. `None` when the
    /// document has no Markdown preview.
    pub fn toggle_side(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = &self.preview else { return false };
        if self.kind != Some(PreviewKind::Markdown) || !matches!(self.body, Body::Editor(_)) {
            return false;
        }
        let next = if p.shown == Shown::Side {
            Shown::Code
        } else {
            Shown::Side
        };
        self.set_shown(next, window, cx);
        true
    }

    fn attach(
        &mut self,
        view: PreviewView,
        shown: Shown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self._preview_subs.clear();
        let on_event = |d: &mut Document,
                        ev: &PreviewEvent,
                        window: &mut Window,
                        cx: &mut Context<Document>| match ev {
            PreviewEvent::DownloadTo => cx.emit(DocEvent::DownloadTo),
            PreviewEvent::OpenWithSystem => {
                open_with_system_app(&d.host, &d.path, d.client.clone(), window, cx)
            }
        };
        match &view {
            PreviewView::Image(v) => {
                self._preview_subs
                    .push(cx.observe(v, |_, _, cx| cx.notify()));
                self._preview_subs.push(
                    cx.subscribe_in(v, window, move |d, _, ev, w, cx| on_event(d, ev, w, cx)),
                );
            }
            PreviewView::Pdf(v) => {
                self._preview_subs
                    .push(cx.observe(v, |_, _, cx| cx.notify()));
                self._preview_subs.push(
                    cx.subscribe_in(v, window, move |d, _, ev, w, cx| on_event(d, ev, w, cx)),
                );
            }
            PreviewView::Media(v) => {
                self._preview_subs
                    .push(cx.observe(v, |_, _, cx| cx.notify()));
                self._preview_subs.push(
                    cx.subscribe_in(v, window, move |d, _, ev, w, cx| on_event(d, ev, w, cx)),
                );
            }
            PreviewView::Table(v) => {
                self._preview_subs
                    .push(cx.observe(v, |_, _, cx| cx.notify()));
            }
            PreviewView::Text(v) => {
                self._preview_subs
                    .push(cx.subscribe(v, |_, _, ev: &RenderedEvent, cx| match ev {
                        RenderedEvent::OpenInBrowser => cx.emit(DocEvent::OpenInBrowser),
                    }));
            }
        }
        self.preview = Some(Preview { view, shown });
    }

    /// Video / audio: the media card at once, no read.
    pub(super) fn open_media(
        &mut self,
        kind: PreviewKind,
        client: Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (host, path) = (self.host.clone(), self.path.clone());
        let video = kind == PreviewKind::Video;
        let view = cx.new(|cx| MediaView::new(&host, &path, Some(client), video, cx));
        self.body = Body::Preview;
        self.attach(PreviewView::Media(view), Shown::Rendered, window, cx);
        cx.emit(DocEvent::Loaded);
    }

    /// Image / PDF / CSV: the bytes (≤ 64 MiB) with progress.
    pub(super) fn load_bytes(
        &mut self,
        kind: PreviewKind,
        client: Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.path.clone();
        let progress = self.progress.clone();
        progress.set(0, 0);
        self.load_started = Instant::now();
        let (tx, rx) = tokio::sync::oneshot::channel();
        self._load = Some(Job::spawn(async move {
            let r = client
                .read_bytes(&path, PREVIEW_MAX, move |d, t| progress.set(d, t))
                .await;
            let _ = tx.send(r);
        }));
        // Redraw the progress bar while loading.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let loading = this
                    .update(cx, |d, cx| {
                        let l = matches!(d.body, Body::Loading);
                        if l {
                            cx.notify();
                        }
                        l
                    })
                    .unwrap_or(false);
                if !loading {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update_in(cx, |d, window, cx| {
                d._load = None;
                match result {
                    Ok(ReadFile::Skipped { size, .. }) => {
                        d.body = Body::Summary { binary: true, size };
                    }
                    Ok(ReadFile::Content(c)) => d.bytes_loaded(kind, c, window, cx),
                    Err(divider_client::Error::Rpc(e))
                        if e.code == divider_client::code::FS_NOT_FOUND =>
                    {
                        d.body = Body::Failed(format!(
                            "{} was not found on {}",
                            name_of(&d.path),
                            crate::remote::host_label(&d.host)
                        ));
                    }
                    Err(divider_client::Error::Rpc(e))
                        if e.code == divider_client::code::FS_CONFLICT =>
                    {
                        d.body = Body::Failed("Changed while reading".into());
                    }
                    Err(e) => d.body = Body::Failed(error_text(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn bytes_loaded(
        &mut self,
        kind: PreviewKind,
        c: FileContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let head = &c.bytes[..c.bytes.len().min(8192)];
        let name = self.name().to_owned();
        match confirm(kind, head) {
            Confirmed::NotValid { text } => {
                self.body = Body::NotValid {
                    title: format!("Not a valid {}", kind.noun()),
                    detail: "The content does not match the file's type.".into(),
                    text: text.then_some(c),
                };
            }
            Confirmed::Ok(PreviewKind::Image(_)) => {
                let view = cx.new(|cx| ImageView::raster(&name, c.bytes, cx));
                self.body = Body::Preview;
                self.attach(PreviewView::Image(view), Shown::Rendered, window, cx);
            }
            Confirmed::Ok(PreviewKind::Pdf) => {
                let view = cx.new(|cx| PdfView::new(&name, c.bytes, cx));
                self.body = Body::Preview;
                self.attach(PreviewView::Pdf(view), Shown::Rendered, window, cx);
            }
            Confirmed::Ok(PreviewKind::Csv { tsv }) => {
                let bytes = c.bytes.clone();
                let view = cx.new(|cx| TableView::new(&name, tsv, bytes, window, cx));
                if c.bytes.len() <= EDIT_MAX_BYTES {
                    // The Code side: 016's editor over the same bytes.
                    self.loaded(c, window, cx);
                } else {
                    self.body = Body::Preview;
                }
                self.attach(PreviewView::Table(view), Shown::Rendered, window, cx);
            }
            Confirmed::Ok(_) => self.loaded(c, window, cx),
        }
        cx.emit(DocEvent::Loaded);
    }

    /// "Open as text" on a file whose bytes are not its type.
    pub fn open_as_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Body::NotValid { text, .. } = &mut self.body else {
            return;
        };
        let Some(c) = text.take() else { return };
        self.kind = None;
        self.loaded(c, window, cx);
        cx.notify();
    }

    /// Markdown / HTML / SVG: the rendered side next to 016's body.
    pub(super) fn attach_text_preview(
        &mut self,
        text: &str,
        large: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = self.kind else { return };
        if self.preview.is_some() || text.len() as u64 > RENDER_TEXT_MAX {
            return;
        }
        let s = Settings::load().preview;
        let (view, shown) = match kind {
            PreviewKind::Markdown | PreviewKind::Html => {
                let html = kind == PreviewKind::Html;
                let dir = parent_of(&self.path).unwrap_or("").to_owned();
                let platform = platform_of(&self.path);
                let (host, client, registry) = (
                    self.host.clone(),
                    self.client.clone(),
                    self.registry.clone(),
                );
                let view = cx.new(|cx| {
                    RenderedView::new(html, text, &host, client, registry, &dir, platform, cx)
                });
                let shown = if large {
                    Shown::Rendered
                } else if html {
                    if s.html_view == HtmlView::Page {
                        Shown::Rendered
                    } else {
                        Shown::Code
                    }
                } else if s.markdown_side {
                    Shown::Side
                } else {
                    Shown::Code
                };
                (PreviewView::Text(view), shown)
            }
            PreviewKind::Svg => {
                let name = self.name().to_owned();
                let t = text.to_owned();
                (
                    PreviewView::Image(cx.new(|cx| ImageView::svg(&name, t, cx))),
                    Shown::Rendered,
                )
            }
            _ => return,
        };
        self.attach(view, shown, window, cx);
    }

    /// Editor → preview scroll sync (Side by side).
    pub(super) fn sync_scroll(
        &mut self,
        editor: &Entity<gpui_kit::component::input::EditorState>,
        cx: &mut Context<Self>,
    ) {
        let Some(Preview {
            view: PreviewView::Text(v),
            shown: Shown::Side,
        }) = &self.preview
        else {
            return;
        };
        let Some(top) = editor.read(cx).visible_row_range().map(|r| r.start) else {
            return;
        };
        let v = v.clone();
        v.update(cx, |v, cx| v.sync_to_line(top as u32, cx));
    }

    /// A preview fed by the buffer renders again after the pause.
    pub(super) fn schedule_refresh(&mut self, cx: &mut Context<Self>) {
        // A reload's own edit: the table reads the file's bytes instead (disk_reloaded).
        let table = matches!(
            self.preview,
            Some(Preview {
                view: PreviewView::Table(_),
                ..
            })
        );
        if !self.follows_buffer() || (table && self.quiet) {
            return;
        }
        let len = self.editor().map_or(0, |e| e.read(cx).text().len());
        let wait = crate::preview::markdown::debounce(len);
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |d, cx| d.refresh_now(cx));
        }));
    }

    fn follows_buffer(&self) -> bool {
        matches!(self.body, Body::Editor(_))
            && self.preview.as_ref().is_some_and(|p| match p.view {
                PreviewView::Text(_) => true,
                PreviewView::Image(_) => self.kind == Some(PreviewKind::Svg),
                // A read-only (lossy) buffer is not the file's text: the table keeps its
                // own decoding of the bytes.
                PreviewView::Table(_) => !self.read_only(),
                _ => false,
            })
    }

    fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.refresh = None;
        if !self.follows_buffer() {
            return;
        }
        if let Some(t) = self.buffer(cx) {
            self.refresh_with(t, cx);
        }
    }

    /// The preview takes `text` (the buffer, or a large file's new text).
    pub(super) fn refresh_with(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(p) = &self.preview else { return };
        match &p.view {
            PreviewView::Text(v) => v.update(cx, |v, cx| v.set_text(&text, cx)),
            PreviewView::Image(v) if self.kind == Some(PreviewKind::Svg) => {
                v.update(cx, |v, cx| v.set_text(text, cx))
            }
            PreviewView::Table(v) => v.update(cx, |v, cx| v.set_text(text, cx)),
            _ => {}
        }
    }

    /// The document's own file changed on disk: its pictures load again.
    pub(super) fn disk_reloaded(&mut self, cx: &mut Context<Self>) {
        match &self.preview {
            Some(Preview {
                view: PreviewView::Text(v),
                ..
            }) => v.update(cx, |v, cx| v.reload_images(cx)),
            Some(Preview {
                view: PreviewView::Table(v),
                ..
            }) => {
                let Some(client) = self.client.clone() else {
                    return;
                };
                let (v, path) = (v.downgrade(), self.path.clone());
                let rx = run(async move { client.read_bytes(&path, PREVIEW_MAX, |_, _| {}).await });
                cx.spawn(async move |_, cx| {
                    if let Ok(Ok(ReadFile::Content(c))) = rx.await {
                        let _ = v.update(cx, |v, cx| v.set_bytes(c.bytes, cx));
                    }
                })
                .detach();
            }
            _ => {}
        }
    }

    /// A preview-only body follows the file (contracts/desktop.md "Changes on disk").
    pub(super) fn preview_disk_changed(
        &mut self,
        client: Client,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = &self.preview else { return };
        if let PreviewView::Media(v) = &p.view {
            v.update(cx, |v, cx| v.probe(cx));
            return;
        }
        let path = self.path.clone();
        let rx = run(async move { client.read_bytes(&path, PREVIEW_MAX, |_, _| {}).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(r) = rx.await else { return };
            let _ = this.update(cx, |d, cx| {
                let Some(p) = &d.preview else { return };
                match r {
                    Ok(ReadFile::Content(c)) => {
                        d.disk_note = None;
                        match &p.view {
                            PreviewView::Image(v) => v.update(cx, |v, cx| v.set_bytes(c.bytes, cx)),
                            PreviewView::Pdf(v) => v.update(cx, |v, cx| v.set_bytes(c.bytes, cx)),
                            PreviewView::Table(v) => v.update(cx, |v, cx| v.set_bytes(c.bytes, cx)),
                            _ => {}
                        }
                    }
                    Ok(ReadFile::Skipped { size, .. }) => {
                        d.disk_note = Some(format!(
                            "Could not reload: the file is now {}",
                            human_size(size)
                        ));
                    }
                    Err(divider_client::Error::Rpc(e))
                        if e.code == divider_client::code::FS_NOT_FOUND =>
                    {
                        d.disk_note = Some("Deleted on disk".into());
                    }
                    Err(divider_client::Error::Disconnected) => {}
                    Err(e) => d.disk_note = Some(format!("Could not reload: {}", error_text(&e))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The bar over a preview-only body.
    pub fn preview_problem(&self, cx: &App) -> Option<String> {
        if !matches!(self.body, Body::Preview) {
            return None;
        }
        self.disk_note.clone().or_else(|| {
            self.preview
                .as_ref()
                .and_then(|p| p.view.reload_error(cx))
                .map(|e| format!("Could not reload: {e}"))
        })
    }

    /// While a preview loads: after the quiet time, the fraction and its words.
    pub fn loading(&self) -> Option<(f32, String)> {
        if !matches!(self.body, Body::Loading) || self.load_started.elapsed() < LOADING_QUIET {
            return None;
        }
        let (done, total) = self.progress.get();
        if total == 0 {
            return None;
        }
        Some((
            self.progress.percent(),
            format!("Loading {} of {}", human_size(done), human_size(total)),
        ))
    }

    /// The HTML page's server stops with the tab.
    pub(super) fn stop_serving(&mut self) {
        let Some(s) = self.served.take() else { return };
        s.forwarder.stop(s.remote);
        if let Some(client) = self.client.clone() {
            run(async move { client.serve_stop(s.id).await });
        }
    }
}
