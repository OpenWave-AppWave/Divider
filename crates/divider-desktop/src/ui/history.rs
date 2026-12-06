//! Session history in the window (spec 019 contracts/desktop.md): the "Search history" overlay
//! (query, filters, host strip, grouped results), the read-only viewer card and the forget
//! confirmation. The rules live in `crate::history` (tested without GPUI); this module draws them
//! and runs the client calls on the shared client runtime.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use divider_client::history::{
    self as h, HostTarget, KindFilter, MultiSearch, Resume, SourceId, SourceKind,
};
use gpui_kit::base::actions::Confirm;
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::dock::{Panel, PanelEvent, PanelId, TabGroup};
use gpui_kit::component::input::{Editor, EditorState, Position};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::glass::{MATCH_ALPHA, Surface};
use crate::history::{
    self as model, Filters, Gesture, Group, HostChip, Open, ResultRow, SearchModel, Since,
    ViewerDoc,
};
use crate::roster::{Mark, Row, RowKey};
use crate::ui::dock_chrome::{self, Slot};
use crate::ui::files::run;
use crate::ui::marks::status_mark;
use crate::ui::sidebar::RosterState;
use crate::ui::theme::{
    GAP, Look, MONO_FAMILY, MONO_SIZE, RADIUS_SM, TEXT_BODY, TEXT_SMALL, overlay_dialog,
};
use crate::ui::workspace::Workspace;

gpui_kit::actions!(
    divider_history,
    [
        /// Open the "Search history" overlay.
        SearchHistory,
        /// Tab in the overlay: all → sessions → transcripts.
        CycleKind,
    ]
);

/// The overlay's key context.
const OVERLAY_CONTEXT: &str = "HistoryOverlay";

/// Key bindings: the global key, and inside the overlay Alt+Enter / Ctrl+Enter (Cmd+Enter) as a
/// secondary confirm (the confirm reads which modifier is held) and Tab for the kind filter.
#[must_use]
pub fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(OVERLAY_CONTEXT);
    let resume = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    vec![
        KeyBinding::new(crate::keys::HISTORY, SearchHistory, None),
        KeyBinding::new("alt-enter", Confirm { secondary: true }, context),
        KeyBinding::new(resume, Confirm { secondary: true }, context),
        KeyBinding::new("tab", CycleKind, context),
    ]
}

/// The last query of this app run (reopening shows it with fresh results; never on disk).
static LAST_QUERY: Mutex<String> = Mutex::new(String::new());

/// The last query (the viewer marks its matches).
pub fn last_query() -> String {
    LAST_QUERY
        .lock()
        .map(|q| q.trim().to_owned())
        .unwrap_or_default()
}

pub(crate) fn error_text(e: &divider_client::Error) -> String {
    match e {
        divider_client::Error::Rpc(r) => r.message.clone(),
        e => e.to_string(),
    }
}

fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// The overlay's state entity: the model and the running search.
struct Overlay {
    model: SearchModel,
    /// The fan-out on the client runtime; aborting it cancels every host's stream.
    search: Option<tokio::task::JoinHandle<()>>,
    pump: Option<Task<()>>,
}

impl Drop for Overlay {
    fn drop(&mut self) {
        if let Some(t) = self.search.take() {
            t.abort();
        }
    }
}

impl Overlay {
    fn cancel(&mut self) {
        if let Some(t) = self.search.take() {
            t.abort();
        }
        self.pump = None;
    }

