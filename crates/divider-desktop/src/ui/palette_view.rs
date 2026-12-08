//! The command palette (Ctrl K, research R11): gpui-kit `Command` in a 97 % overlay, agents first
//! (needs you → working → done → idle), then hosts (state mark and label; Enter opens the host's
//! attach picker, spec 011), then commands with "New terminal on <host>", then the key vault's
//! `Session keys on <host>…` of connected hosts (spec 010). "Show usage" opens the read-only usage
//! overlay (spec 014 contracts/ui.md "Palette").

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::HostEntry;

use crate::panes::Dir;
use crate::roster::{HostState, READINGS_NOTE, Row, RowKey, UsageOverview, now_ms};
use crate::ui::marks::{MARK_SIZE, host_mark, status_mark};
use crate::ui::sidebar::RosterState;
use crate::ui::theme::{Look, TEXT_BODY, TEXT_SMALL, overlay_dialog};
use crate::ui::workspace::Workspace;

/// Workspace commands the palette offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteCommand {
    NewLocal,
    Hosts,
    OpenReplay,
    SplitRight,
    SplitDown,
    ClosePane,
    /// The focused card fills the dock area, or back.
    ZoomPane,
    /// The focused card's border moves (Alt+Shift+arrows).
    ResizePane(Dir),
    /// The focused card trades places with its neighbour (Ctrl+Alt+arrows).
    SwapPane(Dir),
    /// Show or hide the sidebar card.
    ToggleSidebar,
    Glass,
    /// The key vault manager (spec 010).
    Keys,
    /// A session in a vault project, with keys.
    NewInProject,
    /// Image paste on Ctrl+V / Alt+V on or off (spec 012).
    ImagePasteKeys,
    /// The Updates panel (spec 013).
    Updates,
    /// Start a check and open the Updates panel.
    CheckUpdates,
    /// Restart into the downloaded version.
    RestartToUpdate,
    /// The read-only usage overlay (spec 014).
    Usage,
    /// Quick open (spec 015).
    GoToFile,
    /// The explorer's search panel (spec 015).
    SearchFiles,
    /// Show or hide the explorer card (spec 015).
    ToggleFiles,
    /// The explorer card in Changes mode (spec 017).
    ShowChanges,
    /// Re-read the Changes mode (spec 017).
    RefreshChanges,
    /// An editor command for the most recently focused editor card (spec 016).
    Editor(crate::ui::editor::EditorCommand),
    /// The Ports view (spec 018).
    Ports,
    /// Automatic port forwarding on or off (spec 018).
    PortsAutoForward,
    /// The "Search history" overlay (spec 019).
    SearchHistory,
    /// A terminal on this computer that is not recorded into history (spec 019).
    NewLocalUnrecorded,
    /// "New task from issue…" (spec 020).
    NewTask,
    /// "Tracker accounts…" (spec 020).
    TrackerAccounts,
    /// A new window with a terminal on this computer (spec 021).
    NewWindow,
    /// This window's full screen, or back.
    FullScreen,
    /// This window's focus mode.
    FocusMode,
    /// Close every window and remember them all.
    Quit,
    /// Move the focused card (or its split group) to window `to`, or a new window.
    Move {
        group: bool,
        to: Option<u64>,
    },
    /// Pick the window the focused card (or its group) moves to.
    MoveTo {
        group: bool,
    },
    /// Show or hide the quake window (Windows, when its key is registered).
    Quake,
    /// "Open agent's changed files" while the status line shows the counter (spec 024).
    OpenAgentFiles,
}

