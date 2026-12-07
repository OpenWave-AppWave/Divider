//! Preview views of the editor card (spec 022 contracts/desktop.md): the
//! image view (raster and SVG), the media card, the shared message block,
//! "Open with system app" and the `Preview` key context. The rules behind
//! them live in `crate::preview` (tested without GPUI).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use divider_client::{Client, Entry, MediaProbe, PosterPlan};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::files::explorer::name_of;
use crate::files::human_size;
use crate::keys::{self, PreviewKey};
use crate::preview::image::{Bounds as DecodeBounds, DecodeError, Note, Picture};
use crate::preview::zoom::{self, ZoomMode, ZoomState};
use crate::preview::{PLAY_CONFIRM, cache, media, openable_externally, svg};
use crate::remote::host_label;
use crate::ui::theme::{Look, TEXT_BODY, TEXT_SMALL, UI_FAMILY, hsla};

gpui_kit::actions!(
    divider_preview,
    [
        ZoomIn,
        ZoomOut,
        ZoomFit,
        ZoomActual,
        ToggleAnimation,
        GoToPage,
        CopyCells,
    ]
);

/// The `Preview` context keys (contracts/desktop.md "Keys").
pub fn key_bindings() -> Vec<KeyBinding> {
    let ctx = Some(keys::PREVIEW_CONTEXT);
    keys::PREVIEW
        .iter()
        .map(|(key, k)| match k {
            PreviewKey::ZoomIn => KeyBinding::new(key, ZoomIn, ctx),
            PreviewKey::ZoomOut => KeyBinding::new(key, ZoomOut, ctx),
            PreviewKey::Fit => KeyBinding::new(key, ZoomFit, ctx),
            PreviewKey::ActualSize => KeyBinding::new(key, ZoomActual, ctx),
            PreviewKey::ToggleAnimation => KeyBinding::new(key, ToggleAnimation, ctx),
            PreviewKey::GoToPage => KeyBinding::new(key, GoToPage, ctx),
            PreviewKey::TogglePreview => {
                KeyBinding::new(key, crate::ui::editor::TogglePreview, ctx)
            }
            PreviewKey::Copy => KeyBinding::new(key, CopyCells, ctx),
        })
        .collect()
}

/// What a preview asks its document for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewEvent {
    DownloadTo,
    OpenWithSystem,
}

/// A task on the client runtime, aborted when dropped (a closed tab cancels
/// its read, probe or copy).
pub struct Job(tokio::task::JoinHandle<()>);