    /// Starts search `generation` over the target hosts (connected clients only; the others
    /// report "not connected" without an attempt).
    fn start(&mut self, generation: u64, params: h::SearchParams, cx: &mut Context<Self>) {
        self.cancel();
        let targets: Vec<HostTarget> = self
            .model
            .targets()
            .iter()
            .map(|chip| HostTarget {
                label: chip.address.clone(),
                client: crate::remote::connected_client(&chip.address),
            })
            .collect();
        let (send, recv) = smol::channel::unbounded();
        self.search = Some(crate::remote::runtime().spawn(async move {
            let mut search = MultiSearch::start(targets, params);
            while let Some(event) = search.next().await {
                if send.send(event).await.is_err() {
                    return;
                }
            }
        }));
        self.pump = Some(cx.spawn(async move |this, cx| {
            while let Ok((host, event)) = recv.recv().await {
                let alive = this.update(cx, |o, cx| {
                    o.model.apply(generation, &host, event);
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }
}

/// Opens the overlay over these hosts (address, label, connected).
pub fn open(
    workspace: WeakEntity<Workspace>,
    roster: Entity<RosterState>,
    hosts: Vec<(String, String, bool)>,
    filters: Filters,
    window: &mut Window,
    cx: &mut App,
) {
    let last = LAST_QUERY.lock().map(|q| q.clone()).unwrap_or_default();
    let connected: Vec<String> = hosts
        .iter()
        .filter(|(_, _, c)| *c)
        .map(|(a, _, _)| a.clone())
        .collect();
    let overlay = cx.new(|_| {
        let mut model = SearchModel::new(hosts, String::new(), filters);
        let now = Instant::now();
        model.edited(&last, now);
        model.refilter(now);
        Overlay {
            model,
            search: None,
            pump: None,
        }
    });
    // `history.state` once per opening per connected host (the chips' tooltips).
    for address in connected {
        let Some(client) = crate::remote::connected_client(&address).filter(|c| c.has_history())
        else {
            continue;
        };
        let rx = run(async move { client.history_state().await });
        let weak = overlay.downgrade();
        cx.spawn(async move |cx| {
            if let Ok(Ok(state)) = rx.await {
                let _ = weak.update(cx, |o, cx| {
                    o.model.set_usage(&address, state);
                    cx.notify();
                });
            }
        })
        .detach();
    }
    // The debounce: a pending search starts once its time comes.
    {
        let weak = overlay.downgrade();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let Some(o) = weak.upgrade() else { break };
                cx.update(|cx| {
                    o.update(cx, |o, cx| {
                        if let Some((generation, params)) =
                            o.model.poll(Instant::now(), h::now_ms())
                        {
                            o.start(generation, params, cx);
                            cx.notify();
                        }
                    });
                });
            }
        })
        .detach();
    }
    let state = cx.new(|cx| CommandState::new(window, cx));
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            state.update(cx, |s, cx| {
                s.set_query(last.clone(), window, cx);
                s.focus(window, cx);
            });
        }
        let look = Look::get(cx).clone();
        let o = overlay.read(cx);
        let groups: Rc<Vec<Group>> = Rc::new(o.model.groups());
        let chips: Vec<HostChip> = o.model.hosts().to_vec();
        let empty = o.model.empty_text();
        let footer = o.model.footer();
        let query = o.model.query.clone();
        let filters = o.model.filters.clone();
        let roster = roster.read(cx);
        let mut command = Command::new(&state)
            .placeholder(model::PLACEHOLDER)
            .bordered(false)
            .filterable(false)
            .max_h(window.viewport_size().height * 0.55);
        for group in groups.iter() {
            let mut g = CommandGroup::new();
            if let Some(heading) = &group.heading {
                g = g.label(heading.clone());
            }
            command = command.group(g.items(group.rows.iter().map(|row| {
                let label = chips
                    .iter()
                    .find(|c| c.address == row.host())
                    .map_or_else(|| row.host().to_owned(), |c| c.label.clone());
                row_item(row, &label, &roster.roster, &look)
            })));
        }
        let hint = look.muted;
        let (o_query, o_confirm, o_kind) = (
            overlay.downgrade(),
            overlay.downgrade(),
            overlay.downgrade(),
        );
        let workspace = workspace.clone();
        let (header_overlay, header_look) = (overlay.clone(), look.clone());
        overlay_dialog(dialog, cx)
            .w(px(760.))
            .p_0()
            .close_button(false)
            .child(
                div()
                    .key_context(OVERLAY_CONTEXT)
                    .on_action(move |_: &CycleKind, _, cx| {
                        let _ = o_kind.update(cx, |o, cx| {
                            o.model.filters.kind = model::next_kind(o.model.filters.kind);
                            o.cancel();
                            o.model.refilter(Instant::now());
                            cx.notify();
                        });
                    })
                    .child(
                        command
                            .header(move |_, _, _| {
                                filters_row(&header_overlay, &filters, &chips, &header_look)
                            })
                            .empty(move |_, _, _| {
                                div()
                                    .px(px(16.))
                                    .py(px(10.))
                                    .text_size(px(TEXT_BODY))
                                    .text_color(hint)
                                    .child(empty.clone())
                            })
                            .on_query(move |query, _, cx| {
                                if let Ok(mut last) = LAST_QUERY.lock() {
                                    query.clone_into(&mut last);
                                }
                                let _ = o_query.update(cx, |o, cx| {
                                    if o.model.query != query {
                                        o.cancel();
                                        o.model.edited(query, Instant::now());
                                        cx.notify();
                                    }
                                });
                            })
                            .on_confirm(move |path, window, cx| {
                                let Some(row) =
                                    groups.get(path.section).and_then(|g| g.rows.get(path.row))
                                else {
                                    return;
                                };
                                let m = window.modifiers();
                                let gesture = if m.alt {
                                    Gesture::Viewer
                                } else if m.control || m.platform {
                                    Gesture::Resume
                                } else {
                                    Gesture::Open
                                };
                                let hit = match row {
                                    ResultRow::Hit { hit, .. }
                                    | ResultRow::More { first: hit, .. } => Some(hit.clone()),
                                    ResultRow::Source { host, source } => {
                                        o_confirm.upgrade().and_then(|o| {
                                            o.read(cx).model.first_hit(host, &source.id).cloned()
                                        })
                                    }
                                };
                                let open = model::open_action(
                                    row.host(),
                                    row.source(),
                                    hit.as_ref(),
                                    &query,
                                    gesture,
                                );
                                if let Open::Refused(why) = open {
                                    window.push_notification(Notification::info(why), cx);
                                    return;
                                }
                                window.close_dialog(cx);
                                let _ = workspace
                                    .update(cx, |ws, cx| ws.open_history(open, window, cx));
                            })
                            .on_cancel(|window, cx| window.close_dialog(cx))
                            .footer(move |_, _, _| {
                                let text = if footer.is_empty() {
                                    model::KEY_HINT.to_owned()
                                } else {
                                    format!("{footer} · {}", model::KEY_HINT)
                                };
                                div()
                                    .px(px(16.))
                                    .py(px(10.))
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(hint)
                                    .child(text)
                            }),
                    ),
            )
    });
}

