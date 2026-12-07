//! The PDF view (spec 022 contracts/desktop.md "PDF"): a continuous page
//! list drawn by the document's worker thread (`preview::pdf::Worker`),
//! visible pages ± 1 at the shown scale, placeholders until a page arrives,
//! zoom, page keys and "Go to page".

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::v_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::*;

use crate::keys;
use crate::preview::pdf::{
    self, OpenError, PdfLayout, PdfZoom, Rendered, Worker, page_at, page_scale, parse_page,
    percent_of, visible_pages,
};
use crate::ui::preview::{GoToPage, PreviewEvent, ZoomActual, ZoomFit, ZoomIn, ZoomOut, message};
use crate::ui::theme::{Look, TEXT_SMALL, UI_FAMILY, overlay_dialog};

enum PdfState {
    Opening,
    Open { worker: Worker, layout: PdfLayout },
    Failed(OpenError),
}

enum PageImage {
    Ready {
        generation: u64,
        image: Arc<RenderImage>,
    },
    Failed,
}

/// A PDF document's pages.
pub struct PdfView {
    name: String,
    focus: FocusHandle,
    state: PdfState,
    zoom: PdfZoom,
    scroll: ScrollHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pages: HashMap<usize, PageImage>,
    /// Requests of the current scale; bumped when the scale changes.
    generation: u64,
    /// Device pixels per point of `generation`.
    device_scale: f32,
    wanted: Vec<usize>,
    requested: HashMap<usize, Instant>,
    page: usize,
    /// Page to show once a reopened document is laid out.
    restore: Option<usize>,
    reload_error: Option<String>,
    revision: u64,
    _open: Option<Task<()>>,
    _poll: Option<Task<()>>,
}

impl EventEmitter<PreviewEvent> for PdfView {}

impl Focusable for PdfView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PdfView {
    pub fn new(name: &str, bytes: Vec<u8>, cx: &mut Context<Self>) -> Self {
        cx.on_release(|v: &mut PdfView, cx| v.drop_pages(cx))
            .detach();
        let mut v = Self {
            name: name.to_owned(),
            focus: cx.focus_handle(),
            state: PdfState::Opening,
            zoom: PdfZoom::FitWidth,
            scroll: ScrollHandle::new(),
            bounds: Rc::default(),
            pages: HashMap::new(),
            generation: 0,
            device_scale: 0.0,
            wanted: Vec::new(),
            requested: HashMap::new(),
            page: 0,
            restore: None,
            reload_error: None,
            revision: 0,
            _open: None,
            _poll: None,
        };
        v.open(bytes, cx);
        v
    }

    fn drop_pages(&mut self, cx: &mut App) {
        for (_, p) in self.pages.drain() {
            if let PageImage::Ready { image, .. } = p {
                cx.drop_image(image, None);
            }
        }
    }