impl Job {
    pub fn spawn(fut: impl Future<Output = ()> + Send + 'static) -> Job {
        Job(crate::remote::runtime().spawn(fut))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Bytes done of a total, written by the runtime and read by the UI.
#[derive(Clone, Default)]
pub struct Progress(Arc<(AtomicU64, AtomicU64)>);

impl Progress {
    pub fn set(&self, done: u64, total: u64) {
        self.0.0.store(done, Ordering::Relaxed);
        self.0.1.store(total, Ordering::Relaxed);
    }

    pub fn get(&self) -> (u64, u64) {
        (
            self.0.0.load(Ordering::Relaxed),
            self.0.1.load(Ordering::Relaxed),
        )
    }

    /// 0–100.
    pub fn percent(&self) -> f32 {
        let (d, t) = self.get();
        if t == 0 {
            0.0
        } else {
            (d as f64 / t as f64 * 100.0) as f32
        }
    }
}

/// A centred message: a 13 px line, a muted 12 px second line, buttons below.
pub fn message(
    title: impl Into<SharedString>,
    detail: Option<String>,
    buttons: Vec<AnyElement>,
    look: &Look,
) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .p(px(16.))
        .font_family(UI_FAMILY)
        .child(
            div()
                .text_size(px(TEXT_BODY))
                .text_color(look.text)
                .child(title.into()),
        )
        .when_some(detail, |el, d| {
            el.child(
                div()
                    .max_w(px(560.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .text_center()
                    .child(d),
            )
        })
        .when(!buttons.is_empty(), |el| {
            el.child(h_flex().pt(px(6.)).gap(px(8.)).children(buttons))
        })
        .into_any_element()
}

/// Records the bounds of the element it is laid over; a change redraws.
pub fn recorder(cell: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(
        move |b, window, _| {
            if cell.get() != b {
                cell.set(b);
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

// ----- open with system app ---------------------------------------------------------------------

/// The notification body of a copy to the PC.
struct CopyNote {
    name: String,
    progress: Progress,
}

impl Render for CopyNote {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        format!(
            "Copying {} to your PC… {} %",
            self.name,
            self.progress.percent().round() as u32
        )
    }
}

/// The notification type of copies to the PC.
struct SystemOpen;

/// `⋯ › Open with system app` (FR-030): `ensure_local` with progress in a
/// notification (Cancel removes the partial copy), then the PC's handler.
pub fn open_with_system_app(
    host: &str,
    path: &str,
    client: Option<Client>,
    window: &mut Window,
    cx: &mut App,
) {
    let name = name_of(path).to_owned();
    if !openable_externally(&name) {
        return;
    }
    let Some(client) = client else {
        window.push_notification(
            Notification::warning(format!("{} is not connected", host_label(host))),
            cx,
        );
        return;
    };
    let progress = Progress::default();
    let note = cx.new(|_| CopyNote {
        name: name.clone(),
        progress: progress.clone(),
    });
    let key = SharedString::from(format!("{host}\u{0}{path}"));
    let (h, p, sink) = (host.to_owned(), path.to_owned(), progress.clone());
    let job = crate::remote::runtime().spawn(async move {
        cache::ensure_local(&client, &cache::root(), &h, &p, move |d, t| sink.set(d, t)).await
    });
    let abort = job.abort_handle();
    let body = note.clone();
    let cancel_key = key.clone();
    window.push_notification(
        Notification::new()
            .id1::<SystemOpen>(key.clone())
            .autohide(false)
            .content(move |_, _, _| body.clone().into_any_element())
            .action(move |_, _, _| {
                let (abort, key) = (abort.clone(), cancel_key.clone());
                Button::new("system-open-cancel")
                    .ghost()
                    .small()
                    .label("Cancel")
                    .on_click(move |_, window, cx| {
                        abort.abort();
                        window.remove_notification1::<SystemOpen>(key.clone(), cx);
                    })
            }),
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            while !job.is_finished() {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                note.update(cx, |_, cx| cx.notify());
            }
            let result = job.await;
            let _ = cx.update(|window, cx| {
                window.remove_notification1::<SystemOpen>(key.clone(), cx);
                match result {
                    Ok(Ok(file)) => cx.open_with_system(&file),
                    Ok(Err(e)) => window.push_notification(
                        Notification::warning(format!("{name} was not opened: {e}")),
                        cx,
                    ),
                    // Cancelled.
                    Err(_) => {}
                }
            });
        })
        .detach();
}

// ----- image view ---------------------------------------------------------------------------------

/// A decoded picture as GPU images.
struct Pic {
    image: Arc<RenderImage>,
    /// Frame 0 alone, for Stop (animated pictures only).
    still: Option<Arc<RenderImage>>,
    /// Real (upright) size in image pixels.
    size: (u32, u32),
    label: &'static str,
    notes: Vec<Note>,
    alpha: bool,
    /// SVG: the raster scale (device px per CSS px).
    scale: f32,
}

impl Pic {
    fn of(p: Picture, scale: f32) -> Pic {
        let alpha = p.frames.first().is_some_and(|f| {
            f.buffer()
                .as_raw()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[3] < 255)
        });
        let still = (p.frames.len() > 1).then(|| {
            Arc::new(RenderImage::new(vec![image::Frame::new(
                p.frames[0].buffer().clone(),
            )]))
        });
        Pic {
            image: Arc::new(RenderImage::new(p.frames)),
            still,
            size: p.size,
            label: p.label,
            notes: p.notes,
            alpha,
            scale,
        }
    }

    fn release(self, cx: &mut App) {
        cx.drop_image(self.image, None);
        if let Some(s) = self.still {
            cx.drop_image(s, None);
        }
    }
}

/// SVG renders slower than this are dropped (contracts/desktop.md "Image view").
const SVG_BUDGET: Duration = Duration::from_secs(5);
/// Zooming settles this long before an SVG renders again.
const SVG_SETTLE: Duration = Duration::from_millis(150);

/// Raster images and SVG drawings: fit / actual size / percent, anchored
/// zoom, pan, animation Stop/Play.
pub struct ImageView {
    name: String,
    file_size: u64,
    focus: FocusHandle,
    svg: Option<SvgState>,
    pic: Option<Pic>,
    /// Real size: the picture's, or the SVG's intrinsic size.
    size: Option<(u32, u32)>,
    error: Option<(String, String)>,
    /// A reload failed; the old picture stays.
    reload_error: Option<String>,
    zoom: ZoomState,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    percent: f32,
    playing: bool,
    drag: Option<Point<Pixels>>,
    revision: u64,
    _decode: Option<Task<()>>,
}

struct SvgState {
    tree: Option<Arc<usvg::Tree>>,
    /// The raster scale asked for last.
    want: f32,
    _render: Option<Task<()>>,
}

impl EventEmitter<PreviewEvent> for ImageView {}

impl Focusable for ImageView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ImageView {
    fn empty(name: &str, file_size: u64, svg: bool, cx: &mut Context<Self>) -> Self {
        cx.on_release(|v: &mut ImageView, cx| {
            if let Some(p) = v.pic.take() {
                p.release(cx);
            }
        })
        .detach();
        Self {
            name: name.to_owned(),
            file_size,
            focus: cx.focus_handle(),
            svg: svg.then_some(SvgState {
                tree: None,
                want: 0.0,
                _render: None,
            }),
            pic: None,
            size: None,
            error: None,
            reload_error: None,
            zoom: ZoomState::default(),
            bounds: Rc::default(),
            percent: 100.0,
            playing: !Look::get(cx).reduced_motion,
            drag: None,
            revision: 0,
            _decode: None,
        }
    }

    /// A raster image from its bytes (decoded off the UI thread).
    pub fn raster(name: &str, bytes: Vec<u8>, cx: &mut Context<Self>) -> Self {
        let mut v = Self::empty(name, bytes.len() as u64, false, cx);
        v.set_bytes(bytes, cx);
        v
    }

    /// An SVG drawing from its text.
    pub fn svg(name: &str, text: String, cx: &mut Context<Self>) -> Self {
        let mut v = Self::empty(name, text.len() as u64, true, cx);
        v.set_text(text, cx);
        v
    }

    /// New raster bytes (a reload keeps the zoom; a failure keeps the old picture).
    pub fn set_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.file_size = bytes.len() as u64;
        self.revision += 1;
        let rev = self.revision;
        let task = cx.background_spawn(async move {
            crate::preview::image::decode(&bytes, &DecodeBounds::default()).map(|p| Pic::of(p, 1.0))
        });
        self._decode = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.revision != rev {
                    return;
                }
                match result {
                    Ok(pic) => {
                        v.size = Some(pic.size);
                        v.replace(pic, cx);
                        v.error = None;
                        v.reload_error = None;
                    }
                    Err(e) if v.pic.is_some() => v.reload_error = Some(e.lines().1),
                    Err(e) => v.error = Some(decode_lines(&e)),
                }
                cx.notify();
            });
        }));
    }

    /// New SVG text (the file, or the editor buffer after the pause).
    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.file_size = text.len() as u64;
        self.revision += 1;
        let rev = self.revision;
        let task = cx.background_spawn(async move {
            let opts = svg::options(svg::system_fonts());
            svg::parse(text.as_bytes(), &opts).map(Arc::new)
        });
        self._decode = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.revision != rev {
                    return;
                }
                let Some(s) = v.svg.as_mut() else { return };
                match result {
                    Ok(tree) => {
                        let (w, h) = svg::intrinsic(&tree);
                        v.size = Some((w.round().max(1.0) as u32, h.round().max(1.0) as u32));
                        s.tree = Some(tree);
                        // Render again at the current zoom.
                        s.want = 0.0;
                        v.error = None;
                        v.reload_error = None;
                    }
                    Err(e) if v.pic.is_some() => v.reload_error = Some(e),
                    Err(e) => v.error = Some(("Could not draw this SVG".into(), e)),
                }
                cx.notify();
            });
        }));
    }

    fn replace(&mut self, pic: Pic, cx: &mut App) {
        if let Some(old) = self.pic.replace(pic) {
            old.release(cx);
        }
    }

    /// Renders the SVG again at `scale` once zooming settled.
    fn schedule_svg(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(s) = self.svg.as_mut() else { return };
        let Some(tree) = s.tree.clone() else { return };
        s.want = scale;
        let first = self.pic.is_none();
        s._render = Some(cx.spawn(async move |this, cx| {
            if !first {
                cx.background_executor().timer(SVG_SETTLE).await;
            }
            let render = cx
                .background_executor()
                .spawn(async move { svg::render(&tree, scale, 8192) });
            let timer = cx.background_executor().timer(SVG_BUDGET);
            let result = smol::future::or(async { Some(render.await) }, async {
                timer.await;
                None
            })
            .await;
            let _ = this.update(cx, |v, cx| {
                match result {
                    Some(Ok(p)) => {
                        v.replace(Pic::of(p, scale), cx);
                        v.error = None;
                    }
                    Some(Err(e)) => v.error = Some(("Could not draw this SVG".into(), e)),
                    None => {
                        v.error = Some((
                            "Could not draw this SVG".into(),
                            "took longer than 5 seconds".into(),
                        ))
                    }
                }
                cx.notify();
            });
        }));
    }

    pub fn reload_error(&self) -> Option<&str> {
        self.reload_error.as_deref()
    }

    fn view_size(&self) -> (f32, f32) {
        let b = self.bounds.get();
        (f32::from(b.size.width), f32::from(b.size.height))
    }

    fn center(&self) -> (f32, f32) {
        let (w, h) = self.view_size();
        (w / 2.0, h / 2.0)
    }

    fn zoom_to(
        &mut self,
        percent: f32,
        anchor: (f32, f32),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(size) = self.size else { return };
        let sf = window.scale_factor();
        self.zoom = zoom::zoom_at(&self.zoom, percent, anchor, size, self.view_size(), sf);
        cx.notify();
    }

    fn step(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = zoom::step(self.percent, up);
        let c = self.center();
        self.zoom_to(next, c, window, cx);
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        self.zoom = ZoomState::default();
        cx.notify();
    }

    fn actual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.center();
        self.zoom_to(100.0, c, window, cx);
        self.zoom.mode = ZoomMode::Actual;
    }

    fn animated(&self) -> bool {
        self.pic.as_ref().is_some_and(|p| p.still.is_some())
    }

    fn toggle_animation(&mut self, cx: &mut Context<Self>) {
        if self.animated() {
            self.playing = !self.playing;
            cx.notify();
        }
    }

    fn pan(&mut self, dx: f32, dy: f32, window: &Window, cx: &mut Context<Self>) {
        let Some(size) = self.size else { return };
        let sf = window.scale_factor();
        self.zoom = zoom::pan_by(&self.zoom, (dx, dy), size, self.view_size(), sf);
        cx.notify();
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.platform || m.alt {
            return;
        }
        let (_, h) = self.view_size();
        let (dx, dy) = match e.keystroke.key.as_str() {
            "left" => (40.0, 0.0),
            "right" => (-40.0, 0.0),
            "up" => (0.0, 40.0),
            "down" => (0.0, -40.0),
            "pageup" => (0.0, h),
            "pagedown" => (0.0, -h),
            "home" => (f32::MAX / 4.0, f32::MAX / 4.0),
            "end" => (-f32::MAX / 4.0, -f32::MAX / 4.0),
            _ => return,
        };
        self.pan(dx, dy, window, cx);
        cx.stop_propagation();
    }

    fn wheel(&mut self, e: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = e.delta.pixel_delta(px(20.));
        if e.modifiers.control || e.modifiers.platform {
            let dy = f32::from(delta.y);
            if dy == 0.0 {
                return;
            }
            let origin = self.bounds.get().origin;
            let anchor = (
                f32::from(e.position.x - origin.x),
                f32::from(e.position.y - origin.y),
            );
            let next = zoom::step(self.percent, dy > 0.0);
            self.zoom_to(next, anchor, window, cx);
        } else if e.modifiers.shift {
            self.pan(f32::from(delta.y), 0.0, window, cx);
        } else {
            self.pan(f32::from(delta.x), f32::from(delta.y), window, cx);
        }
        cx.stop_propagation();
    }

    /// The path bar's facts (contracts/desktop.md "Path bar").
    pub fn facts(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some((w, h)) = self.size {
            out.push(format!("{w} × {h} px"));
        }
        out.push(
            self.pic
                .as_ref()
                .map_or(if self.svg.is_some() { "SVG" } else { "" }, |p| p.label)
                .to_owned(),
        );
        out.push(human_size(self.file_size));
        if self.size.is_some() {
            let mut z = zoom::label(self.percent);
            if let Some(p) = &self.pic {
                if self.svg.is_none() && p.notes.contains(&Note::Reduced) {
                    z.push_str(" · shown reduced");
                }
                if p.notes.contains(&Note::FirstFrameOnly) {
                    z.push_str(" · first frame only");
                }
            }
            out.push(z);
        }
        out.retain(|s| !s.is_empty());
        out
    }

    /// The path bar's zoom and animation buttons.
    pub fn controls(view: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let v = view.read(cx);
        if v.size.is_none() {
            return Vec::new();
        }
        let button = |id: &'static str, label: &'static str, tip: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .tooltip(tip)
                .accessibility_label(tip.split(" (").next().unwrap_or(tip))
        };
        let (a, b, c, d, e) = (
            view.clone(),
            view.clone(),
            view.clone(),
            view.clone(),
            view.clone(),
        );
        let mut out = vec![
            button("image-zoom-out", "−", "Zoom out (Ctrl+-)")
                .on_click(move |_, w, cx| a.update(cx, |v, cx| v.step(false, w, cx)))
                .into_any_element(),
            button("image-zoom-in", "+", "Zoom in (Ctrl+=)")
                .on_click(move |_, w, cx| b.update(cx, |v, cx| v.step(true, w, cx)))
                .into_any_element(),
            button("image-fit", "Fit", "Fit to window (Ctrl+0)")
                .selected(v.zoom.mode == ZoomMode::Fit)
                .on_click(move |_, _, cx| c.update(cx, |v, cx| v.fit(cx)))
                .into_any_element(),
            button("image-actual", "1:1", "Actual size (Ctrl+1)")
                .selected(v.zoom.mode == ZoomMode::Actual)
                .on_click(move |_, w, cx| d.update(cx, |v, cx| v.actual(w, cx)))
                .into_any_element(),
        ];
        if v.animated() {
            let (label, tip) = if v.playing {
                ("Stop", "Stop the animation (Space)")
            } else {
                ("Play", "Play the animation (Space)")
            };
            out.push(
                button("image-animation", label, tip)
                    .on_click(move |_, _, cx| e.update(cx, |v, cx| v.toggle_animation(cx)))
                    .into_any_element(),
            );
        }
        out
    }
}