/// Above the query (gpui-kit `Command` draws its header there): kind segments, time menu,
/// "This project", the "In NAME" chip, help, then the host strip.
fn filters_row(
    overlay: &Entity<Overlay>,
    filters: &Filters,
    chips: &[HostChip],
    look: &Look,
) -> AnyElement {
    let set = |f: Rc<dyn Fn(&mut Filters)>| {
        let weak = overlay.downgrade();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = weak.update(cx, |o, cx| {
                f(&mut o.model.filters);
                o.cancel();
                o.model.refilter(Instant::now());
                cx.notify();
            });
        }
    };
    let kind = |id: &'static str, label: &'static str, k: Option<KindFilter>| {
        Button::new(id)
            .small()
            .label(label)
            .selected(filters.kind == k)
            .on_click(set(Rc::new(move |f: &mut Filters| f.kind = k)))
    };
    let since_menu = {
        let weak = overlay.downgrade();
        let current = filters.since;
        Button::new("history-since")
            .small()
            .ghost()
            .label(current.label())
            .dropdown_menu(move |mut menu, _, _| {
                for s in Since::ALL {
                    let weak = weak.clone();
                    menu = menu.item(
                        PopupMenuItem::new(s.label())
                            .checked(s == current)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |o, cx| {
                                    o.model.filters.since = s;
                                    o.cancel();
                                    o.model.refilter(Instant::now());
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            })
    };
    let row = h_flex()
        .px(px(12.))
        .pt(px(10.))
        .gap(px(6.))
        .items_center()
        .text_size(px(TEXT_SMALL))
        .child(
            ButtonGroup::new("history-kind")
                .compact()
                .child(kind("history-all", "All", None))
                .child(kind(
                    "history-sessions",
                    "Sessions",
                    Some(KindFilter::Sessions),
                ))
                .child(kind(
                    "history-transcripts",
                    "Transcripts",
                    Some(KindFilter::Transcripts),
                )),
        )
        .child(since_menu)
        .when(filters.project.is_some(), |r| {
            r.child(
                Button::new("history-project")
                    .small()
                    .ghost()
                    .label("This project")
                    .selected(filters.this_project)
                    .on_click(set(Rc::new(|f: &mut Filters| {
                        f.this_project = !f.this_project;
                    }))),
            )
        })
        .when_some(filters.only.as_ref(), |r, only| {
            r.child(
                Button::new("history-only")
                    .small()
                    .ghost()
                    .label(format!("In {}", only.name))
                    .icon(IconName::Close)
                    .tooltip("Search every session")
                    .on_click(set(Rc::new(|f: &mut Filters| f.only = None))),
            )
        })
        .child(div().flex_1())
        .child(
            Button::new("history-help")
                .ghost()
                .xsmall()
                .icon(IconName::Info)
                .tooltip(model::HELP),
        );
    let strip = h_flex()
        .px(px(12.))
        .py(px(6.))
        .gap(px(6.))
        .flex_wrap()
        .text_size(px(TEXT_SMALL))
        .text_color(look.muted)
        .children(chips.iter().map(|chip| {
            h_flex()
                .id(ElementId::Name(
                    format!("history-host-{}", chip.address).into(),
                ))
                .gap(px(4.))
                .items_center()
                .px(px(8.))
                .py(px(2.))
                .rounded(px(RADIUS_SM))
                .bg(look.chip())
                .when(chip.failed(), |c| {
                    c.child(status_mark(Mark::Cross, look, 0.))
                })
                .child(chip.text())
                .when_some(chip.tooltip(), |c, t| c.tooltip(tooltip(t)))
        }));
    v_flex().child(row).child(strip).into_any_element()
}

/// A result row: source (two lines), hit (mono, matches marked) or "more".
fn row_item(
    row: &ResultRow,
    host_label: &str,
    roster: &crate::roster::Roster,
    look: &Look,
) -> CommandItem {
    let look = look.clone();
    let now = h::now_ms();
    match row {
        ResultRow::Source { host, source } => {
            let mark = match (source.kind, source.live_session) {
                (SourceKind::Transcript, _) => None,
                (SourceKind::Session, Some(id)) => Some(
                    roster
                        .get(&RowKey::Session {
                            host: host.clone(),
                            id,
                        })
                        .map_or(Mark::Ring, Row::mark),
                ),
                (SourceKind::Session, None) => Some(Mark::DashedRing),
            };
            let name = source.name.clone();
            let project = source.project.clone().unwrap_or_default();
            let age = model::source_age(source, now);
            let detail = model::source_detail(host_label, source, now);
            CommandItem::new().label(name.clone()).child(move |_, _| {
                h_flex()
                    .w_full()
                    .h(px(46.))
                    .gap(px(12.))
                    .items_center()
                    .child(match mark {
                        Some(m) => status_mark(m, &look, 0.).into_any_element(),
                        None => Icon::new(IconName::FileText)
                            .small()
                            .text_color(look.muted)
                            .into_any_element(),
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(TEXT_BODY))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(look.text)
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(TEXT_SMALL))
                                            .text_color(look.muted)
                                            .child(project.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(look.muted)
                                    .child(detail.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child(age.clone()),
                    )
            })
        }
        ResultRow::Hit { hit, .. } => {
            let gutter = model::hit_gutter(hit);
            let text = hit.text.clone();
            let ranges = hit.ranges.clone();
            CommandItem::new()
                .label(hit.text.clone())
                .child(move |_, _| {
                    h_flex()
                        .w_full()
                        .py(px(2.))
                        .gap(px(10.))
                        .font_family(MONO_FAMILY)
                        .text_size(px(12.5))
                        .child(
                            div()
                                .flex_none()
                                .w(px(96.))
                                .pl(px(25.))
                                .text_color(look.muted)
                                .truncate()
                                .child(gutter.clone()),
                        )
                        .child(highlighted(&text, &ranges, &look))
                })
        }
        ResultRow::More { .. } => CommandItem::new()
            .label("more in this session — open to see all")
            .child(move |_, _| {
                div()
                    .pl(px(131.))
                    .py(px(2.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child("more in this session — open to see all")
            }),
    }
}

/// `text` with every match range on the selection mix, SemiBold.
fn highlighted(text: &str, ranges: &[(u32, u32)], look: &Look) -> Div {
    let mark = look.text.opacity(MATCH_ALPHA);
    h_flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_color(look.text)
        .children(model::spans(text, ranges).into_iter().map(|(r, hit)| {
            div()
                .flex_none()
                .when(hit, |d| d.bg(mark).font_weight(FontWeight::SEMIBOLD))
                .child(text[r].to_owned())
        }))
}

// ----- viewer card -------------------------------------------------------------------------

/// What a viewer card asks the workspace for.
pub enum ViewerEvent {
    Focused,
    Closed,
    Resume {
        host: String,
        resume: Resume,
    },
    OpenSession {
        host: String,
        session: u64,
    },
    Forget {
        host: String,
        source: SourceId,
        name: String,
    },
}

/// A read-only window of one source (contracts/desktop.md "Viewer card").
pub struct ViewerCard {
    host: String,
    source: SourceId,
    query: String,
    doc: Option<ViewerDoc>,
    error: Option<String>,
    editor: Entity<EditorState>,
    focus: FocusHandle,
    /// The dock tab group holding this card (header drag, zoom).
    slot: Slot,
    loading: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for ViewerCard {}
impl EventEmitter<ViewerEvent> for ViewerCard {}

impl Focusable for ViewerCard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.doc.is_some() {
            self.editor.focus_handle(cx)
        } else {
            self.focus.clone()
        }
    }
}

impl gpui_kit::component::dock::BasePanel for ViewerCard {
    fn panel_name(&self) -> &'static str {
        "HistoryViewer"
    }

    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.added_to(group);
        cx.notify();
    }

    fn set_zoomed(&mut self, zoomed: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.set_zoomed(zoomed);
        cx.notify();
    }

    /// A tab's close in the dock removes the card without the workspace: tell it.
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ViewerEvent::Closed);
    }
}

