//! PuTTY-style mouse clipboard policy (spec 001 FR-005).
//!
//! Selecting with the left button copies as soon as the drag ends; the right button pastes.
//! When the program has turned mouse reporting on, every button goes to the program unless
//! Shift is held: Shift+drag selects and Shift+right-click pastes. Keyboard copy and paste
//! (Ctrl+Shift+C / Ctrl+Shift+V) are key bindings; Ctrl+C always reaches the program.

/// A pointer button, independent of the UI toolkit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
}

/// Where a mouse press goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseRoute {
    /// Encode it for the program (mouse reporting is on and Shift is not held).
    Program,
    /// Start a selection; it is copied when the drag ends.
    Select,
    /// Paste the clipboard (bracketed when the program asked for it).
    Paste,
    /// Nothing happens.
    Ignore,
}

/// Routes a mouse press. `mouse_reporting` is whether the program asked for mouse events.
#[must_use]
pub fn route_press(button: PointerButton, shift: bool, mouse_reporting: bool) -> MouseRoute {
    if mouse_reporting && !shift {
        return MouseRoute::Program;
    }
    match button {
        PointerButton::Left => MouseRoute::Select,
        PointerButton::Right => MouseRoute::Paste,
        PointerButton::Middle => MouseRoute::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_mouse_reporting_left_selects_and_right_pastes() {
        assert_eq!(
            route_press(PointerButton::Left, false, false),
            MouseRoute::Select
        );
        assert_eq!(
            route_press(PointerButton::Right, false, false),
            MouseRoute::Paste
        );
        assert_eq!(
            route_press(PointerButton::Middle, false, false),
            MouseRoute::Ignore
        );
        // Shift changes nothing when the program does not report the mouse.
        assert_eq!(
            route_press(PointerButton::Left, true, false),
            MouseRoute::Select
        );
        assert_eq!(
            route_press(PointerButton::Right, true, false),
            MouseRoute::Paste
        );
    }

    #[test]
    fn mouse_reporting_takes_every_button_unless_shift_is_held() {
        for button in [
            PointerButton::Left,
            PointerButton::Middle,
            PointerButton::Right,
        ] {
            assert_eq!(route_press(button, false, true), MouseRoute::Program);
        }
        assert_eq!(
            route_press(PointerButton::Left, true, true),
            MouseRoute::Select
        );
        assert_eq!(
            route_press(PointerButton::Right, true, true),
            MouseRoute::Paste
        );
    }
}