fn decode_lines(e: &DecodeError) -> (String, String) {
    e.lines()
}

/// Neutral 8 px squares over `rect` ∩ `clip` (transparent pictures only).
fn checkerboard(rect: Bounds<Pixels>, look: &Look) -> impl IntoElement {
    let (a, b) = (
        hsla(look.tokens.raised, 1.0),
        hsla(look.tokens.content, 1.0),
    );
    canvas(
        |_, _, _| {},
        move |clip, _, window, _| {
            let Some(area) = clip.intersect(&rect).non_empty() else {
                return;
            };
            window.paint_quad(fill(area, a));
            const SQ: f32 = 8.0;
            let (ox, oy) = (f32::from(rect.origin.x), f32::from(rect.origin.y));
            let x0 = ((f32::from(area.origin.x) - ox) / SQ).floor() as i64;
            let y0 = ((f32::from(area.origin.y) - oy) / SQ).floor() as i64;
            let x1 = ((f32::from(area.right()) - ox) / SQ).ceil() as i64;
            let y1 = ((f32::from(area.bottom()) - oy) / SQ).ceil() as i64;
            for y in y0..y1 {
                for x in x0..x1 {
                    if (x + y) % 2 == 0 {
                        continue;
                    }
                    let sq = Bounds::new(
                        point(px(ox + x as f32 * SQ), px(oy + y as f32 * SQ)),
                        size(px(SQ), px(SQ)),
                    );
                    if let Some(s) = sq.intersect(&area).non_empty() {
                        window.paint_quad(fill(s, b));
                    }
                }
            }
        },
    )
    .absolute()
    .size_full()
}