const COMMANDS: [(&str, PaletteCommand); 30] = [
    ("Search history…", PaletteCommand::SearchHistory),
    ("New terminal on this computer", PaletteCommand::NewLocal),
    (
        "New terminal on this computer (not recorded)",
        PaletteCommand::NewLocalUnrecorded,
    ),
    ("New task from issue…", PaletteCommand::NewTask),
    ("Split right", PaletteCommand::SplitRight),
    ("Split down", PaletteCommand::SplitDown),
    ("Close pane", PaletteCommand::ClosePane),
    ("Zoom pane", PaletteCommand::ZoomPane),
    ("Resize pane left", PaletteCommand::ResizePane(Dir::Left)),
    ("Resize pane right", PaletteCommand::ResizePane(Dir::Right)),
    ("Resize pane up", PaletteCommand::ResizePane(Dir::Up)),
    ("Resize pane down", PaletteCommand::ResizePane(Dir::Down)),
    ("Swap pane left", PaletteCommand::SwapPane(Dir::Left)),
    ("Swap pane right", PaletteCommand::SwapPane(Dir::Right)),
    ("Swap pane up", PaletteCommand::SwapPane(Dir::Up)),
    ("Swap pane down", PaletteCommand::SwapPane(Dir::Down)),
    ("Show or hide sidebar", PaletteCommand::ToggleSidebar),
    ("Hosts…", PaletteCommand::Hosts),
    ("Open replay…", PaletteCommand::OpenReplay),
    ("Glass opacity…", PaletteCommand::Glass),
    ("Keys…", PaletteCommand::Keys),
    ("New session in project…", PaletteCommand::NewInProject),
    ("Tracker accounts…", PaletteCommand::TrackerAccounts),
    ("Show usage", PaletteCommand::Usage),
    ("Go to file…", PaletteCommand::GoToFile),
    ("Search in files…", PaletteCommand::SearchFiles),
    ("Show or hide files", PaletteCommand::ToggleFiles),
    ("Show changes", PaletteCommand::ShowChanges),
    ("Refresh changes", PaletteCommand::RefreshChanges),
    ("Ports…", PaletteCommand::Ports),
];

/// The palette's groups, in order.
#[derive(Clone, Copy)]
enum Section {
    Agents,
    Hosts,
    Commands,
    Editor,
    Updates,
    Windows,
    NewOn,
    KeyHosts,
    TaskHosts,
}

fn two_lines(look: &Look, title: String, second: String) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.))
        .child(
            div()
                .truncate()
                .text_size(px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(look.text)
                .child(title),
        )
        .when(!second.is_empty(), |s| {
            s.child(
                div()
                    .truncate()
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child(second),
            )
        })
}

