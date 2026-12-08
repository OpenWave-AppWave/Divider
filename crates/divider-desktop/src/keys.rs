//! Workspace shortcuts that must not collide with the terminal (spec 008 contract "Keys").
//!
//! Plain Ctrl+K belongs to the focused terminal (readline kill-line, agents' own bindings), so
//! the command palette sits on Ctrl+Shift+K (Cmd+K on macOS). Pane keys follow Windows
//! Terminal: Alt+Shift+= / Alt+Shift+- split, Ctrl+Shift+W closes, Alt+arrows move focus,
//! Alt+Shift+arrows resize, Ctrl+Shift+Enter zooms; Ctrl+Alt+arrows swap with the neighbour.

const MAC: bool = cfg!(target_os = "macos");

const fn pick(mac: &'static str, other: &'static str) -> &'static str {
    if MAC { mac } else { other }
}

/// Opens or closes the command palette.
pub const PALETTE: &str = pick("cmd-k", "ctrl-shift-k");
/// The palette hint shown in the sidebar's jump field.
pub const PALETTE_HINT: &str = pick("⌘ K", "Ctrl Shift K");
pub const SPLIT_RIGHT: &str = pick("cmd-d", "alt-shift-=");
pub const SPLIT_DOWN: &str = pick("cmd-shift-d", "alt-shift--");
pub const CLOSE_PANE: &str = pick("cmd-w", "ctrl-shift-w");
pub const FOCUS_LEFT: &str = pick("cmd-alt-left", "alt-left");
pub const FOCUS_RIGHT: &str = pick("cmd-alt-right", "alt-right");
pub const FOCUS_UP: &str = pick("cmd-alt-up", "alt-up");
pub const FOCUS_DOWN: &str = pick("cmd-alt-down", "alt-down");
/// Terminal "clear", moved off the palette key.
pub const TERMINAL_CLEAR: &str = pick("cmd-shift-k", "ctrl-shift-l");
/// Quick open everywhere (spec 015): Ctrl+Shift+P, Cmd+P on macOS.
pub const QUICK_OPEN: &str = pick("cmd-p", "ctrl-shift-p");
/// Quick open outside terminals (explorer, file cards, empty state only): Ctrl+P stays
/// readline's previous-history in terminals.
pub const QUICK_OPEN_LOCAL: &str = "ctrl-p";
/// Search in files (spec 015).
pub const SEARCH: &str = pick("cmd-shift-f", "ctrl-shift-f");
/// Show / hide the explorer card (spec 015).
pub const EXPLORER: &str = pick("cmd-shift-e", "ctrl-shift-e");
/// Key contexts where `QUICK_OPEN_LOCAL` is bound (never the terminal's).
pub const QUICK_OPEN_LOCAL_CONTEXTS: [&str; 3] = ["Explorer", "Editor", "EmptyState"];
/// The Problems view (spec 016), global.
pub const PROBLEMS: &str = pick("cmd-shift-m", "ctrl-shift-m");
/// The explorer card in Changes mode (spec 017), global.
pub const CHANGES: &str = pick("cmd-shift-g", "ctrl-shift-g");
/// The diff card's key context (F7, Shift+F7, Alt+R only while a diff card has focus).
pub const DIFF_CONTEXT: &str = "DiffCard";
/// Next / previous change in a diff card.
pub const NEXT_CHANGE: &str = "f7";
pub const PREVIOUS_CHANGE: &str = "shift-f7";
/// Revert the current change (opens the confirmation).
pub const REVERT_CHANGE: &str = "alt-r";
/// Search history (spec 019). Ctrl+Shift+F (the contract's first choice) is spec 015's search in
/// files, so history takes Ctrl+Shift+H ("history"), Cmd+Shift+H on macOS.
pub const HISTORY: &str = pick("cmd-shift-h", "ctrl-shift-h");
/// Zoom the focused card to the whole dock area and back.
pub const ZOOM_PANE: &str = pick("cmd-shift-enter", "ctrl-shift-enter");
/// Move the focused card's border (Windows Terminal's resize keys; Cmd+Ctrl on macOS, where
/// Cmd+Alt moves focus).
pub const RESIZE_LEFT: &str = pick("cmd-ctrl-left", "alt-shift-left");
pub const RESIZE_RIGHT: &str = pick("cmd-ctrl-right", "alt-shift-right");
pub const RESIZE_UP: &str = pick("cmd-ctrl-up", "alt-shift-up");
pub const RESIZE_DOWN: &str = pick("cmd-ctrl-down", "alt-shift-down");
/// Swap the focused card with its neighbour.
pub const SWAP_LEFT: &str = pick("cmd-alt-shift-left", "ctrl-alt-left");
pub const SWAP_RIGHT: &str = pick("cmd-alt-shift-right", "ctrl-alt-right");
pub const SWAP_UP: &str = pick("cmd-alt-shift-up", "ctrl-alt-up");
pub const SWAP_DOWN: &str = pick("cmd-alt-shift-down", "ctrl-alt-down");
/// Show / hide the sidebar card.
pub const SIDEBAR: &str = pick("cmd-b", "ctrl-shift-b");
/// A new window (spec 021).
pub const NEW_WINDOW: &str = pick("cmd-shift-n", "ctrl-shift-n");
/// This window's full screen.
pub const FULL_SCREEN: &str = pick("ctrl-cmd-f", "f11");
/// This window's focus mode (no sidebar card, no status line).
pub const FOCUS_MODE: &str = pick("cmd-shift-f11", "shift-f11");

