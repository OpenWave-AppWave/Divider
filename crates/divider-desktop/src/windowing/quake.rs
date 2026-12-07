//! The quake window's logic (data-model.md QuakeSettings, QuakeRecord, QuakeState): its key, the
//! programs that keep Ctrl+`, its frame on a monitor and the 200 ms reveal.

/// A rectangle in physical pixels (Win32).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// The reveal and conceal take this long (Windows Terminal's `dropdownDuration`).
pub const REVEAL_MS: u64 = 200;

/// A key that is not a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    Space,
    Tab,
    Enter,
    Escape,
    Backspace,
    Insert,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    Pause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    /// F1–F24.
    F(u8),
    Named(Named),
}

/// A parsed `quake.hotkey`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: Key,
}

/// The default key.
pub const DEFAULT_HOTKEY: &str = "ctrl-`";

impl Hotkey {
    /// Parses GPUI keystroke syntax (`ctrl-\``, `win-\``, `ctrl-alt-f12`); at least one of
    /// ctrl/alt/shift/win and exactly one key.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim().to_ascii_lowercase();
        let bad = || format!("not a key: {text:?}");
        // A trailing "-" after a separator is the minus key itself ("ctrl--").
        let (mods, key) = match text.strip_suffix("--") {
            Some(rest) => (rest, "-"),
            None => text.rsplit_once('-').ok_or_else(bad)?,
        };
        let mut hotkey = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            key: parse_key(key).ok_or_else(bad)?,
        };
        for m in mods.split('-') {
            match m {
                "ctrl" | "control" => hotkey.ctrl = true,
                "alt" => hotkey.alt = true,
                "shift" => hotkey.shift = true,
                "win" | "super" | "cmd" | "platform" => hotkey.win = true,
                _ => return Err(bad()),
            }
        }
        if !(hotkey.ctrl || hotkey.alt || hotkey.shift || hotkey.win) {
            return Err(format!("{text:?} needs Ctrl, Alt, Shift or Win"));
        }
        Ok(hotkey)
    }

    /// The setting's key, or the default with a log line.
    #[must_use]
    pub fn from_setting(text: &str) -> Self {
        Self::parse(text).unwrap_or_else(|e| {
            eprintln!("divider: quake.hotkey {e}; using {DEFAULT_HOTKEY}");
            Self::parse(DEFAULT_HOTKEY).expect("the default key parses")
        })
    }

    /// How the key reads in a notice ("Ctrl+`").
    #[must_use]
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ] {
            if on {
                parts.push(name.to_owned());
            }
        }
        parts.push(match self.key {
            Key::Char(c) => c.to_uppercase().to_string(),
            Key::F(n) => format!("F{n}"),
            Key::Named(n) => format!("{n:?}"),
        });
        parts.join("+")
    }
}

fn parse_key(key: &str) -> Option<Key> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        return (!c.is_whitespace()).then_some(Key::Char(c));
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return (1..=24).contains(&n).then_some(Key::F(n));
    }
    let named = match key {
        "space" => Named::Space,
        "tab" => Named::Tab,
        "enter" | "return" => Named::Enter,
        "escape" | "esc" => Named::Escape,
        "backspace" => Named::Backspace,
        "insert" => Named::Insert,
        "delete" => Named::Delete,
        "home" => Named::Home,
        "end" => Named::End,
        "pageup" => Named::PageUp,
        "pagedown" => Named::PageDown,
        "up" => Named::Up,
        "down" => Named::Down,
        "left" => Named::Left,
        "right" => Named::Right,
        "pause" => Named::Pause,
        _ => return None,
    };
    Some(Key::Named(named))
}

/// The Windows virtual-key code of a key that is not a character (characters go through the
/// keyboard layout, `VkKeyScanW`).
#[must_use]
pub fn virtual_key(key: Key) -> Option<u32> {
    Some(match key {
        Key::Char(_) => return None,
        Key::F(n) => 0x70 + u32::from(n) - 1,
        Key::Named(n) => match n {
            Named::Space => 0x20,
            Named::Tab => 0x09,
            Named::Enter => 0x0D,
            Named::Escape => 0x1B,
            Named::Backspace => 0x08,
            Named::Insert => 0x2D,
            Named::Delete => 0x2E,
            Named::Home => 0x24,
            Named::End => 0x23,
            Named::PageUp => 0x21,
            Named::PageDown => 0x22,
            Named::Up => 0x26,
            Named::Down => 0x28,
            Named::Left => 0x25,
            Named::Right => 0x27,
            Named::Pause => 0x13,
        },
    })
}

/// `VK_OEM_3`, the US key of `` ` `` (the fallback when the layout has no such character).
pub const VK_OEM_3: u32 = 0xC0;

/// The file name of a program path (`C:\…\Code.exe` → `Code.exe`).
fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// The foreground program `image` keeps the key (case-insensitive file names).
#[must_use]
pub fn passes_through(image: &str, list: &[String]) -> bool {
    let name = file_name(image);
    !name.is_empty()
        && list
            .iter()
            .any(|entry| file_name(entry).eq_ignore_ascii_case(name))
}

/// The quake frame on a work area: full width, top edge at the top, `height` of its height.
#[must_use]
pub fn quake_frame(work: RectPx, height: f32) -> RectPx {
    let fraction = super::state::clamp_quake_height(height);
    #[allow(clippy::cast_possible_truncation)]
    let h = ((work.h as f32) * fraction).round() as i32;
    RectPx {
        x: work.x,
        y: work.y,
        w: work.w,
        h: h.clamp(1, work.h.max(1)),
    }
}