fn agent_item(row: &Row, look: &Look) -> CommandItem {
    let (title, second, host, mark) = (
        row.title(),
        row.detail().unwrap_or_default(),
        row.host_label.clone(),
        row.mark(),
    );
    let look = look.clone();
    CommandItem::new()
        .label(title.clone())
        .keywords([host.clone(), second.clone()])
        .child(move |_, _| {
            h_flex()
                .w_full()
                .py(px(4.))
                .gap(px(12.))
                .items_center()
                .child(status_mark(mark, &look, 0.))
                .child(two_lines(&look, title.clone(), second.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(host.clone()),
                )
        })
}

/// A host: its state mark, its label, and the state label as the second line.
fn host_item(entry: &HostEntry, state: &HostState, look: &Look) -> CommandItem {
    let label = entry.label.clone();
    let second = state.label(now_ms()).unwrap_or_default();
    let mark = state.mark();
    let look = look.clone();
    CommandItem::new()
        .label(label.clone())
        .keywords([entry.address.to_string()])
        .child(move |_, _| {
            h_flex()
                .w_full()
                .py(px(4.))
                .gap(px(12.))
                .items_center()
                .child(mark.map_or_else(
                    || div().size(px(MARK_SIZE)).flex_none().into_any_element(),
                    |m| host_mark(m, &look, 0.),
                ))
                .child(two_lines(&look, label.clone(), second.clone()))
        })
}

/// Opens the palette over `workspace` with these agents and hosts (with their states);
/// `key_hosts` (address, label) are the connected hosts offered as `Session keys on <host>…`;
/// `updates` are the update commands available now (spec 013).
#[allow(clippy::too_many_arguments)]
pub fn open(
    workspace: WeakEntity<Workspace>,
    rows: Vec<Row>,
    hosts: Vec<(HostEntry, HostState)>,
    key_hosts: Vec<(String, String)>,
    task_hosts: Vec<(String, String, bool)>,
    updates: Vec<(&'static str, PaletteCommand)>,
    windows: Vec<(&'static str, PaletteCommand)>,
    editor_extra: Vec<(&'static str, PaletteCommand)>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = cx.new(|cx| CommandState::new(window, cx));
    let keys: Rc<Vec<RowKey>> = Rc::new(rows.iter().map(|r| r.key.clone()).collect());
    let addresses: Rc<Vec<String>> =
        Rc::new(hosts.iter().map(|(h, _)| h.address.to_string()).collect());
    let key_addresses: Rc<Vec<String>> = Rc::new(
        key_hosts
            .iter()
            .map(|(address, _)| address.clone())
            .collect(),
    );
    let task_addresses: Rc<Vec<(String, String, bool)>> = Rc::new(task_hosts);
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        let look = Look::get(cx).clone();
        let agents = CommandGroup::new()
            .label("Agents")
            .items(rows.iter().map(|row| agent_item(row, &look)));
        let host_group = CommandGroup::new().label("Hosts").items(
            hosts
                .iter()
                .map(|(entry, state)| host_item(entry, state, &look)),
        );
        // The settings' entries follow the fixed commands, worded by their state.
        let toggles = [
            crate::paste::toggle_label(crate::paste::image_paste_keys()),
            crate::ports::toggle_label(crate::ports::auto_forward()),
        ];
        let commands = CommandGroup::new().label("Commands").items(
            COMMANDS
                .iter()
                .map(|(label, command)| {
                    let item = CommandItem::new().label(*label);
                    if *command == PaletteCommand::SearchHistory {
                        item.keywords(["find", "grep", "transcript"])
                    } else {
                        item
                    }
                })
                .chain(toggles.map(|label| CommandItem::new().label(label))),
        );
        let editor_group = CommandGroup::new().label("Editor").items(
            crate::ui::editor::COMMANDS
                .iter()
                .map(|(label, _)| *label)
                .chain(editor_extra.iter().map(|(label, _)| *label))
                .map(|label| CommandItem::new().label(label)),
        );
        let editor_commands: Vec<PaletteCommand> = editor_extra.iter().map(|(_, c)| *c).collect();
        let update_group = CommandGroup::new().label("Updates").items(
            updates
                .iter()
                .map(|(label, _)| CommandItem::new().label(*label)),
        );
        let update_commands: Vec<PaletteCommand> = updates.iter().map(|(_, c)| *c).collect();
        let window_group = CommandGroup::new().label("Windows").items(
            windows
                .iter()
                .map(|(label, _)| CommandItem::new().label(*label)),
        );
        let window_commands: Vec<PaletteCommand> = windows.iter().map(|(_, c)| *c).collect();
        let new_on = CommandGroup::new().label("New terminal").items(
            hosts
                .iter()
                .map(|(h, _)| CommandItem::new().label(format!("New terminal on {}", h.label))),
        );
        let key_group = CommandGroup::new().label("Keys").items(
            key_hosts
                .iter()
                .map(|(_, label)| CommandItem::new().label(format!("Session keys on {label}…"))),
        );
        let task_group = CommandGroup::new()
            .label("Tasks")
            .items(task_addresses.iter().map(|(_, label, ready)| {
                let item = CommandItem::new().label(format!("Tasks on {label}…"));
                if *ready {
                    item
                } else {
                    item.keywords(["too old"])
                }
            }));
        let (workspace, keys, addresses, key_addresses, task_addresses) = (
            workspace.clone(),
            keys.clone(),
            addresses.clone(),
            key_addresses.clone(),
            task_addresses.clone(),
        );
        let hint = look.muted;
        // Empty groups are left out, so the confirmed section is looked up, not assumed.
        let mut sections = Vec::new();
        let mut command = Command::new(&state)
            .placeholder("Jump to agent, host, command or file…")
            .bordered(false)
            .max_h(px(420.));
        if !rows.is_empty() {
            command = command.group(agents);
            sections.push(Section::Agents);
        }
        if !hosts.is_empty() {
            command = command.group(host_group);
            sections.push(Section::Hosts);
        }
        command = command.group(commands);
        sections.push(Section::Commands);
        command = command.group(editor_group);
        sections.push(Section::Editor);
        if !update_commands.is_empty() {
            command = command.group(update_group);
            sections.push(Section::Updates);
        }
        if !window_commands.is_empty() {
            command = command.group(window_group);
            sections.push(Section::Windows);
        }
        if !hosts.is_empty() {
            command = command.group(new_on);
            sections.push(Section::NewOn);
        }
        if !key_hosts.is_empty() {
            command = command.group(key_group);
            sections.push(Section::KeyHosts);
        }
        if !task_addresses.is_empty() {
            command = command.group(task_group);
            sections.push(Section::TaskHosts);
        }
        overlay_dialog(dialog, cx)
            .w(px(600.))
            .p_0()
            .close_button(false)
            .child(
                command
                    .on_confirm(move |path, window, cx| {
                        window.close_dialog(cx);
                        let section = sections.get(path.section).copied();
                        let _ = workspace.update(cx, |ws, cx| match section {
                            Some(Section::Agents) => {
                                if let Some(key) = keys.get(path.row) {
                                    ws.open_row(key, window, cx);
                                }
                            }
                            Some(Section::Hosts) => {
                                if let Some(address) = addresses.get(path.row) {
                                    ws.open_picker(address, None, window, cx);
                                }
                            }
                            Some(Section::Commands) => {
                                let toggles = [
                                    PaletteCommand::ImagePasteKeys,
                                    PaletteCommand::PortsAutoForward,
                                ];
                                let command = COMMANDS
                                    .get(path.row)
                                    .map(|(_, c)| *c)
                                    .or_else(|| toggles.get(path.row - COMMANDS.len()).copied());
                                let Some(command) = command else { return };
                                ws.run_command(command, window, cx);
                            }
                            Some(Section::Editor) => {
                                let editor = crate::ui::editor::COMMANDS.len();
                                if let Some((_, c)) = crate::ui::editor::COMMANDS.get(path.row) {
                                    ws.run_command(PaletteCommand::Editor(*c), window, cx);
                                } else if let Some(c) = path
                                    .row
                                    .checked_sub(editor)
                                    .and_then(|i| editor_commands.get(i))
                                {
                                    ws.run_command(*c, window, cx);
                                }
                            }
                            Some(Section::Updates) => {
                                if let Some(command) = update_commands.get(path.row) {
                                    ws.run_command(*command, window, cx);
                                }
                            }
                            Some(Section::Windows) => {
                                if let Some(command) = window_commands.get(path.row) {
                                    ws.run_command(*command, window, cx);
                                }
                            }
                            Some(Section::NewOn) => {
                                if let Some(address) = addresses.get(path.row) {
                                    ws.add_remote(address, window, cx);
                                }
                            }
                            Some(Section::KeyHosts) => {
                                if let Some(address) = key_addresses.get(path.row) {
                                    ws.open_session_keys(address, window, cx);
                                }
                            }
                            Some(Section::TaskHosts) => {
                                if let Some((address, label, ready)) = task_addresses.get(path.row)
                                {
                                    if *ready {
                                        ws.open_tasks(address, window, cx);
                                    } else {
                                        window.push_notification(
                                            crate::tasks_flow::t_too_old(label),
                                            cx,
                                        );
                                    }
                                }
                            }
                            None => {}
                        });
                    })
                    .on_cancel(|window, cx| window.close_dialog(cx))
                    .footer(move |_, _, _| {
                        div()
                            .px(px(16.))
                            .py(px(10.))
                            .text_size(px(TEXT_SMALL))
                            .text_color(hint)
                            .child("↑↓ select · ↵ open · Esc close")
                    }),
            )
    });
}

/// A muted section heading of the usage overlay.
fn heading(look: &Look, text: &'static str) -> Div {
    div()
        .text_size(px(TEXT_SMALL))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(look.muted)
        .child(text)
}

/// The overlay's content: accounts with the host of each reading, then the sessions.
fn usage_content(look: &Look, overview: UsageOverview) -> Div {
    let mut accounts = v_flex().gap(px(10.)).child(heading(look, "Accounts"));
    if overview.accounts.is_empty() {
        accounts = accounts.child(
            div()
                .text_size(px(TEXT_BODY))
                .text_color(look.muted)
                .child("No limit readings yet"),
        );
    }
    for account in overview.accounts {
        accounts = accounts.child(
            v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(look.text)
                        .child(account.label),
                )
                .children(account.windows.into_iter().map(|line| {
                    div()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(line)
                })),
        );
    }
    let sessions = (!overview.sessions.is_empty()).then(|| {
        v_flex()
            .gap(px(8.))
            .child(heading(look, "Sessions"))
            .children(overview.sessions.into_iter().map(|s| {
                h_flex()
                    .gap(px(12.))
                    .child(two_lines(look, s.title, s.detail))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child(s.usage),
                    )
            }))
    });
    v_flex()
        .gap(px(16.))
        .child(accounts)
        .children(sessions)
        .child(
            v_flex()
                .gap(px(2.))
                .text_size(px(TEXT_SMALL))
                .text_color(look.muted)
                .when(overview.legend, |s| {
                    s.child("* ≈$ at API list price, not a bill")
                })
                .child(READINGS_NOTE),
        )
}

/// The "Show usage" overlay (97 % glass, 600 px, Esc closes); it follows the roster while open.
pub fn open_usage(roster: Entity<RosterState>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let look = Look::get(cx).clone();
        let overview = roster.read(cx).roster.usage_overview();
        overlay_dialog(dialog, cx).title("Usage").w(px(600.)).child(
            div()
                .id("usage-overview")
                .max_h(px(480.))
                .overflow_y_scroll()
                .child(usage_content(&look, overview)),
        )
    });
}