trait NonEmpty: Sized {
    fn non_empty(self) -> Option<Self>;
}

impl NonEmpty for Bounds<Pixels> {
    fn non_empty(self) -> Option<Self> {
        (self.size.width > px(0.) && self.size.height > px(0.)).then_some(self)
    }
}

impl Render for ImageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let sf = window.scale_factor();
        let view = self.view_size();
        let mut picture: Option<(Bounds<Pixels>, Arc<RenderImage>, bool)> = None;
        if let Some(size) = self.size
            && view.0 > 0.0
        {
            self.percent = zoom::effective_percent(&self.zoom, size, view, sf);
            // SVG: rasterise at the shown scale once zooming settles.
            let want = self.percent / 100.0;
            let stale = self.svg.as_ref().is_some_and(|s| {
                s.tree.is_some()
                    && (s.want - want).abs() > want * 0.01
                    && self
                        .pic
                        .as_ref()
                        .is_none_or(|p| (p.scale - want).abs() > want * 0.01)
            });
            if stale {
                self.schedule_svg(want, cx);
            }
            if let Some(p) = &self.pic {
                let (w, h) = zoom::shown_size(size, self.percent, sf);
                let (x, y) = zoom::clamp_pan(&self.zoom, size, view, sf);
                let origin = self.bounds.get().origin;
                let rect = Bounds::new(
                    point(origin.x + px(x), origin.y + px(y)),
                    gpui_kit::size(px(w), px(h)),
                );
                let image = match (&p.still, self.playing) {
                    (Some(still), false) => still.clone(),
                    _ => p.image.clone(),
                };
                picture = Some((rect, image, p.alpha));
            }
        }
        let larger = picture.as_ref().is_some_and(|(r, _, _)| {
            f32::from(r.size.width) > view.0 + 0.5 || f32::from(r.size.height) > view.1 + 0.5
        });
        let label = match (self.size, &self.pic) {
            (Some((w, h)), Some(p)) => format!("{}, {w} × {h} px, {}", self.name, p.label),
            _ => self.name.clone(),
        };
        div()
            .id("image-view")
            .key_context(keys::PREVIEW_CONTEXT)
            .track_focus(&self.focus)
            .role(Role::Image)
            .aria_label(label)
            .size_full()
            .relative()
            .overflow_hidden()
            .when(larger, |d| {
                if self.drag.is_some() {
                    d.cursor_grabbing()
                } else {
                    d.cursor_grab()
                }
            })
            .on_action(cx.listener(|v, _: &ZoomIn, w, cx| v.step(true, w, cx)))
            .on_action(cx.listener(|v, _: &ZoomOut, w, cx| v.step(false, w, cx)))
            .on_action(cx.listener(|v, _: &ZoomFit, _, cx| v.fit(cx)))
            .on_action(cx.listener(|v, _: &ZoomActual, w, cx| v.actual(w, cx)))
            .on_action(cx.listener(|v, _: &ToggleAnimation, _, cx| v.toggle_animation(cx)))
            .on_key_down(cx.listener(Self::key_down))
            .on_scroll(cx.listener(Self::wheel))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, e: &MouseDownEvent, window, cx| {
                    window.focus(&v.focus, cx);
                    v.drag = Some(e.position);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, window, cx| {
                let Some(last) = v.drag else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    v.drag = None;
                    cx.notify();
                    return;
                }
                v.drag = Some(e.position);
                let d = e.position - last;
                v.pan(f32::from(d.x), f32::from(d.y), window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.drag = None;
                    cx.notify();
                }),
            )
            .child(recorder(self.bounds.clone()))
            .when_some(picture, |d, (rect, image, alpha)| {
                let origin = self.bounds.get().origin;
                d.when(alpha, |d| d.child(checkerboard(rect, &look))).child(
                    img(ImageSource::Render(image))
                        .absolute()
                        .left(rect.origin.x - origin.x)
                        .top(rect.origin.y - origin.y)
                        .w(rect.size.width)
                        .h(rect.size.height),
                )
            })
            .when_some(self.error.clone(), |d, (title, detail)| {
                let too_large = title.starts_with("Too large");
                let buttons = if too_large {
                    vec![
                        Button::new("image-download")
                            .small()
                            .label("Download to…")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::DownloadTo)))
                            .into_any_element(),
                        Button::new("image-system")
                            .small()
                            .ghost()
                            .label("Open with system app")
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::OpenWithSystem)),
                            )
                            .into_any_element(),
                    ]
                } else if self.svg.is_none() {
                    vec![
                        Button::new("image-download")
                            .small()
                            .label("Download to…")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::DownloadTo)))
                            .into_any_element(),
                    ]
                } else {
                    Vec::new()
                };
                d.child(message(title, Some(detail), buttons, &look))
            })
    }
}

