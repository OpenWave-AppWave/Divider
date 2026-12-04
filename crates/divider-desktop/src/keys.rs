//! Workspace shortcuts that must not collide with the terminal (spec 008 contract "Keys").
//!
//! Plain Ctrl+K belongs to the focused terminal (readline kill-line, agents' own bindings), so
//! the command palette sits on Ctrl+Shift+K (Cmd+K on macOS). Pane keys follow Windows
//! Terminal: Alt+Shift+= / Alt+Shift+- split, Ctrl+Shift+W closes, Alt+arrows move focus.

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
pub const QUICK_OPEN_LOCAL_CONTEXTS: [&str; 3] = ["Explorer", "FileCard", "EmptyState"];

/// Every global workspace key.
pub const WORKSPACE: [&str; 11] = [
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
];

#[cfg(test)]
mod tests {
    use super::*;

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
}
