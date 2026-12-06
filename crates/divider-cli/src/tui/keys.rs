//! The prefix key and the bindings after it (contracts/tui.md "Key map"):
//! one table feeds the dispatcher, the hint bar and the `?` overlay.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// A key with modifiers, as the prefix is configured (`ctrl+b`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    code: KeyCode,
    ctrl: bool,
    alt: bool,
}

impl Chord {
    pub const DEFAULT: Chord = Chord {
        code: KeyCode::Char('b'),
        ctrl: true,
        alt: false,
    };

    /// `ctrl+<letter>`, `ctrl+space`, `alt+<letter>` or `f1`–`f12`.
    pub fn parse(text: &str) -> Result<Chord, String> {
        let lower = text.trim().to_ascii_lowercase();
        let bad = || {
            format!("bad prefix {text:?} (use ctrl+<letter>, ctrl+space, alt+<letter> or f1-f12)")
        };
        if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            return (1..=12)
                .contains(&n)
                .then_some(Chord {
                    code: KeyCode::F(n),
                    ctrl: false,
                    alt: false,
                })
                .ok_or_else(bad);
        }
        let (ctrl, key) = if let Some(k) = lower.strip_prefix("ctrl+") {
            (true, k)
        } else if let Some(k) = lower.strip_prefix("alt+") {
            (false, k)
        } else {
            return Err(bad());
        };
        let code = match key {
            "space" if ctrl => KeyCode::Char(' '),
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_lowercase() => {
                KeyCode::Char(char::from(k.as_bytes()[0]))
            }
            _ => return Err(bad()),
        };
        Ok(Chord {
            code,
            ctrl,
            alt: !ctrl,
        })
    }

    pub fn matches(&self, ev: &KeyEvent) -> bool {
        let code = match ev.code {
            KeyCode::Char(c) => KeyCode::Char(c.to_ascii_lowercase()),
            c => c,
        };
        ev.kind != KeyEventKind::Release
            && code == self.code
            && ev.modifiers.contains(KeyModifiers::CONTROL) == self.ctrl
            && ev.modifiers.contains(KeyModifiers::ALT) == self.alt
    }

    /// `^B`, `^Space`, `M-a`, `F12`.
    pub fn label(&self) -> String {
        match self.code {
            KeyCode::F(n) => format!("F{n}"),
            KeyCode::Char(' ') => "^Space".into(),
            KeyCode::Char(c) if self.ctrl => format!("^{}", c.to_ascii_uppercase()),
            KeyCode::Char(c) => format!("M-{c}"),
            _ => "?".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dir {
    Left,
    Down,
    Up,
    Right,
}

/// What a key after the prefix (or a click) does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    NewTab,
    NewCommand,
    SplitRight,
    SplitDown,
    Focus(Dir),
    NextPane,
    Zoom,
    Close,
    Resize(Dir),
    NextTab,
    PrevTab,
    Tab(u8),
    PrevSpace,
    NextSpace,
    RenameSpace,
    Goto,
    Inbox,
    /// The host's ports (spec 018); the TUI lists, never forwards.
    Ports,
    /// History search on this host (spec 019).
    History,
    /// The focused session's recording: on/off, forget (spec 019).
    Record,
    /// Find a file and open it in the host's editor (spec 015).
    Find,
    /// What changed in the repository since the last commit and per turn
    /// (spec 017).
    Changes,
    /// Sessions of any host the daemon reaches (spec 011).
    Attach,
    /// Reconnect the TUI's own connection now, prompts allowed (spec 011).
    Reconnect,
    /// New tab with keys from the vault (spec 010).
    KeysTab,
    /// Grants on this host, revoke, audit, lock (spec 010).
    KeysView,
    /// A new task from a tracker issue (spec 020).
    Task,
    /// The host's tasks (spec 020).
    Tasks,
    Sidebar,
    Copy,
    Help,
    Quit,
}

pub struct Binding {
    /// Keys after the prefix.
    pub keys: &'static [KeyCode],
    pub action: Action,
    /// Key text in the hint bar and help (`v`, `←↓↑→`).
    pub key_label: &'static str,
    /// Short words for the hint bar.
    pub hint: &'static str,
    /// The `?` overlay line.
    pub help: &'static str,
}

const fn c(ch: char) -> KeyCode {
    KeyCode::Char(ch)
}

pub const BINDINGS: &[Binding] = &[
    Binding {
        keys: &[c('v'), c('%')],
        action: Action::SplitRight,
        key_label: "v",
        hint: "split →",
        help: "split right (new shell)",
    },
    Binding {
        keys: &[c('-'), c('"')],
        action: Action::SplitDown,
        key_label: "-",
        hint: "split ↓",
        help: "split down (new shell)",
    },
    Binding {
        keys: &[c('h'), KeyCode::Left],
        action: Action::Focus(Dir::Left),
        key_label: "←↓↑→",
        hint: "move",
        help: "focus left / down / up / right (also h j k l)",
    },
    Binding {
        keys: &[c('j'), KeyCode::Down],
        action: Action::Focus(Dir::Down),
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c('k'), KeyCode::Up],
        action: Action::Focus(Dir::Up),
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c('l'), KeyCode::Right],
        action: Action::Focus(Dir::Right),
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c('c')],
        action: Action::NewTab,
        key_label: "c",
        hint: "new tab",
        help: "new tab with a shell in this space",
    },
    Binding {
        keys: &[c('C')],
        action: Action::NewCommand,
        key_label: "C",
        hint: "run…",
        help: "new tab running a command",
    },
    Binding {
        keys: &[c('x')],
        action: Action::Close,
        key_label: "x",
        hint: "close",
        help: "close the pane (the session keeps running)",
    },
    Binding {
        keys: &[c('z')],
        action: Action::Zoom,
        key_label: "z",
        hint: "zoom",
        help: "zoom / unzoom the pane",
    },
    Binding {
        keys: &[c('o')],
        action: Action::NextPane,
        key_label: "o",
        hint: "next pane",
        help: "next pane",
    },
    Binding {
        keys: &[c('g')],
        action: Action::Goto,
        key_label: "g",
        hint: "goto",
        help: "goto picker (all sessions)",
    },
    Binding {
        keys: &[c('i')],
        action: Action::Inbox,
        key_label: "i",
        hint: "inbox",
        help: "inbox: blocked and done sessions",
    },
    Binding {
        keys: &[c('t')],
        action: Action::Task,
        key_label: "t",
        hint: "task",
        help: "new task from an issue",
    },
    Binding {
        keys: &[c('T')],
        action: Action::Tasks,
        key_label: "T",
        hint: "tasks",
        help: "tasks",
    },
    Binding {
        keys: &[c('P')],
        action: Action::Ports,
        key_label: "P",
        hint: "ports",
        help: "ports of the host's sessions",
    },
    Binding {
        keys: &[c('/')],
        action: Action::History,
        key_label: "/",
        hint: "history",
        help: "search history of sessions and agent transcripts",
    },
    Binding {
        keys: &[c('W')],
        action: Action::Record,
        key_label: "W",
        hint: "record",
        help: "record history of this session on/off, forget it",
    },
    Binding {
        keys: &[c('f')],
        action: Action::Find,
        key_label: "f",
        hint: "file",
        help: "find a file and open it in $EDITOR",
    },
    Binding {
        keys: &[c('D')],
        action: Action::Changes,
        key_label: "D",
        hint: "changes",
        help: "changes since the last commit, per agent turn",
    },
    Binding {
        keys: &[c('a')],
        action: Action::Attach,
        key_label: "a",
        hint: "attach",
        help: "attach: sessions of any host",
    },
    Binding {
        keys: &[c('R')],
        action: Action::Reconnect,
        key_label: "R",
        hint: "reconnect",
        help: "reconnect now (may ask for a password)",
    },
    Binding {
        keys: &[c('b')],
        action: Action::Sidebar,
        key_label: "b",
        hint: "sidebar",
        help: "show / hide the sidebar",
    },
    Binding {
        keys: &[c('[')],
        action: Action::Copy,
        key_label: "[",
        hint: "scroll",
        help: "scroll / copy mode",
    },
    Binding {
        keys: &[c('n')],
        action: Action::NextTab,
        key_label: "n p",
        hint: "tabs",
        help: "next / previous tab (1-9: tab by number)",
    },
    Binding {
        keys: &[c('p')],
        action: Action::PrevTab,
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c(')')],
        action: Action::NextSpace,
        key_label: "( )",
        hint: "spaces",
        help: "previous / next space",
    },
    Binding {
        keys: &[c('(')],
        action: Action::PrevSpace,
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c('r')],
        action: Action::RenameSpace,
        key_label: "r",
        hint: "rename",
        help: "rename this space",
    },
    Binding {
        keys: &[c('H')],
        action: Action::Resize(Dir::Left),
        key_label: "H J K L",
        hint: "resize",
        help: "resize the pane",
    },
    Binding {
        keys: &[c('J')],
        action: Action::Resize(Dir::Down),
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c('K')],
        action: Action::Resize(Dir::Up),
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c('L')],
        action: Action::Resize(Dir::Right),
        key_label: "",
        hint: "",
        help: "",
    },
    Binding {
        keys: &[c('S')],
        action: Action::KeysTab,
        key_label: "S",
        hint: "keys tab",
        help: "new tab with keys from the vault",
    },
    Binding {
        keys: &[c('V')],
        action: Action::KeysView,
        key_label: "V",
        hint: "keys",
        help: "keys on this host: revoke, audit, lock",
    },
    Binding {
        keys: &[c('?')],
        action: Action::Help,
        key_label: "?",
        hint: "keys",
        help: "this key map",
    },
    Binding {
        keys: &[c('q'), c('d')],
        action: Action::Quit,
        key_label: "q",
        hint: "quit",
        help: "quit (every session keeps running)",
    },
];

