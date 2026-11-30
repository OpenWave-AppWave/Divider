//! A terminal on libghostty-vt (`ghostty-vt`), ported from the terminal module of
//! [gpui-cn](https://github.com/prabirshrestha/gpui-cn) 0.9.0 (Apache-2.0), which is derived
//! from Herdr (Apache-2.0) with the block, decoration and element structure adapted from
//! Muxy v2 (MIT). See `NOTICE` at the crate root for the full attribution.
//!
//! The pieces:
//!
//! - The engine side, free of GPUI and tested on the build host: [`Engine`] runs a
//!   [`ByteSource`] through a Ghostty terminal on an owner thread and publishes frames
//!   through a latest-wins slot; input goes through a bounded queue that Ctrl+C jumps;
//!   synchronized output (mode 2026) holds frames for at most one second.
//! - The GPUI side (feature `gui`): [`TerminalState`] is the entity holding the latest frame,
//!   the selection and the focus; [`Terminal`] is the element that paints it on one canvas
//!   (merged background quads, one shaped line per row, a row cache keyed by row id,
//!   revision and selection) and routes keys, the pointer and the input method to it.
//!   [`LocalPty`] is the byte source for a local shell (ConPTY on Windows).
//!
//! Divider changes against gpui-cn: GPUI-free channels (`smol`), the gpui-cn theme replaced
//! by the Obserwatorium look (`crate::ui::theme`), PuTTY-style mouse clipboard
//! ([`clipboard::MouseRoute`]), a fixed-grid option for the benchmark, and a screen digest
//! for deterministic replay checks.

pub mod clipboard;
mod core;
mod engine;
pub mod frame;
pub mod headless;
pub mod input;
// Links and selection are pure logic used by the GPUI state; they build (and are tested)
// without the `gui` feature too.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
mod links;
mod options;
pub mod park;
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
mod selection;
mod source;
mod stream;
mod theme;

#[cfg(feature = "gui")]
mod appearance;
#[cfg(feature = "gui")]
mod block;
#[cfg(feature = "gui")]
mod colors;
#[cfg(feature = "gui")]
mod cursor;
#[cfg(feature = "gui")]
mod decoration;
#[cfg(feature = "gui")]
mod element;
#[cfg(feature = "gui")]
mod geometry;
#[cfg(feature = "gui")]
mod images;
#[cfg(feature = "gui")]
mod ime;
#[cfg(feature = "gui")]
mod keys;
#[cfg(all(feature = "gui", unix))]
mod process;
#[cfg(all(feature = "gui", windows))]
mod process_windows;
#[cfg(feature = "gui")]
mod pty;
#[cfg(feature = "gui")]
mod pty_io;
#[cfg(feature = "gui")]
mod shell;
#[cfg(feature = "gui")]
mod state;

pub use engine::{
    ByteHandle, ByteSink, ByteSource, Engine, ExitStatus, ForegroundProcess, InputRejected,
    TerminalSnapshot, TerminalStatus,
};
pub use frame::{
    ImageLayer, ImagePlacement, RowId, TerminalColors, TerminalFrame, TerminalImage, Viewport,
};
pub use input::TerminalInput;
pub use options::{EngineOptions, LocalTerminalOptions, ShellIntegration, WorkingDirectory};
pub use source::{FixtureSource, FrameHandle, FrameSink, FrameSource, StartOptions};
pub use stream::{StreamEvent, StreamPeer, StreamSource};
pub use theme::ThemeError;

#[cfg(feature = "gui")]
pub use appearance::TerminalAppearance;
#[cfg(feature = "gui")]
pub use element::{KEY_CONTEXT, Terminal};
#[cfg(feature = "gui")]
pub use geometry::Geometry;
#[cfg(feature = "gui")]
pub use pty::LocalPty;
#[cfg(feature = "gui")]
pub use state::{TerminalConfig, TerminalEvent, TerminalState};

/// Actions dispatched in the [`KEY_CONTEXT`] key context.
#[cfg(feature = "gui")]
pub mod actions {
    gpui_kit::actions!(
        terminal,
        [
            /// Copy the selection.
            Copy,
            /// Paste the clipboard.
            Paste,
            /// Select the viewport.
            SelectAll,
            /// Clear the screen through the shell.
            Clear,
            /// Scroll to the top of scrollback.
            ScrollToTop,
            /// Scroll to the bottom.
            ScrollToBottom,
            /// Scroll one page toward older output.
            ScrollPageUp,
            /// Scroll one page toward newer output.
            ScrollPageDown,
            /// Scroll one line toward older output.
            ScrollLineUp,
            /// Scroll one line toward newer output.
            ScrollLineDown,
            /// Zoom the font in one point.
            IncreaseFontSize,
            /// Zoom the font out one point.
            DecreaseFontSize,
            /// Go back to the configured font size.
            ResetFontSize,
        ]
    );
}

/// The terminal keys, PuTTY / Windows Terminal style: Ctrl+Shift+C copies, Ctrl+Shift+V and
/// Shift+Insert paste, and Ctrl+C always goes to the program (it is not bound here).
#[cfg(feature = "gui")]
pub fn default_key_bindings() -> Vec<gpui_kit::KeyBinding> {
    use actions::{
        Clear, Copy, DecreaseFontSize, IncreaseFontSize, Paste, ResetFontSize, ScrollLineDown,
        ScrollLineUp, ScrollPageDown, ScrollPageUp, ScrollToBottom, ScrollToTop, SelectAll,
    };
    use gpui_kit::KeyBinding;
    let context = Some(KEY_CONTEXT);
    // Clear sits on Cmd+Shift+K / Ctrl+Shift+L: Cmd+K and Ctrl+Shift+K open the command
    // palette (spec 008), and a terminal-context binding would shadow them.
    let [copy, paste, select_all, clear, larger, plus, smaller, reset] =
        if cfg!(target_os = "macos") {
            [
                "cmd-c",
                "cmd-v",
                "cmd-a",
                crate::keys::TERMINAL_CLEAR,
                "cmd-=",
                "cmd-+",
                "cmd--",
                "cmd-0",
            ]
        } else {
            [
                "ctrl-shift-c",
                "ctrl-shift-v",
                "ctrl-shift-a",
                crate::keys::TERMINAL_CLEAR,
                "ctrl-=",
                "ctrl-+",
                "ctrl--",
                "ctrl-0",
            ]
        };
    vec![
        KeyBinding::new(copy, Copy, context),
        KeyBinding::new(paste, Paste, context),
        KeyBinding::new("shift-insert", Paste, context),
        KeyBinding::new(select_all, SelectAll, context),
        KeyBinding::new(clear, Clear, context),
        KeyBinding::new("shift-pageup", ScrollPageUp, context),
        KeyBinding::new("shift-pagedown", ScrollPageDown, context),
        KeyBinding::new("shift-home", ScrollToTop, context),
        KeyBinding::new("shift-end", ScrollToBottom, context),
        KeyBinding::new("shift-up", ScrollLineUp, context),
        KeyBinding::new("shift-down", ScrollLineDown, context),
        KeyBinding::new(larger, IncreaseFontSize, context),
        KeyBinding::new(plus, IncreaseFontSize, context),
        KeyBinding::new(smaller, DecreaseFontSize, context),
        KeyBinding::new(reset, ResetFontSize, context),
    ]
}