impl Panel for ViewerCard {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        format!("History · {}", self.name())
    }

    fn title_bar(&self, _: &App) -> bool {
        false
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

impl ViewerCard {
    /// A card on `source` of `host`, centred on `target`, with `query`'s matches.
    pub fn new(
        host: String,
        source: SourceId,
        target: Option<u64>,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(false)
                .soft_wrap(true)
                .searchable(true)
        });
        editor.update(cx, |e, cx| e.set_readonly(true, cx));
        let subscriptions = vec![cx.observe(&editor, |_, _, cx| cx.notify())];
        let mut card = Self {
            host,
            source,
            query,
            doc: None,
            error: None,
            editor,
            focus: cx.focus_handle(),
            slot: Slot::default(),
            loading: None,
            _subscriptions: subscriptions,
        };
        let (from, count) = model::read_window(target);
        card.load(from, count, target, window, cx);
        card
    }

    fn name(&self) -> String {
        self.doc
            .as_ref()
            .map_or_else(|| "…".to_owned(), |d| d.source.name.clone())
    }

    fn load(
        &mut self,
        from: u64,
        count: u32,
        target: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = crate::remote::connected_client(&self.host) else {
            self.error = Some(format!(
                "{} is not connected",
                crate::remote::host_label(&self.host)
            ));
            cx.notify();
            return;
        };
        let source = self.source.clone();
        let rx = run(async move { client.history_read(&source, from, count).await });
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update_in(cx, |card, window, cx| match result {
                Ok(r) => card.loaded(&r, target, window, cx),
                Err(e) => {
                    card.error = Some(format!("Cannot read history: {}", error_text(&e)));
                    cx.notify();
                }
            });
        }));
    }

    fn loaded(
        &mut self,
        r: &h::ReadResult,
        target: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = ViewerDoc::new(r, target);
        let (text, row, range) = (
            doc.text.clone(),
            doc.target_row,
            doc.target_range(&self.query),
        );
        self.editor.update(cx, |e, cx| {
            e.set_value(text, window, cx);
            if let Some(row) = row {
                e.set_cursor_position(
                    Position::new(u32::try_from(row).unwrap_or(u32::MAX), 0),
                    window,
                    cx,
                );
                if let Some(range) = range {
                    e.set_selected_range(range, cx);
                }
            }
        });
        self.doc = Some(doc);
        self.error = None;
        cx.notify();
    }

    fn shift(&mut self, earlier: bool, window: &mut Window, cx: &mut Context<Self>) {
        let step = self
            .doc
            .as_ref()
            .and_then(|d| if earlier { d.earlier() } else { d.later() });
        if let Some((from, count, keep)) = step {
            self.load(from, count, Some(keep), window, cx);
        }
    }

    fn header_bar(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let host_label = crate::remote::host_label(&self.host);
        let now = h::now_ms();
        let doc = self.doc.as_ref();
        let source = doc.map(|d| &d.source);
        let position = doc.map_or_else(String::new, |d| {
            d.position_text(self.editor.read(cx).cursor_position().line as usize)
        });
        let phrase = source.map_or_else(String::new, |s| match s.kind {
            SourceKind::Transcript => format!(
                "{} · {}",
                model::source_phrase(s, now),
                s.agent.clone().unwrap_or_default()
            ),
            SourceKind::Session => model::source_phrase(s, now),
        });
        let mark = source.map(|s| match (s.kind, s.live_session) {
            (SourceKind::Transcript, _) => None,
            (SourceKind::Session, Some(_)) => Some(Mark::Ring),
            (SourceKind::Session, None) => Some(Mark::DashedRing),
        });
        let resume = source.and_then(|s| s.resume.clone());
        let live = source.and_then(|s| s.live_session);
        let journal = source.is_some_and(|s| s.kind == SourceKind::Session);
        let (earlier, later) = (
            doc.is_some_and(|d| d.earlier().is_some()),
            doc.is_some_and(|d| d.later().is_some()),
        );
        let host = self.host.clone();
        let card = cx.entity().downgrade();
        let controls = dock_chrome::controls(&self.slot, "Close", move |_, cx| {
            let _ = card.update(cx, |_, cx| cx.emit(ViewerEvent::Closed));
        });
        let panel = PanelId::from(cx.entity_id());
        let label = SharedString::from(self.name());
        dock_chrome::header(h_flex().id("viewer-header"), panel, &self.slot, label, cx)
            .h(px(42.))
            .px(px(12.))
            .gap(px(8.))
            .items_center()
            .flex_none()
            .border_b_1()
            .border_color(look.divider)
            .text_size(px(TEXT_SMALL))
            .children(mark.map(|m| {
                match m {
                    Some(m) => status_mark(m, look, 0.).into_any_element(),
                    None => Icon::new(IconName::FileText)
                        .small()
                        .text_color(look.muted)
                        .into_any_element(),
                }
            }))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(TEXT_BODY))
                    .text_color(look.text)
                    .child(self.name()),
            )
            .child(
                div().min_w_0().truncate().text_color(look.muted).child(
                    source
                        .and_then(|s| s.project.clone())
                        .into_iter()
                        .chain([host_label, phrase])
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · "),
                ),
            )
            .child(div().flex_1())
            .when(earlier, |b| {
                b.child(
                    Button::new("history-earlier")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronUp)
                        .tooltip("Load earlier lines")
                        .on_click(cx.listener(|card, _, window, cx| card.shift(true, window, cx))),
                )
            })
            .when(later, |b| {
                b.child(
                    Button::new("history-later")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronDown)
                        .tooltip("Load later lines")
                        .on_click(cx.listener(|card, _, window, cx| card.shift(false, window, cx))),
                )
            })
            .when_some(resume, |b, resume| {
                let host = host.clone();
                b.child(
                    Button::new("history-resume")
                        .small()
                        .primary()
                        .label("Resume")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ViewerEvent::Resume {
                                host: host.clone(),
                                resume: resume.clone(),
                            });
                        })),
                )
            })
            .when_some(live, |b, session| {
                let host = host.clone();
                b.child(
                    Button::new("history-open-session")
                        .small()
                        .label("Open session")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ViewerEvent::OpenSession {
                                host: host.clone(),
                                session,
                            });
                        })),
                )
            })
            .when(journal, |b| {
                let (host, source, name) = (host.clone(), self.source.clone(), self.name());
                b.child(
                    Button::new("history-forget")
                        .small()
                        .ghost()
                        .label("Forget…")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ViewerEvent::Forget {
                                host: host.clone(),
                                source: source.clone(),
                                name: name.clone(),
                            });
                        })),
                )
            })
            .child(div().flex_none().text_color(look.muted).child(position))
            .child(controls)
    }

    fn body(&self, look: &Look) -> AnyElement {
        let note = |text: String| {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .p(px(16.))
                .text_size(px(TEXT_SMALL))
                .text_color(look.muted)
                .text_center()
                .child(text)
                .child(div().max_w(px(480.)).child(model::HELP))
                .into_any_element()
        };
        if let Some(e) = &self.error {
            return note(e.clone());
        }
        match &self.doc {
            None => note("Loading…".into()),
            Some(d) if d.text.is_empty() => note("Nothing recorded here.".into()),
            Some(_) => div()
                .flex_1()
                .min_h_0()
                .font_family(MONO_FAMILY)
                .text_size(px(MONO_SIZE))
                .child(Editor::new(&self.editor).bordered(false).h_full())
                .into_any_element(),
        }
    }
}