    /// Parses `bytes` on the worker thread.
    fn open(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.revision += 1;
        let rev = self.revision;
        let task = cx.background_spawn(async move { Worker::open(bytes) });
        self._open = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.revision != rev {
                    return;
                }
                match result {
                    Ok((worker, layout)) => {
                        v.drop_pages(cx);
                        v.requested.clear();
                        v.wanted.clear();
                        v.generation += 1;
                        v.device_scale = 0.0;
                        if let Some(p) = v.restore.take() {
                            v.restore = Some(p.min(layout.pages.len().saturating_sub(1)));
                        }
                        v.state = PdfState::Open { worker, layout };
                        v.reload_error = None;
                        v.poll(cx);
                    }
                    Err(e) if matches!(v.state, PdfState::Open { .. }) => {
                        v.reload_error = Some(match e {
                            OpenError::Encrypted => "the file is now password-protected".into(),
                            OpenError::Damaged(r) => r,
                        });
                    }
                    Err(e) => v.state = PdfState::Failed(e),
                }
                cx.notify();
            });
        }));
    }

    /// The file changed on disk: reopened, the page kept (clamped).
    pub fn set_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.restore = Some(self.page);
        self.open(bytes, cx);
    }

    pub fn reload_error(&self) -> Option<&str> {
        self.reload_error.as_deref()
    }

    /// Takes the worker's pages while any are asked for.
    fn poll(&mut self, cx: &mut Context<Self>) {
        self._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                let busy = this
                    .update(cx, |v, cx| {
                        let PdfState::Open { worker, .. } = &v.state else {
                            return false;
                        };
                        let got: Vec<Rendered> = worker.results.try_iter().collect();
                        let mut changed = !got.is_empty();
                        for r in got {
                            v.requested.remove(&r.request.page);
                            if r.request.generation != v.generation {
                                continue;
                            }
                            let page = match r.result {
                                Ok(b) => image::RgbaImage::from_raw(b.width, b.height, b.bgra)
                                    .map_or(PageImage::Failed, |buf| PageImage::Ready {
                                        generation: r.request.generation,
                                        image: Arc::new(RenderImage::new(vec![image::Frame::new(
                                            buf,
                                        )])),
                                    }),
                                Err(_) => PageImage::Failed,
                            };
                            if let Some(PageImage::Ready { image, .. }) =
                                v.pages.insert(r.request.page, page)
                            {
                                cx.drop_image(image, None);
                            }
                        }
                        // A page not drawn in time is shown as failed.
                        let late: Vec<usize> = v
                            .requested
                            .iter()
                            .filter(|(_, at)| at.elapsed() > pdf::PAGE_TIMEOUT)
                            .map(|(p, _)| *p)
                            .collect();
                        for p in late {
                            v.requested.remove(&p);
                            v.pages.insert(p, PageImage::Failed);
                            changed = true;
                        }
                        if changed {
                            cx.notify();
                        }
                        !v.requested.is_empty()
                    })
                    .unwrap_or(false);
                let pause = if busy { 30 } else { 250 };
                cx.background_executor()
                    .timer(Duration::from_millis(pause))
                    .await;
                if this.upgrade().is_none() {
                    return;
                }
            }
        }));
    }

    fn layout(&self) -> Option<&PdfLayout> {
        match &self.state {
            PdfState::Open { layout, .. } => Some(layout),
            _ => None,
        }
    }

    fn view_size(&self) -> (f32, f32) {
        let b = self.bounds.get();
        (f32::from(b.size.width), f32::from(b.size.height))
    }

    fn scale(&self) -> Option<f32> {
        let (w, h) = self.view_size();
        Some(page_scale(self.layout()?, self.zoom, w, h))
    }

    fn scroll_y(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }

    /// Zooms keeping the point at `anchor_y` (view px) in place.
    fn set_zoom(&mut self, zoom: PdfZoom, anchor_y: f32, cx: &mut Context<Self>) {
        let Some(old) = self.scale() else { return };
        self.zoom = zoom;
        let Some(new) = self.scale() else { return };
        let y = (self.scroll_y() + anchor_y) * new / old - anchor_y;
        let x = self.scroll.offset().x;
        self.scroll.set_offset(point(x, px(-y.max(0.0))));
        cx.notify();
    }

    fn step(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(s) = self.scale() else { return };
        let next = pdf::step(percent_of(s), up);
        let (_, h) = self.view_size();
        self.set_zoom(PdfZoom::Percent(next), h / 2.0, cx);
    }

    fn go_to(&mut self, page: usize, cx: &mut Context<Self>) {
        let (Some(layout), Some(scale)) = (self.layout(), self.scale()) else {
            return;
        };
        let (tops, _) = layout.tops(scale);
        let Some(top) = tops.get(page.min(tops.len().saturating_sub(1))) else {
            return;
        };
        let x = self.scroll.offset().x;
        self.scroll.set_offset(point(x, px(-top)));
        cx.notify();
    }

    fn page_count(&self) -> usize {
        self.layout().map_or(0, |l| l.pages.len())
    }

    fn key_down(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.platform || m.alt || m.shift {
            return;
        }
        let n = self.page_count();
        if n == 0 {
            return;
        }
        match e.keystroke.key.as_str() {
            "pagedown" => self.go_to((self.page + 1).min(n - 1), cx),
            "pageup" => self.go_to(self.page.saturating_sub(1), cx),
            "home" => self.go_to(0, cx),
            "end" => self.go_to(n - 1, cx),
            "down" | "up" => {
                let dy = if e.keystroke.key == "down" {
                    40.0
                } else {
                    -40.0
                };
                let o = self.scroll.offset();
                self.scroll
                    .set_offset(point(o.x, px(-(self.scroll_y() + dy).max(0.0))));
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn wheel(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !(e.modifiers.control || e.modifiers.platform) {
            return;
        }
        let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
        if dy == 0.0 {
            return;
        }
        let Some(s) = self.scale() else { return };
        let next = pdf::step(percent_of(s), dy > 0.0);
        let anchor = f32::from(e.position.y - self.bounds.get().origin.y);
        self.set_zoom(PdfZoom::Percent(next), anchor, cx);
        cx.stop_propagation();
    }

    /// Ctrl+G: "Go to page (1–M)".
    fn go_to_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.page_count();
        if n == 0 {
            return;
        }
        let me = cx.entity().downgrade();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(format!("1–{n}")));
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (input_ok, me) = (input.clone(), me.clone());
            overlay_dialog(dialog, cx)
                .title(format!("Go to page (1–{n})"))
                .w(px(320.))
                .child(Input::new(&input))
                .on_ok(move |_, _, cx| {
                    let value = input_ok.read(cx).value().to_string();
                    if let Some(p) = parse_page(&value, n) {
                        let _ = me.update(cx, |v, cx| v.go_to(p, cx));
                    }
                    true
                })
        });
    }

    /// `Page 3 of 100` · `125 %`.
    pub fn facts(&self) -> Vec<String> {
        let n = self.page_count();
        let Some(s) = self.scale() else {
            return Vec::new();
        };
        vec![
            format!("Page {} of {n}", self.page + 1),
            crate::preview::zoom::label(percent_of(s)),
        ]
    }

    pub fn controls(view: &Entity<Self>, cx: &App) -> Vec<AnyElement> {
        let v = view.read(cx);
        if v.layout().is_none() {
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
        vec![
            button("pdf-zoom-out", "−", "Zoom out (Ctrl+-)")
                .on_click(move |_, _, cx| a.update(cx, |v, cx| v.step(false, cx)))
                .into_any_element(),
            button("pdf-zoom-in", "+", "Zoom in (Ctrl+=)")
                .on_click(move |_, _, cx| b.update(cx, |v, cx| v.step(true, cx)))
                .into_any_element(),
            button("pdf-fit-width", "Fit width", "Fit width (Ctrl+0)")
                .selected(v.zoom == PdfZoom::FitWidth)
                .on_click(move |_, _, cx| {
                    c.update(cx, |v, cx| v.set_zoom(PdfZoom::FitWidth, 0.0, cx))
                })
                .into_any_element(),
            button("pdf-fit-page", "Fit page", "Fit page")
                .selected(v.zoom == PdfZoom::FitPage)
                .on_click(move |_, _, cx| {
                    d.update(cx, |v, cx| v.set_zoom(PdfZoom::FitPage, 0.0, cx))
                })
                .into_any_element(),
            button("pdf-go-to", "Go to page…", "Go to page (Ctrl+G)")
                .on_click(move |_, w, cx| e.update(cx, |v, cx| v.go_to_page(w, cx)))
                .into_any_element(),
        ]
    }

    /// Asks the worker for the visible pages ± 1 at the shown scale.
    fn request(&mut self, range: std::ops::Range<usize>, device_scale: f32) {
        let PdfState::Open { worker, .. } = &self.state else {
            return;
        };
        if (device_scale - self.device_scale).abs() > self.device_scale * 0.01 {
            self.generation += 1;
            self.device_scale = device_scale;
            self.requested.clear();
        }
        let gen_now = self.generation;
        let missing: Vec<usize> = range
            .filter(|p| {
                !matches!(self.pages.get(p), Some(PageImage::Ready { generation, .. }) if *generation == gen_now)
                    && !matches!(self.pages.get(p), Some(PageImage::Failed))
            })
            .collect();
        if missing == self.wanted {
            return;
        }
        let now = Instant::now();
        for p in &missing {
            self.requested.entry(*p).or_insert(now);
        }
        self.wanted = missing.clone();
        worker.want(self.generation, device_scale, missing);
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let base = div()
            .id("pdf-view")
            .key_context(keys::PREVIEW_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .font_family(UI_FAMILY);
        match &self.state {
            PdfState::Opening => return base.into_any_element(),
            PdfState::Failed(e) => {
                let (title, detail) = match e {
                    OpenError::Encrypted => ("This PDF is password-protected".to_owned(), None),
                    OpenError::Damaged(r) => (format!("This PDF could not be opened: {r}"), None),
                };
                let buttons = vec![
                    Button::new("pdf-system")
                        .small()
                        .label("Open with system app")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::OpenWithSystem)))
                        .into_any_element(),
                    Button::new("pdf-download")
                        .small()
                        .ghost()
                        .label("Download to…")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::DownloadTo)))
                        .into_any_element(),
                ];
                return base
                    .child(message(title, detail, buttons, &look))
                    .into_any_element();
            }
            PdfState::Open { .. } => {}
        }
        let (w, h) = self.view_size();
        let sf = window.scale_factor();
        let layout = self
            .layout()
            .cloned()
            .unwrap_or(PdfLayout { pages: Vec::new() });
        let scale = page_scale(&layout, self.zoom, w, h);
        if let Some(p) = self.restore.take() {
            let (tops, _) = layout.tops(scale);
            if let Some(t) = tops.get(p) {
                self.scroll.set_offset(point(px(0.), px(-t)));
            }
        }
        let (tops, total) = layout.tops(scale);
        let scroll_y = self.scroll_y();
        let n = layout.pages.len();
        if h > 0.0 {
            let range = visible_pages(&layout, scale, scroll_y, h);
            self.page = page_at(&layout, scale, scroll_y, h).min(n.saturating_sub(1));
            self.request(range.clone(), scale * sf);
        }
        let range = if h > 0.0 {
            visible_pages(&layout, scale, scroll_y, h)
        } else {
            0..0
        };
        let widest = layout.pages.iter().map(|p| p.0 * scale).fold(0.0, f32::max);
        let content_w = (widest + 2.0 * pdf::GAP).max(w);
        let white = gpui_kit::white();
        let pages: Vec<AnyElement> = range
            .map(|i| {
                let (pw, ph) = (layout.pages[i].0 * scale, layout.pages[i].1 * scale);
                let left = (content_w - pw) / 2.0;
                let top = pdf::GAP + tops[i];
                let label = format!("Page {} of {n}", i + 1);
                let inner: AnyElement = match self.pages.get(&i) {
                    Some(PageImage::Ready { image, .. }) => img(ImageSource::Render(image.clone()))
                        .size_full()
                        .into_any_element(),
                    Some(PageImage::Failed) => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child("This page could not be drawn")
                        .into_any_element(),
                    None => div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(look.chip())
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(format!("Page {}", i + 1))
                        .into_any_element(),
                };
                div()
                    .id(("pdf-page", i))
                    .role(Role::Image)
                    .aria_label(label)
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(pw))
                    .h(px(ph))
                    .bg(white)
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(look.edge_outer)
                    .child(inner)
                    .into_any_element()
            })
            .collect();
        base.on_action(cx.listener(|v, _: &ZoomIn, _, cx| v.step(true, cx)))
            .on_action(cx.listener(|v, _: &ZoomOut, _, cx| v.step(false, cx)))
            .on_action(cx.listener(|v, _: &ZoomFit, _, cx| v.set_zoom(PdfZoom::FitWidth, 0.0, cx)))
            .on_action(
                cx.listener(|v, _: &ZoomActual, _, cx| {
                    v.set_zoom(PdfZoom::Percent(100.0), 0.0, cx)
                }),
            )
            .on_action(cx.listener(|v, _: &GoToPage, w, cx| v.go_to_page(w, cx)))
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, window, cx| window.focus(&v.focus, cx)),
            )
            .child(
                v_flex()
                    .id("pdf-scroll")
                    .aria_label(format!("{}, {n} pages", self.name))
                    .size_full()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .on_scroll(cx.listener(Self::wheel))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .w(px(content_w))
                            .h(px(total + 2.0 * pdf::GAP))
                            .children(pages),
                    ),
            )
            .child(crate::ui::preview::recorder(self.bounds.clone()))
            .into_any_element()
    }
}
