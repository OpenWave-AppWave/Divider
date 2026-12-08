//! Smart file tabs in the window (spec 024): the status line's agent-turn counter (FR-010,
//! FR-011). The rules live in `crate::editor::tabs`.

use super::*;
use crate::editor::tabs::{AgentTurn, newest_turn};

impl Workspace {
    /// The focused terminal session: host, id and its roster row.
    pub(super) fn focused_session(&self, cx: &App) -> Option<(String, u64, Row)> {
        let pane = self
            .selected
            .and_then(|id| self.panes.iter().find(|p| p.entity_id() == id))?;
        let RowKey::Session { host, id } = Self::key_of(pane, cx) else {
            return None;
        };
        let key = RowKey::Session {
            host: host.clone(),
            id,
        };
        let row = self.roster.read(cx).roster.get(&key)?.clone();
        Some((host, id, row))
    }

    /// FR-010: the focused session's turns are read again when the focus or its agent state
    /// changes (a turn ends as a state change); nothing opens by itself.
    pub(super) fn probe_agent_turn(&mut self, cx: &mut Context<Self>) {
        let Some((host, id, row)) = self.focused_session(cx) else {
            self.agent_probe = None;
            if self.agent_turn.take().is_some() {
                cx.notify();
            }
            return;
        };
        let probe = (host.clone(), id, row.state);
        if self.agent_probe.as_ref() == Some(&probe) {
            return;
        }
        let same_session = self
            .agent_probe
            .as_ref()
            .is_some_and(|(h, i, _)| *h == host && *i == id);
        self.agent_probe = Some(probe);
        if !same_session && self.agent_turn.take().is_some() {
            cx.notify();
        }
        let client =
            crate::remote::connected_client(&host).filter(divider_client::Client::has_changes);
        let Some(client) = client.filter(|_| !row.project.is_empty()) else {
            return;
        };
        let root = row.project.clone();
        let rx = files_ui::run(async move { client.changes_turns(&root).await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(turns)) = rx.await else { return };
            let _ = this.update(cx, |ws, cx| {
                let still = ws
                    .agent_probe
                    .as_ref()
                    .is_some_and(|(h, i, _)| *h == host && *i == id);
                if !still {
                    return;
                }
                let found = newest_turn(&host, &turns, id)
                    .filter(|t| !ws.agent_seen.contains(&t.seen_key()));
                if ws.agent_turn != found {
                    ws.agent_turn = found;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The counter's ×: hidden for this turn.
    fn dismiss_agent_turn(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.agent_turn.take() {
            self.agent_seen.insert(t.seen_key());
            cx.notify();
        }
    }

    /// FR-011: the turn's files open as kept tabs in one group, with the turn's diff card.
    fn open_agent_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(turn) = self.agent_turn.take() else {
            return;
        };
        self.agent_seen.insert(turn.seen_key());
        cx.notify();
        let Some(client) = crate::remote::connected_client(&turn.host) else {
            window.push_notification(format!("{} is not connected", host_label(&turn.host)), cx);
            return;
        };
        let root = turn.root.clone();
        let scope = divider_client::changes::Scope::Turn {
            ns: turn.ns.clone(),
            turn: turn.turn,
        };
        let rx = files_ui::run(async move { client.changes_list(&root, &scope).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update_in(cx, |ws, window, cx| match result {
                Ok(list) => ws.open_turn_files(&turn, list, window, cx),
                Err(e) => window
                    .push_notification(format!("The agent's changes were not listed: {e}"), cx),
            });
        })
        .detach();
    }

    /// The existing files of a listed turn (at most the tab limit) as kept tabs labelled with
    /// the turn, then the diff card on the turn's first file.
    fn open_turn_files(
        &mut self,
        turn: &AgentTurn,
        list: divider_client::changes::ListResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use divider_client::changes::ChangeKind;
        let limit = match crate::settings::Settings::load().editor.tab_limit() {
            0 => usize::MAX,
            n => n,
        };
        let label = turn.label();
        let client = crate::remote::connected_client(&turn.host);
        let files = list
            .entries
            .iter()
            .filter(|e| e.kind != ChangeKind::Deleted)
            .take(limit);
        for entry in files {
            let request = OpenRequest {
                host: turn.host.clone(),
                path: entry.abs.clone(),
                client: client.clone(),
                goto: None,
                mode: OpenMode::Pinned,
                origin: None,
            };
            self.open_document(request, window, cx);
            for card in self.editor_cards.clone() {
                let doc = card.read(cx).find(&turn.host, &entry.abs, cx);
                if let Some(doc) = doc {
                    card.update(cx, |c, cx| c.set_agent_group(&doc, label.clone(), cx));
                }
            }
        }
        if let Some(first) = list.entries.first() {
            let target = DiffTarget {
                host: turn.host.clone(),
                root: list.root.clone(),
                scope: list.scope.clone(),
                path: first.path.clone(),
                old_path: first.old_path.clone(),
                abs: first.abs.clone(),
                deleted: first.kind == ChangeKind::Deleted,
                session: Some(turn.session.clone()),
                running: false,
            };
            self.open_diff(target, client, true, window, cx);
        }
    }

    /// FR-010: "Agent changed N files" and its dismiss, for the status line.
    pub(super) fn agent_item(&self, look: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.agent_turn.as_ref()?;
        let hover = look.text;
        let tip = format!(
            "{} in {}",
            t.label(),
            crate::files::explorer::name_of(&t.root)
        );
        Some(
            h_flex()
                .gap(px(4.))
                .items_center()
                .child(
                    h_flex()
                        .id("status-agent-files")
                        .gap(px(6.))
                        .items_center()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(hover))
                        .child(
                            gpui_kit::component::Icon::new(gpui_kit::assets::IconName::FilePen)
                                .xsmall(),
                        )
                        .child(t.counter())
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_agent_turn(window, cx);
                        })),
                )
                .child(
                    div()
                        .id("status-agent-dismiss")
                        .cursor_pointer()
                        .hover(move |s| s.text_color(hover))
                        .child(gpui_kit::component::Icon::new(IconName::Close).xsmall())
                        .tooltip(|window, cx| Tooltip::new("Dismiss").build(window, cx))
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_agent_turn(cx))),
                )
                .into_any_element(),
        )
    }
}