impl Render for ViewerCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        div()
            .size_full()
            .p(px(GAP / 2.))
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(ViewerEvent::Focused)),
            )
            // Ctrl+Shift+W closes the focused viewer (the workspace's close key).
            .on_action(
                cx.listener(|_, _: &crate::ui::workspace::ClosePane, _, cx| {
                    cx.emit(ViewerEvent::Closed);
                }),
            )
            .child(
                look.card(Surface::Content)
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.header_bar(&look, cx))
                    .child(self.body(&look)),
            )
    }
}

/// What "Forget" runs.
pub type ForgetAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// "Forget recorded history?" (gpui-kit dialog on overlay glass); `forget` runs on "Forget".
pub fn confirm_forget(
    name: &str,
    host: &str,
    forget: ForgetAction,
    window: &mut Window,
    cx: &mut App,
) {
    let body = model::forget_body(name, &crate::remote::host_label(host));
    window.open_dialog(cx, move |dialog, _, cx| {
        let forget = forget.clone();
        overlay_dialog(dialog, cx)
            .title("Forget recorded history?")
            .w(px(440.))
            .child(body.clone())
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("history-forget-cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("history-forget-ok")
                            .primary()
                            .label("Forget")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                forget(window, cx);
                            }),
                    ),
            )
    });
}