/// The action of a key pressed after the prefix.
pub fn action_for(ev: &KeyEvent) -> Option<Action> {
    if let KeyCode::Char(d @ '1'..='9') = ev.code {
        // '1'..='9' is ASCII.
        return Some(Action::Tab(d as u8 - b'1'));
    }
    BINDINGS
        .iter()
        .find(|b| b.keys.contains(&ev.code))
        .map(|b| b.action)
}

/// The binding that documents `action`.
pub fn binding(action: Action) -> Option<&'static Binding> {
    BINDINGS
        .iter()
        .find(|b| b.action == action && !b.key_label.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn prefix_parses_matches_and_labels() {
        let b = Chord::parse("ctrl+b").unwrap();
        assert_eq!(b, Chord::DEFAULT);
        assert_eq!(b.label(), "^B");
        assert!(b.matches(&key(KeyCode::Char('b'), KeyModifiers::CONTROL)));
        assert!(!b.matches(&key(KeyCode::Char('b'), KeyModifiers::NONE)));
        assert!(!b.matches(&key(
            KeyCode::Char('b'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        )));
        let a = Chord::parse(" Alt+A ").unwrap();
        assert_eq!(a.label(), "M-a");
        assert!(a.matches(&key(KeyCode::Char('a'), KeyModifiers::ALT)));
        assert_eq!(Chord::parse("ctrl+space").unwrap().label(), "^Space");
        assert_eq!(Chord::parse("F12").unwrap().label(), "F12");
        for bad in [
            "b",
            "ctrl+",
            "ctrl+bb",
            "ctrl+1",
            "alt+space",
            "f13",
            "shift+a",
            "",
        ] {
            assert!(Chord::parse(bad).is_err(), "{bad}");
        }
        let mut release = key(KeyCode::Char('b'), KeyModifiers::CONTROL);
        release.kind = KeyEventKind::Release;
        assert!(!b.matches(&release));
    }

    #[test]
    fn bindings_are_unique_and_documented() {
        let mut seen = std::collections::HashSet::new();
        for b in BINDINGS {
            for k in b.keys {
                assert!(seen.insert(*k), "{k:?} bound twice");
            }
            // Unlabelled entries continue the labelled one above them
            // (`←↓↑→` documents all four moves).
            assert!(
                !BINDINGS[0].key_label.is_empty(),
                "the key map starts with a labelled binding"
            );
        }
        for action in [
            Action::NewTab,
            Action::SplitRight,
            Action::SplitDown,
            Action::Quit,
            Action::Help,
            Action::Goto,
            Action::Inbox,
            Action::Find,
            Action::Attach,
            Action::Reconnect,
            Action::KeysTab,
            Action::KeysView,
            Action::Task,
            Action::Tasks,
        ] {
            assert!(binding(action).is_some_and(|b| !b.hint.is_empty()));
        }
        assert_eq!(
            action_for(&key(KeyCode::Char('3'), KeyModifiers::NONE)),
            Some(Action::Tab(2))
        );
        assert_eq!(
            action_for(&key(KeyCode::Char('%'), KeyModifiers::SHIFT)),
            Some(Action::SplitRight)
        );
        assert_eq!(
            action_for(&key(KeyCode::Left, KeyModifiers::NONE)),
            Some(Action::Focus(Dir::Left))
        );
        assert_eq!(
            action_for(&key(KeyCode::Char('Q'), KeyModifiers::SHIFT)),
            None
        );
    }
}
