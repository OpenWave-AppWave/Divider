//! The rendered Markdown / simplified HTML view (spec 022 contracts/desktop.md
//! "Markdown", "HTML", "Links and images in documents"): gpui-kit's
//! `TextView` over the document text, pictures resolved on the document's
//! host (or the web, Markdown only) and decoded within the preview bounds,
//! links that open host files in Divider and web links in the browser.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use divider_client::{Client, HostPlatform, ReadFile};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::editor::model::OpenMode;
use crate::preview::image::{Bounds as DecodeBounds, decode};
use crate::preview::links::{ImageRef, LinkTarget, resolve_image, resolve_link};
use crate::preview::markdown::{BlockMap, block_for_line, block_map};
use crate::preview::{DOC_IMAGE_MAX, DOC_IMAGES, svg};
use crate::remote::host_label;
use crate::ui::editor::{EditorRegistry, OpenRequest};
use crate::ui::theme::{Look, TEXT_SMALL, UI_FAMILY};

/// What the rendered view asks its document for.
pub enum RenderedEvent {
    OpenInBrowser,
}

enum Slot {
    Pending,
    Ready(Arc<RenderImage>),
    Failed,
}

/// A document's pictures: at most `DOC_IMAGES` loads, each bounded.
struct Loader {
    client: Option<Client>,
    doc_dir: String,
    platform: HostPlatform,
    /// Web pictures load (the Markdown preview, research R18).
    web: bool,
    slots: Mutex<HashMap<String, Slot>>,
    started: AtomicUsize,
    view: Mutex<Option<WeakEntity<TextViewState>>>,
}

fn failed() -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    Some(Err(ImageCacheError::Asset("not shown".into())))
}

/// Bytes of a picture → a GPU image (raster or SVG, within the bounds).
fn picture(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head);
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    if trimmed.starts_with('<') {
        let opts = svg::options(svg::system_fonts());
        let tree = svg::parse(bytes, &opts).ok()?;
        let p = svg::render(&tree, 1.0, 8192).ok()?;
        return Some(Arc::new(RenderImage::new(p.frames)));
    }
    let p = decode(bytes, &DecodeBounds::default()).ok()?;
    Some(Arc::new(RenderImage::new(p.frames)))
}

/// A web picture fetched by the PC (research R18): http/https, 10 s,
/// ≤ 5 redirects, no credentials, ≤ 16 MiB.
fn fetch(url: &str) -> Option<Vec<u8>> {
    let after = url.split_once("://")?.1;
    let authority = after.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return None;
    }
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .max_redirects(5)
        .https_only(false)
        .build();
    let agent: ureq::Agent = config.into();
    let mut response = agent.get(url).call().ok()?;
    response
        .body_mut()
        .with_config()
        .limit(DOC_IMAGE_MAX)
        .read_to_vec()
        .ok()
}

impl Loader {
    fn get(
        self: &Arc<Self>,
        src: &str,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        {
            let slots = self.slots.lock().expect("slots");
            match slots.get(src) {
                Some(Slot::Ready(img)) => return Some(Ok(img.clone())),
                Some(Slot::Failed) => return failed(),
                Some(Slot::Pending) => return None,
                None => {}
            }
        }
        if self.started.fetch_add(1, Ordering::Relaxed) >= DOC_IMAGES {
            self.finish(src, None, cx);
            return failed();
        }
        let r = resolve_image(src, &self.doc_dir, self.platform, self.web);
        let bytes: Box<dyn Future<Output = Option<Vec<u8>>> + Send + Unpin> = match r {
            ImageRef::Host(path) => {
                let Some(client) = self.client.clone() else {
                    self.finish(src, None, cx);
                    return failed();
                };
                let (tx, rx) = tokio::sync::oneshot::channel();
                crate::remote::runtime().spawn(async move {
                    let r = client.read_bytes(&path, DOC_IMAGE_MAX, |_, _| {}).await;
                    let _ = tx.send(match r {
                        Ok(ReadFile::Content(c)) => Some(c.bytes),
                        _ => None,
                    });
                });
                Box::new(Box::pin(async move { rx.await.ok().flatten() }))
            }
            ImageRef::Data(b) => Box::new(Box::pin(async move { Some(b) })),
            ImageRef::Web(url) => Box::new(Box::pin(smol::unblock(move || fetch(&url)))),
            ImageRef::Blocked(_) => {
                self.finish(src, None, cx);
                return failed();
            }
        };
        self.slots
            .lock()
            .expect("slots")
            .insert(src.to_owned(), Slot::Pending);
        let (me, src) = (self.clone(), src.to_owned());
        cx.spawn(async move |cx| {
            let bytes = bytes.await;
            let img = match bytes {
                Some(b) => {
                    cx.background_executor()
                        .spawn(async move { picture(&b) })
                        .await
                }
                None => None,
            };
            cx.update(|cx| me.finish(&src, img, cx));
        })
        .detach();
        None
    }

    fn finish(&self, src: &str, img: Option<Arc<RenderImage>>, cx: &mut App) {
        let slot = img.map_or(Slot::Failed, Slot::Ready);
        self.slots
            .lock()
            .expect("slots")
            .insert(src.to_owned(), slot);
        let view = self.view.lock().expect("view").clone();
        if let Some(v) = view {
            let _ = v.update(cx, |s, cx| {
                s.invalidate_inline_layout(cx);
                cx.notify();
            });
        }
    }