// ----- media card -------------------------------------------------------------------------------

enum MediaState {
    Probing,
    Ready(Box<MediaProbe>),
    NoTool,
    Old,
    Failed(String),
}

enum Play {
    Idle,
    Opening,
    Downloading,
    Failed(String),
}

/// Video and audio: details and a poster from the host, Play through the
/// preview cache (contracts/desktop.md "Media card").
pub struct MediaView {
    host: String,
    path: String,
    client: Option<Client>,
    video: bool,
    focus: FocusHandle,
    state: MediaState,
    stat: Option<Entry>,
    poster: Option<Arc<RenderImage>>,
    poster_note: Option<String>,
    play: Play,
    progress: Progress,
    _probe: Option<Job>,
    _play: Option<Task<()>>,
}

impl EventEmitter<PreviewEvent> for MediaView {}

impl Focusable for MediaView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MediaView {
    pub fn new(
        host: &str,
        path: &str,
        client: Option<Client>,
        video: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|v: &mut MediaView, cx| {
            if let Some(p) = v.poster.take() {
                cx.drop_image(p, None);
            }
        })
        .detach();
        let mut v = Self {
            host: host.to_owned(),
            path: path.to_owned(),
            client,
            video,
            focus: cx.focus_handle(),
            state: MediaState::Probing,
            stat: None,
            poster: None,
            poster_note: None,
            play: Play::Idle,
            progress: Progress::default(),
            _probe: None,
            _play: None,
        };
        v.probe(cx);
        v
    }

    /// `fs_stat` and (when the host has `media`) `media_probe` in parallel.
    pub fn probe(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            self.state = MediaState::Failed(format!("{} is not connected", host_label(&self.host)));
            return;
        };
        let path = self.path.clone();
        let (tx, rx) = smol::channel::bounded(1);
        self._probe = Some(Job::spawn(async move {
            let stat = client.fs_stat(std::slice::from_ref(&path));
            let probe = async {
                if client.has_media() {
                    Some(client.media_probe(&path, true).await)
                } else {
                    None
                }
            };
            let (stat, probe) = tokio::join!(stat, probe);
            let _ = tx
                .send((stat.ok().and_then(|mut s| s.pop().flatten()), probe))
                .await;
        }));
        cx.spawn(async move |this, cx| {
            let Ok((stat, probe)) = rx.recv().await else {
                return;
            };
            let poster = probe
                .as_ref()
                .and_then(|p| p.as_ref().ok())
                .and_then(|p| p.poster.clone());
            let decoded = match poster {
                Some(bytes) => {
                    cx.background_executor()
                        .spawn(async move {
                            crate::preview::image::decode(&bytes, &DecodeBounds::default())
                                .ok()
                                .map(|p| Arc::new(RenderImage::new(p.frames)))
                        })
                        .await
                }
                None => None,
            };
            let _ = this.update(cx, |v, cx| {
                v.stat = stat;
                v.state = match probe {
                    None => MediaState::Old,
                    Some(Ok(p)) => {
                        v.poster_note = match (&p.poster_error, p.info.poster) {
                            (_, PosterPlan::NoTool) => Some(format!(
                                "Install ffmpeg on {} for a preview frame.",
                                host_label(&v.host)
                            )),
                            _ => None,
                        };
                        MediaState::Ready(Box::new(p))
                    }
                    Some(Err(divider_client::Error::Rpc(e)))
                        if e.code == divider_client::code::MEDIA_NO_TOOL =>
                    {
                        MediaState::NoTool
                    }
                    Some(Err(divider_client::Error::Rpc(e)))
                        if e.code == divider_client::code::MEDIA_UNSUPPORTED =>
                    {
                        MediaState::Old
                    }
                    Some(Err(e)) => MediaState::Failed(crate::ports::error_text(&e)),
                };
                if let Some(old) = std::mem::replace(&mut v.poster, decoded) {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn size(&self) -> Option<u64> {
        match &self.state {
            MediaState::Ready(p) => Some(p.info.size),
            _ => self.stat.as_ref().map(|s| s.size),
        }
    }

    /// The copy in the preview cache, when it is there and current.
    fn cached(&self) -> bool {
        let Some(s) = &self.stat else { return false };
        let name = name_of(&self.path);
        let dir = cache::root().join(cache::key(&self.host, &self.path, s.size, s.mtime_ms));
        let file = dir.join(cache::safe_name(name, cfg!(windows)));
        std::fs::metadata(file).is_ok_and(|m| m.len() == s.size)
    }

    /// The path bar's facts: `1:02:03 · 412 MB`.
    pub fn facts(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let MediaState::Ready(p) = &self.state
            && let Some(d) = p.info.duration_ms
        {
            out.push(media::duration_label(d));
        }
        if let Some(s) = self.size() {
            out.push(human_size(s));
        }
        out
    }

    fn play_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self.size().unwrap_or(0);
        if size > PLAY_CONFIRM && !self.cached() {
            let me = cx.entity().downgrade();
            crate::ui::editor::confirm(
                window,
                cx,
                format!("Download {} to play it?", human_size(size)),
                format!(
                    "{} is copied from {} to your PC first.",
                    name_of(&self.path),
                    host_label(&self.host)
                ),
                vec![
                    (
                        "Cancel",
                        crate::ui::editor::Style::Plain,
                        Rc::new(|_, _| {}),
                    ),
                    (
                        "Download and play",
                        crate::ui::editor::Style::Primary,
                        Rc::new(move |_, cx| {
                            let _ = me.update(cx, |v, cx| v.start_play(cx));
                        }),
                    ),
                ],
            );
            return;
        }
        self.start_play(cx);
    }

    fn start_play(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let (host, path) = (self.host.clone(), self.path.clone());
        let sink = self.progress.clone();
        sink.set(0, self.size().unwrap_or(0));
        self.play = if self.cached() {
            Play::Opening
        } else {
            Play::Downloading
        };
        let job = crate::remote::runtime().spawn(async move {
            cache::ensure_local(&client, &cache::root(), &host, &path, move |d, t| {
                sink.set(d, t)
            })
            .await
        });
        self._play = Some(cx.spawn(async move |this, cx| {
            let abort = job.abort_handle();
            // Dropping this task (Cancel, tab closed) aborts the copy.
            let _guard = AbortGuard(abort);
            while !job.is_finished() {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let result = job.await;
            let _ = this.update(cx, |v, cx| {
                v.play = match result {
                    Ok(Ok(file)) => {
                        cx.open_with_system(&file);
                        Play::Idle
                    }
                    Ok(Err(e)) => Play::Failed(e.to_string()),
                    Err(_) => Play::Idle,
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn cancel_play(&mut self, cx: &mut Context<Self>) {
        self._play = None;
        self.play = Play::Idle;
        cx.notify();
    }
}

struct AbortGuard(tokio::task::AbortHandle);

impl Drop for AbortGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Render for MediaView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let host = host_label(&self.host);
        let name = name_of(&self.path).to_owned();
        let size = self.size();
        let too_large = size.is_some_and(|s| s > cache::OPEN_MAX);
        let mut facts: Vec<(String, String)> = Vec::new();
        let mut note: Option<String> = None;
        match &self.state {
            MediaState::Ready(p) => {
                facts = media::facts(&p.info, self.video)
                    .into_iter()
                    .map(|(l, v)| (l.to_owned(), v))
                    .collect();
                note = self.poster_note.clone();
            }
            MediaState::Probing => {}
            other => {
                let kind = if self.video { "Video" } else { "Audio" };
                facts.push(("Type".into(), kind.into()));
                if let Some(s) = size {
                    facts.push(("Size".into(), human_size(s)));
                }
                note = Some(match other {
                    MediaState::NoTool => {
                        format!("Install ffmpeg on {host} to see details and a preview frame.")
                    }
                    MediaState::Old => format!("Details need a newer Divider on {host}."),
                    MediaState::Failed(why) => format!("Details unavailable: {why}."),
                    _ => String::new(),
                });
            }
        }
        let probing = matches!(self.state, MediaState::Probing);
        let reduced = look.reduced_motion;
        let picture = match &self.poster {
            Some(p) => {
                let s = p.size(0);
                let (w, h) = (s.width.0.max(1) as f32, s.height.0.max(1) as f32);
                let shown_w = w.min(640.);
                img(ImageSource::Render(p.clone()))
                    .w(px(shown_w))
                    .h(px(shown_w * h / w))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(look.edge_outer)
                    .into_any_element()
            }
            None => Icon::new(if self.video {
                gpui_kit::assets::IconName::Film
            } else {
                gpui_kit::assets::IconName::Music
            })
            .size(px(96.))
            .text_color(look.muted)
            .into_any_element(),
        };
        let facts_el = v_flex()
            .gap(px(4.))
            .children(facts.into_iter().map(|(l, v)| {
                h_flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .w(px(96.))
                            .flex_none()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child(l),
                    )
                    .child(div().text_size(px(TEXT_BODY)).child(v))
            }));
        let skeleton = v_flex().gap(px(8.)).w(px(320.)).children((0..4).map(|i| {
            let s = Skeleton::new()
                .h(px(12.))
                .w(px(if i % 2 == 0 { 320. } else { 220. }));
            // Reduce motion: a static placeholder.
            if reduced {
                div()
                    .h(px(12.))
                    .w(px(if i % 2 == 0 { 320. } else { 220. }))
                    .rounded(px(4.))
                    .bg(look.hover)
                    .into_any_element()
            } else {
                s.into_any_element()
            }
        }));
        let action: AnyElement = if too_large {
            v_flex()
                .items_center()
                .gap(px(6.))
                .child(
                    Button::new("media-download")
                        .primary()
                        .label("Download to…")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::DownloadTo))),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child("Too large to play from the cache"),
                )
                .into_any_element()
        } else {
            match &self.play {
                Play::Downloading => {
                    let (d, t) = self.progress.get();
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(div().text_size(px(TEXT_BODY)).child(format!(
                            "Downloading {} of {}",
                            human_size(d),
                            human_size(t)
                        )))
                        .child(
                            Button::new("media-cancel")
                                .ghost()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|v, _, _, cx| v.cancel_play(cx))),
                        )
                        .into_any_element()
                }
                Play::Opening => div()
                    .text_size(px(TEXT_BODY))
                    .text_color(look.muted)
                    .child("Opening…")
                    .into_any_element(),
                Play::Idle | Play::Failed(_) => {
                    let label = match size {
                        Some(s) if !self.cached() => format!("Play ({})", human_size(s)),
                        _ => "Play".to_owned(),
                    };
                    v_flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            Button::new("media-play")
                                .primary()
                                .label(label)
                                .disabled(self.client.is_none())
                                .on_click(cx.listener(|v, _, w, cx| v.play_clicked(w, cx))),
                        )
                        .when_some(
                            match &self.play {
                                Play::Failed(e) => Some(e.clone()),
                                _ => None,
                            },
                            |el, e| {
                                el.child(
                                    div()
                                        .text_size(px(TEXT_SMALL))
                                        .text_color(look.muted)
                                        .child(format!("Not played: {e}")),
                                )
                            },
                        )
                        .into_any_element()
                }
            }
        };
        div()
            .id("media-card")
            .key_context(keys::PREVIEW_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .font_family(UI_FAMILY)
            .child(
                v_flex()
                    .w_full()
                    .items_center()
                    .py(px(32.))
                    .px(px(16.))
                    .child(
                        v_flex()
                            .max_w(px(720.))
                            .items_center()
                            .gap(px(16.))
                            .child(picture)
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(name),
                            )
                            .child(if probing {
                                skeleton.into_any_element()
                            } else {
                                facts_el.into_any_element()
                            })
                            .when_some(note, |el, n| {
                                el.child(
                                    div()
                                        .text_size(px(TEXT_SMALL))
                                        .text_color(look.muted)
                                        .child(n),
                                )
                            })
                            .child(action),
                    ),
            )
    }
}