/// Every global workspace key.
pub const WORKSPACE: [&str; 27] = [
    PALETTE,
    SPLIT_RIGHT,
    SPLIT_DOWN,
    CLOSE_PANE,
    FOCUS_LEFT,
    FOCUS_RIGHT,
    FOCUS_UP,
    FOCUS_DOWN,
    QUICK_OPEN,
    SEARCH,
    EXPLORER,
    PROBLEMS,
    CHANGES,
    HISTORY,
    ZOOM_PANE,
    RESIZE_LEFT,
    RESIZE_RIGHT,
    RESIZE_UP,
    RESIZE_DOWN,
    SWAP_LEFT,
    SWAP_RIGHT,
    SWAP_UP,
    SWAP_DOWN,
    SIDEBAR,
    NEW_WINDOW,
    FULL_SCREEN,
    FOCUS_MODE,
];

/// A key the focused terminal leaves to the system (spec 021 FR-015): on Windows Alt+Space opens
/// the window's system menu, so programs inside a terminal no longer receive it.
#[must_use]
pub fn leaves_to_system(key: &str, ctrl: bool, alt: bool, shift: bool, platform: bool) -> bool {
    cfg!(windows) && is_alt_space(key, ctrl, alt, shift, platform)
}

fn is_alt_space(key: &str, ctrl: bool, alt: bool, shift: bool, platform: bool) -> bool {
    key == "space" && alt && !ctrl && !shift && !platform
}

/// The editor's key context (spec 016 contracts/desktop.md "Keys"): bound only
/// while an editor or large view has focus, so terminals get every key.
pub const EDITOR_CONTEXT: &str = "Editor";

/// Editor actions with keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKey {
    Save,
    SaveAll,
    CloseTab,
    NextTab,
    PreviousTab,
    /// Ctrl+Tab: the recency switcher (spec 024).
    SwitchNext,
    SwitchPrevious,
    Replace,
    GoToLine,
    AddNextMatch,
    ToggleComment,
    Completions,
    ShowHover,
    GoToDefinition,
    FindReferences,
    Rename,
    Format,
    NextProblem,
    PreviousProblem,
    Fold,
    Unfold,
    SoftWrap,
    AddCursorAbove,
    AddCursorBelow,
    /// Markdown: the preview beside the editor on/off (spec 022).
    TogglePreview,
    /// Search the card's open tabs (spec 024).
    SearchTabs,
    /// Pin / unpin the active tab (spec 024).
    TogglePin,
}