    /// Forgets every picture (the document's file changed on disk).
    fn clear(&self, cx: &mut App) {
        let old: Vec<Slot> = self
            .slots
            .lock()
            .expect("slots")
            .drain()
            .map(|(_, s)| s)
            .collect();
        self.started.store(0, Ordering::Relaxed);
        for s in old {
            if let Slot::Ready(img) = s {
                cx.drop_image(img, None);
            }
        }
    }
}

/// The rendered side of a Markdown or HTML document.
pub struct RenderedView {
    state: Entity<TextViewState>,
    html: bool,
    host: String,
    client: Option<Client>,
    registry: WeakEntity<EditorRegistry>,
    doc_dir: String,
    platform: HostPlatform,
    loader: Arc<Loader>,
    map: BlockMap,
    block: usize,
}

impl EventEmitter<RenderedEvent> for RenderedView {}

impl RenderedView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        html: bool,
        text: &str,
        host: &str,
        client: Option<Client>,
        registry: WeakEntity<EditorRegistry>,
        doc_dir: &str,
        platform: HostPlatform,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| {
            if html {
                TextViewState::html(text, cx)
            } else {
                TextViewState::markdown(text, cx)
            }
        });
        let loader = Arc::new(Loader {
            client: client.clone(),
            doc_dir: doc_dir.to_owned(),
            platform,
            web: !html,
            slots: Mutex::default(),
            started: AtomicUsize::new(0),
            view: Mutex::new(Some(state.downgrade())),
        });
        let l = loader.clone();
        cx.on_release(move |_: &mut RenderedView, cx| l.clear(cx))
            .detach();
        Self {
            state,
            html,
            host: host.to_owned(),
            client,
            registry,
            doc_dir: doc_dir.to_owned(),
            platform,
            loader,
            map: if html {
                BlockMap::default()
            } else {
                block_map(text)
            },
            block: 0,
        }
    }

    /// The document text changed (typing after the pause, or a reload).
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.set_text(text, cx));
        if !self.html {
            self.map = block_map(text);
        }
        cx.notify();
    }

    /// The document's file changed on disk: pictures load again.
    pub fn reload_images(&mut self, cx: &mut Context<Self>) {
        self.loader.clear(cx);
        self.state.update(cx, |s, cx| {
            s.invalidate_inline_layout(cx);
            cx.notify();
        });
    }

    /// Editor → preview scroll sync: the block holding `top_line` at the top.
    pub fn sync_to_line(&mut self, top_line: u32, cx: &mut Context<Self>) {
        let block = block_for_line(&self.map, top_line);
        if block == self.block {
            return;
        }
        self.block = block;
        self.state.read(cx).list_state().scroll_to(ListOffset {
            item_ix: block,
            offset_in_item: px(0.),
        });
        self.state.update(cx, |_, cx| cx.notify());
    }

    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.read(cx).focus_handle().clone()
    }
}

impl Render for RenderedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let loader = self.loader.clone();
        let (dir, platform) = (self.doc_dir.clone(), self.platform);
        let (dir2, dir3) = (dir.clone(), dir.clone());
        let host = self.host.clone();
        let host_name = host_label(&self.host);
        let client = self.client.clone();
        let registry = self.registry.clone();
        let view = TextView::new(&self.state)
            .selectable(true)
            .scrollable(true)
            .image_source(move |uri: &SharedUri| {
                let (loader, src) = (loader.clone(), uri.to_string());
                ImageSource::Custom(Arc::new(move |_, cx| loader.get(&src, cx)))
            })
            .link(
                move |link, _| match resolve_link(&link.url, &dir, platform) {
                    LinkTarget::None => None,
                    _ => Some(link.clone()),
                },
            )
            .link_tooltip(move |url, window, cx| {
                let text = match resolve_link(url, &dir2, platform) {
                    LinkTarget::Host(p) => format!("Opens {p} on {host_name}"),
                    LinkTarget::External(u) => u,
                    LinkTarget::None => String::new(),
                };
                Tooltip::new(text).build(window, cx)
            })
            .on_link_click(
                move |url, _, _, cx| match resolve_link(url, &dir3, platform) {
                    LinkTarget::Host(path) => {
                        let request = OpenRequest {
                            host: host.clone(),
                            path,
                            client: client.clone(),
                            goto: None,
                            mode: OpenMode::Preview,
                            origin: None,
                        };
                        let _ = registry.update(cx, |r, cx| r.open(request, cx));
                    }
                    LinkTarget::External(u) => cx.open_url(&u),
                    LinkTarget::None => {}
                },
            );
        v_flex()
            .size_full()
            .font_family(UI_FAMILY)
            .when(self.html, |el| {
                el.child(
                    h_flex()
                        .flex_none()
                        .px(px(24.))
                        .pt(px(12.))
                        .gap(px(4.))
                        .items_center()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child("Simplified page — no styles or scripts.")
                        .child(
                            Button::new("html-open-browser-inline")
                                .ghost()
                                .xsmall()
                                .label("Open in browser for the real page.")
                                .on_click(
                                    cx.listener(|_, _, _, cx| {
                                        cx.emit(RenderedEvent::OpenInBrowser)
                                    }),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(24.))
                    .py(px(12.))
                    .child(view.size_full().max_w(px(760.)).mx_auto()),
            )
    }
}
