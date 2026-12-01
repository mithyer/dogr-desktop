//! The state of the pointer that a window toolkit does not report to a view that is not being clicked.
//!
//! One question lives here: is the primary mouse button held right now? A terminal view asks it while a window
//! border is dragged, because the drag's events go to the window frame and the view only sees its size change.

/// Is the primary (left) mouse button held down, in any window of the session?
///
/// # Returns
/// `true` while the button is down. On a system where the answer is not known yet this is always `false`, which
/// leaves the caller on its plain timer (no behaviour is lost, only the wait for the release).
// TEST:pointer::tests[the_button_state_can_be_asked]
pub fn primary_button_down() -> bool {
    imp::primary_button_down()
}

/// macOS: CoreGraphics keeps the button state of the whole login session, so the answer is right while the
/// window frame (not our view) owns the drag.
#[cfg(target_os = "macos")]
mod imp {
    /// `kCGEventSourceStateCombinedSessionState`: the state of all event sources together.
    const COMBINED_SESSION_STATE: i32 = 0;
    /// `kCGMouseButtonLeft`.
    const MOUSE_BUTTON_LEFT: u32 = 0;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        /// CoreGraphics' own question "is this button down in this event source state?".
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    }

    /// See [`super::primary_button_down`].
    pub(super) fn primary_button_down() -> bool {
        // SAFETY: a plain function of two integers with no pointers; it only reads the session's state.
        unsafe { CGEventSourceButtonState(COMBINED_SESSION_STATE, MOUSE_BUTTON_LEFT) }
    }
}

/// Linux and Windows: not answered yet (checked on those systems when they are built, see AGENTS.md rule 6).
#[cfg(not(target_os = "macos"))]
mod imp {
    /// See [`super::primary_button_down`].
    pub(super) fn primary_button_down() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::primary_button_down;

    /// The question can be asked from a test process without a window and without a crash; nobody holds the
    /// button on the machine that runs the tests, so the answer is only checked to be a plain bool.
    #[test]
    fn the_button_state_can_be_asked() {
        let _held: bool = primary_button_down();
    }
}