/// The editor key table (Windows/Linux keys; macOS uses Cmd and the noted
/// exceptions). Find, code actions and undo/redo are gpui-kit's own keys.
pub const EDITOR: &[(&str, EditorKey)] = &[
    (pick("cmd-s", "ctrl-s"), EditorKey::Save),
    (pick("cmd-k s", "ctrl-k s"), EditorKey::SaveAll),
    (pick("cmd-w", "ctrl-w"), EditorKey::CloseTab),
    (pick("cmd-f4", "ctrl-f4"), EditorKey::CloseTab),
    ("ctrl-tab", EditorKey::SwitchNext),
    ("ctrl-shift-tab", EditorKey::SwitchPrevious),
    (pick("cmd-alt-right", "ctrl-pagedown"), EditorKey::NextTab),
    (pick("cmd-alt-left", "ctrl-pageup"), EditorKey::PreviousTab),
    // gpui-kit's macOS replace key is Cmd+Shift+F (project search here).
    (pick("cmd-alt-f", "ctrl-h"), EditorKey::Replace),
    ("ctrl-g", EditorKey::GoToLine),
    (pick("cmd-d", "ctrl-d"), EditorKey::AddNextMatch),
    (pick("cmd-/", "ctrl-/"), EditorKey::ToggleComment),
    ("ctrl-space", EditorKey::Completions),
    (pick("cmd-k cmd-i", "ctrl-k ctrl-i"), EditorKey::ShowHover),
    ("f12", EditorKey::GoToDefinition),
    ("shift-f12", EditorKey::FindReferences),
    ("f2", EditorKey::Rename),
    ("shift-alt-f", EditorKey::Format),
    ("f8", EditorKey::NextProblem),
    ("shift-f8", EditorKey::PreviousProblem),
    (pick("cmd-alt-[", "ctrl-shift-["), EditorKey::Fold),
    (pick("cmd-alt-]", "ctrl-shift-]"), EditorKey::Unfold),
    ("alt-z", EditorKey::SoftWrap),
    (pick("cmd-alt-up", "ctrl-alt-up"), EditorKey::AddCursorAbove),
    (
        pick("cmd-alt-down", "ctrl-alt-down"),
        EditorKey::AddCursorBelow,
    ),
    (pick("cmd-k v", "ctrl-k v"), EditorKey::TogglePreview),
    // Ctrl+E only in the editor: terminals keep readline's end of line (spec 024 R3).
    (pick("cmd-e", "ctrl-e"), EditorKey::SearchTabs),
    (
        pick("cmd-k shift-enter", "ctrl-k shift-enter"),
        EditorKey::TogglePin,
    ),
];

/// Keys spec 024 adds to the editor table (tested against the other tables).
#[cfg(test)]
const SMART_TAB_KEYS: [EditorKey; 4] = [
    EditorKey::SwitchNext,
    EditorKey::SwitchPrevious,
    EditorKey::SearchTabs,
    EditorKey::TogglePin,
];

/// The preview key context (spec 022 contracts/desktop.md "Keys"): bound
/// while an image, PDF, table or media body has focus.
pub const PREVIEW_CONTEXT: &str = "Preview";

/// Preview actions with keys (arrows, Page Up/Down, Home/End are read by
/// the views themselves).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKey {
    ZoomIn,
    ZoomOut,
    Fit,
    ActualSize,
    ToggleAnimation,
    GoToPage,
    TogglePreview,
    Copy,
}

pub const PREVIEW: &[(&str, PreviewKey)] = &[
    (pick("cmd-=", "ctrl-="), PreviewKey::ZoomIn),
    (pick("cmd-+", "ctrl-+"), PreviewKey::ZoomIn),
    (pick("cmd--", "ctrl--"), PreviewKey::ZoomOut),
    (pick("cmd-0", "ctrl-0"), PreviewKey::Fit),
    (pick("cmd-1", "ctrl-1"), PreviewKey::ActualSize),
    ("space", PreviewKey::ToggleAnimation),
    (pick("cmd-g", "ctrl-g"), PreviewKey::GoToPage),
    (pick("cmd-k v", "ctrl-k v"), PreviewKey::TogglePreview),
    (pick("cmd-c", "ctrl-c"), PreviewKey::Copy),
];