/// The height fraction a frame of `h` px on a work area of `work_h` px means (bottom-edge resize).
#[must_use]
pub fn height_of(h: i32, work_h: i32) -> f32 {
    if work_h <= 0 {
        return super::state::QUAKE_HEIGHT_DEFAULT;
    }
    super::state::clamp_quake_height(h as f32 / work_h as f32)
}

/// The revealed height after `elapsed_ms` of a `duration_ms` reveal (linear, clamped);
/// `duration_ms == 0` (animations off) is the full height at once.
#[must_use]
pub fn reveal_height(elapsed_ms: u64, duration_ms: u64, full: i32) -> i32 {
    if duration_ms == 0 || elapsed_ms >= duration_ms {
        return full.max(0);
    }
    #[allow(clippy::cast_possible_truncation)]
    let h = (full as f64 * elapsed_ms as f64 / duration_ms as f64).round() as i32;
    h.clamp(0, full.max(0))
}

/// Whether the quake window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visible {
    /// Never summoned this run.
    Absent,
    Hidden,
    Shown,
}

/// What a press asks the window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Frame on the mouse's monitor, show, reveal.
    Show,
    /// Conceal, then hide.
    Hide,
    /// Re-frame on the mouse's monitor and take the foreground, no animation.
    BringForward,
    /// An animation runs: it turns around from where it is.
    Reverse,
}

/// The toggle state machine with its running animation (data-model.md QuakeState).
#[derive(Clone, Debug)]
pub struct QuakeState {
    pub visible: Visible,
    /// The monitor it was framed on (the platform's monitor handle).
    pub monitor: Option<isize>,
    motion: Option<Motion>,
}

/// An animation as a progress line: `progress(t) = p0 + dir · (t − t0) / duration`.
#[derive(Clone, Copy, Debug)]
struct Motion {
    p0: f64,
    t0: u64,
    revealing: bool,
}

impl Default for QuakeState {
    fn default() -> Self {
        Self {
            visible: Visible::Absent,
            monitor: None,
            motion: None,
        }
    }
}

impl QuakeState {
    /// A press of the key at `now_ms`.
    pub fn toggle(
        &mut self,
        now_ms: u64,
        duration_ms: u64,
        foreground_is_quake: bool,
        mouse_monitor: isize,
    ) -> Step {
        if let Some(m) = self.motion {
            let p = m.progress(now_ms, duration_ms);
            self.motion = Some(Motion {
                p0: p,
                t0: now_ms,
                revealing: !m.revealing,
            });
            return Step::Reverse;
        }
        match self.visible {
            Visible::Absent | Visible::Hidden => {
                self.monitor = Some(mouse_monitor);
                self.start(now_ms, duration_ms, 0., true);
                Step::Show
            }
            Visible::Shown if foreground_is_quake && self.monitor == Some(mouse_monitor) => {
                self.start(now_ms, duration_ms, 1., false);
                Step::Hide
            }
            Visible::Shown => {
                self.monitor = Some(mouse_monitor);
                Step::BringForward
            }
        }
    }

    fn start(&mut self, now_ms: u64, duration_ms: u64, p0: f64, revealing: bool) {
        if duration_ms == 0 {
            self.visible = if revealing {
                Visible::Shown
            } else {
                Visible::Hidden
            };
            self.motion = None;
        } else {
            // Shown while it reveals or conceals; `tick` settles it.
            self.visible = Visible::Shown;
            self.motion = Some(Motion {
                p0,
                t0: now_ms,
                revealing,
            });
        }
    }

    /// An animation frame: the height to show (of `full`) and whether the animation ended (then
    /// `visible` is settled: `Shown`, or `Hidden` after a conceal). `None` without animation.
    pub fn tick(&mut self, now_ms: u64, duration_ms: u64, full: i32) -> Option<(i32, bool)> {
        let m = self.motion?;
        let p = m.progress(now_ms, duration_ms);
        #[allow(clippy::cast_possible_truncation)]
        let h = ((full as f64) * p).round() as i32;
        let done = if m.revealing { p >= 1. } else { p <= 0. };
        if done {
            self.motion = None;
            self.visible = if m.revealing {
                Visible::Shown
            } else {
                Visible::Hidden
            };
        }
        Some((h.clamp(0, full.max(0)), done))
    }

    /// The window was hidden from outside (Alt+F4, system menu Close).
    pub fn hidden(&mut self) {
        self.motion = None;
        if self.visible != Visible::Absent {
            self.visible = Visible::Hidden;
        }
    }

    #[must_use]
    pub fn animating(&self) -> bool {
        self.motion.is_some()
    }

    /// The running animation reveals (else it conceals or nothing runs).
    #[must_use]
    pub fn revealing(&self) -> bool {
        self.motion.is_some_and(|m| m.revealing)
    }
}

impl Motion {
    fn progress(&self, now_ms: u64, duration_ms: u64) -> f64 {
        if duration_ms == 0 {
            return if self.revealing { 1. } else { 0. };
        }
        let dt = now_ms.saturating_sub(self.t0) as f64 / duration_ms as f64;
        let p = if self.revealing {
            self.p0 + dt
        } else {
            self.p0 - dt
        };
        p.clamp(0., 1.)
    }
}