/// Editor keys that are also global keys (VS Code's meaning wins in an editor; the global
/// action stays in the palette and in terminals).
pub const EDITOR_EXCEPTIONS: &[&str] = if MAC {
    &[
        "cmd-d",
        "cmd-w",
        "cmd-alt-up",
        "cmd-alt-down",
        "cmd-alt-left",
        "cmd-alt-right",
    ]
} else {
    // Add cursor above / below.
    &["ctrl-alt-up", "ctrl-alt-down"]
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_keys_are_new_and_unique() {
        for (i, a) in WORKSPACE.iter().enumerate() {
            assert!(!WORKSPACE[i + 1..].contains(a), "{a} twice");
        }
        if !MAC {
            assert_eq!(
                (NEW_WINDOW, FULL_SCREEN, FOCUS_MODE),
                ("ctrl-shift-n", "f11", "shift-f11")
            );
        }
        // Round 13 keys keep their meaning (Ctrl+Shift+W only as close pane).
        for key in [NEW_WINDOW, FULL_SCREEN, FOCUS_MODE] {
            for taken in [
                "ctrl-shift-enter",
                "alt-shift-left",
                "alt-shift-right",
                "alt-shift-up",
                "alt-shift-down",
                "ctrl-alt-left",
                "ctrl-alt-right",
                "ctrl-alt-up",
                "ctrl-alt-down",
                "ctrl-shift-w",
            ] {
                assert_ne!(key, taken);
            }
        }
    }

    #[test]
    fn alt_space_goes_to_the_system_only_on_windows() {
        assert!(is_alt_space("space", false, true, false, false));
        assert!(!is_alt_space("space", true, true, false, false));
        assert!(!is_alt_space("space", false, false, false, false));
        assert!(!is_alt_space("enter", false, true, false, false));
        assert_eq!(
            leaves_to_system("space", false, true, false, false),
            cfg!(windows)
        );
    }

    #[test]
    fn preview_keys_never_shadow_global_keys() {
        for (key, _) in PREVIEW {
            assert!(!WORKSPACE.contains(key), "{key} is a workspace key");
            assert_ne!(*key, "ctrl-k", "plain Ctrl+K stays with the terminal");
        }
        for key in ["ctrl-=", "ctrl-0", "ctrl--", "cmd-=", "cmd-0"] {
            assert!(!WORKSPACE.contains(&key), "{key} is terminal/preview only");
        }
        assert!(
            EDITOR
                .iter()
                .any(|(k, a)| *a == EditorKey::TogglePreview && k.ends_with("-k v"))
        );
    }

    #[test]
    fn ctrl_k_stays_with_the_terminal() {
        for key in WORKSPACE {
            assert_ne!(key, "ctrl-k", "Ctrl+K must reach the focused terminal");
        }
        assert_ne!(
            TERMINAL_CLEAR, PALETTE,
            "a terminal binding would shadow the palette"
        );
        if !MAC {
            assert_eq!(PALETTE, "ctrl-shift-k");
            assert_eq!(PALETTE_HINT, "Ctrl Shift K");
        }
    }

    #[test]
    fn file_keys_stay_out_of_the_terminal() {
        assert!(
            !WORKSPACE.contains(&QUICK_OPEN_LOCAL),
            "ctrl-p is never global"
        );
        assert!(!QUICK_OPEN_LOCAL_CONTEXTS.contains(&"Terminal"));
        if !MAC {
            assert_eq!(
                (QUICK_OPEN, SEARCH, EXPLORER),
                ("ctrl-shift-p", "ctrl-shift-f", "ctrl-shift-e")
            );
        }
    }

    #[test]
    fn workspace_keys_are_distinct() {
        for (i, a) in WORKSPACE.iter().enumerate() {
            for b in &WORKSPACE[i + 1..] {
                assert_ne!(a, b);
            }
            assert_ne!(*a, TERMINAL_CLEAR);
        }
    }

    #[test]
    fn editor_keys() {
        for (i, (a, _)) in EDITOR.iter().enumerate() {
            for (b, _) in &EDITOR[i + 1..] {
                assert_ne!(a, b, "editor keys are distinct");
            }
            assert_ne!(*a, TERMINAL_CLEAR);
        }
        let overlap: Vec<&str> = EDITOR
            .iter()
            .map(|(k, _)| *k)
            .filter(|k| WORKSPACE.contains(k))
            .collect();
        assert!(
            overlap.iter().all(|k| EDITOR_EXCEPTIONS.contains(k)),
            "{overlap:?}"
        );
        assert_ne!(PROBLEMS, "ctrl-k");
        assert!(!QUICK_OPEN_LOCAL_CONTEXTS.contains(&"Terminal"));
        assert_ne!(EDITOR_CONTEXT, "Terminal");
        // Every action in the table has a key.
        for k in [
            EditorKey::Save,
            EditorKey::Rename,
            EditorKey::SoftWrap,
            EditorKey::ShowHover,
        ] {
            assert!(EDITOR.iter().any(|(_, a)| *a == k));
        }
    }

    #[test]
    fn ctrl_tab_is_recency_and_page_keys_stay_positional() {
        let key_of = |a: EditorKey| -> Vec<&str> {
            EDITOR
                .iter()
                .filter(|(_, k)| *k == a)
                .map(|(key, _)| *key)
                .collect()
        };
        assert_eq!(key_of(EditorKey::SwitchNext), ["ctrl-tab"]);
        assert_eq!(key_of(EditorKey::SwitchPrevious), ["ctrl-shift-tab"]);
        assert_eq!(
            key_of(EditorKey::NextTab),
            [pick("cmd-alt-right", "ctrl-pagedown")]
        );
        for key in ["ctrl-tab", "ctrl-shift-tab"] {
            assert!(!WORKSPACE.contains(&key), "{key} stays an editor key");
        }
        let search = pick("cmd-e", "ctrl-e");
        assert!(EDITOR.contains(&(search, EditorKey::SearchTabs)));
        assert!(!WORKSPACE.contains(&search), "Ctrl+E reaches terminals");
        assert_ne!(search, TERMINAL_CLEAR);
    }

    #[test]
    fn smart_tab_keys_are_editor_only() {
        for action in SMART_TAB_KEYS {
            let keys: Vec<&str> = EDITOR
                .iter()
                .filter(|(_, a)| *a == action)
                .map(|(k, _)| *k)
                .collect();
            assert_eq!(keys.len(), 1, "{action:?}");
            assert!(!WORKSPACE.contains(&keys[0]), "{action:?} never global");
            assert_ne!(keys[0], "ctrl-k");
        }
    }

    #[test]
    fn change_keys_stay_out_of_the_terminal_and_other_tables() {
        assert_ne!(CHANGES, "ctrl-k");
        assert_ne!(CHANGES, TERMINAL_CLEAR);
        assert_ne!(DIFF_CONTEXT, "Terminal");
        assert_ne!(DIFF_CONTEXT, EDITOR_CONTEXT);
        if !MAC {
            assert_eq!(CHANGES, "ctrl-shift-g");
        }
        for key in [NEXT_CHANGE, PREVIOUS_CHANGE, REVERT_CHANGE] {
            assert!(
                !WORKSPACE.contains(&key),
                "{key} is free in the workspace table"
            );
            assert!(
                EDITOR.iter().all(|(k, _)| *k != key),
                "{key} is not an editor key"
            );
            assert_ne!(key, TERMINAL_CLEAR);
        }
        // Distinct from spec 015's file keys.
        for key in [QUICK_OPEN, QUICK_OPEN_LOCAL, SEARCH, EXPLORER] {
            assert_ne!(CHANGES, key);
            assert_ne!(REVERT_CHANGE, key);
        }
    }

    #[test]
    fn history_key_is_global_and_free() {
        assert!(WORKSPACE.contains(&HISTORY));
        assert_ne!(HISTORY, SEARCH, "search in files keeps its key");
        assert_ne!(HISTORY, PALETTE);
        assert_ne!(HISTORY, TERMINAL_CLEAR);
        assert!(EDITOR.iter().all(|(k, _)| *k != HISTORY));
        for key in ["ctrl-shift-c", "ctrl-shift-v", "ctrl-shift-a"] {
            assert_ne!(HISTORY, key, "terminal copy/paste/select-all keys");
        }
        if !MAC {
            assert_eq!(HISTORY, "ctrl-shift-h");
        }
    }
}
