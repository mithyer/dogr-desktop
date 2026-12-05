//! Pure helpers for what a pointer, a wheel or a shortcut does in a terminal: which mouse bytes a wheel turn makes,
//! how many lines a touchpad gesture scrolls, how fast a selection drag scrolls outside the screen, which keys
//! are copy and paste, and what an input method's composition holds. No window is needed for any of it, so
//! they are tested here and the view only wires them to events.
//!
//! DOGR: the scroll, mouse and selection helpers are ported from herdr-app `src/terminal.rs` at 2d1464e
//! (Apache-2.0, see NOTICE; names kept). Changes: the macOS wheel rule is a parameter instead of a `cfg!`, so both
//! branches are tested on any system; `Composition` and `Shortcut` are ours.
use crate::vt::Vt;
use ghostty_sys::*;
use gpui_kit::{
    Keystroke, Modifiers, MouseButton, Pixels, Point, ScrollDelta, Size, TouchPhase, point,
};
/// The grid as a mouse report needs it: columns, rows, cell width and cell height (device pixels).
pub type GridSize = (u32, u32, f32, f32);
/// A command key of the terminal view (not sent to the program).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// Copy the selection to the clipboard.
    Copy,
    /// Paste the clipboard into the program.
    Paste,
    /// Select the whole screen and its history.
    SelectAll,
    /// Open the find page for the terminal (the view only says so, the app shows the page).
    Find,
}
/// Whether the modifiers are the key that shows links and opens them with a click: Cmd on macOS, Ctrl on the other
/// systems, held alone (no Shift or Alt, which a program's mouse reports and the system's own gestures use).
///
/// # Parameters
/// - `m`: the modifiers held now.
/// - `mac`: whether the macOS rule applies (a parameter, not a `cfg!`, so that both rules are testable here).
///
/// # Returns
/// `true` while links are live.
// TEST:input::tests[the_link_key_is_cmd_on_mac_and_ctrl_elsewhere]
pub fn link_key(m: &Modifiers, mac: bool) -> bool {
    let key = if mac {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    };
    key && !m.alt && !m.shift
}
/// Which command a key press is, if any.
///
/// On macOS the commands are Cmd+C, Cmd+V, Cmd+A and Cmd+F. Elsewhere they use Ctrl+Shift instead,
/// leaving Ctrl+C as the program's interrupt. Shift+Insert also pastes there, and the caller can opt in
/// to treating plain Ctrl+V as paste instead of passing it to the program.
///
/// # Parameters
/// - `k`: the key press.
/// - `mac`: whether the macOS rule applies (a parameter so both rules can be tested).
/// - `plain_ctrl_v`: whether to treat plain Ctrl+V as paste on a non-macOS system.
///
/// # Returns
/// The command, or `None` when the key is for the program (or for the app's own menu).
// TEST:input::tests[shortcuts_follow_the_system, paste_shortcuts_keep_program_keys_separate]
pub fn shortcut(k: &Keystroke, mac: bool, plain_ctrl_v: bool) -> Option<Shortcut> {
    let m = k.modifiers;
    // Match only the two exact chords; in particular, Ctrl+Alt can be AltGr on Windows.
    if !mac && !m.alt && !m.platform && !m.function {
        match k.key.as_str() {
            "v" if plain_ctrl_v && m.control && !m.shift => return Some(Shortcut::Paste),
            "insert" if m.shift && !m.control => return Some(Shortcut::Paste),
            _ => {}
        }
    }
    let chord = if mac {
        m.platform && !m.control && !m.alt && !m.shift
    } else {
        m.control && m.shift && !m.alt && !m.platform
    };
    if !chord {
        return None;
    }
    match k.key.as_str() {
        "c" => Some(Shortcut::Copy),
        "v" => Some(Shortcut::Paste),
        "a" => Some(Shortcut::SelectAll),
        "f" => Some(Shortcut::Find),
        _ => None,
    }
}
/// The modifier keys of a mouse event as libghostty names them (it has no bit for the platform key).
///
/// # Parameters
/// - `m`: the modifiers GPUI reports.
///
/// # Returns
/// Shift, Alt and Ctrl as libghostty's bit set.
// TEST:input::tests[mouse_mods_carry_shift_alt_ctrl_only]
pub fn mouse_mods(m: Modifiers) -> GhosttyMods {
    let mut mods = 0;
    if m.shift {
        mods |= GHOSTTY_MODS_SHIFT as GhosttyMods;
    }
    if m.alt {
        mods |= GHOSTTY_MODS_ALT as GhosttyMods;
    }
    if m.control {
        mods |= GHOSTTY_MODS_CTRL as GhosttyMods;
    }
    mods
}
/// Lines for a macOS mouse wheel event, as Ghostty scrolls them. macOS reports wheel ticks, a slow notch as a
/// fraction of one (often 0.1), so an event counts as at least one tick, times Ghostty's default wheel multiplier of
/// 3, with the fraction dropped.
///
/// # Parameters
/// - `ticks`: the wheel movement in ticks (sign = direction).
///
/// # Returns
/// Whole lines, positive for the same direction as `ticks`.
// TEST:input::tests[macos_wheel_counts_at_least_one_tick_times_three]
pub fn macos_wheel_steps(ticks: f32) -> i32 {
    if ticks == 0.0 {
        return 0;
    }
    (ticks.signum() * ticks.abs().max(1.0) * 3.0).trunc() as i32
}
/// Whole lines to scroll for one scroll event. A touchpad sends many small moves: they add up to a line before one
/// scrolls (as in Zed), and each gesture starts from nothing. Kept under a screen, so turning back is quick.
///
/// # Parameters
/// - `scrolled`: the part of a line left over from earlier events of this gesture (updated).
/// - `phase`: the touch phase of the event.
/// - `lines`: the movement in lines (fractions allowed).
/// - `rows`: the screen height in rows, which caps what is kept.
///
/// # Returns
/// Whole lines to scroll now (0 when the move has not added up to one yet).
// TEST:input::tests[touchpad_moves_add_up_to_whole_lines]
pub fn scroll_steps(scrolled: &mut f32, phase: TouchPhase, lines: f32, rows: f32) -> i32 {
    match phase {
        TouchPhase::Started => {
            *scrolled = 0.0;
            0
        }
        TouchPhase::Moved => {
            let before = scrolled.trunc() as i32;
            *scrolled += lines;
            let after = scrolled.trunc() as i32;
            *scrolled %= rows.max(1.0);
            after - before
        }
        _ => 0,
    }
}
/// Whole lines (vertical) and columns (horizontal) one scroll event turns into.
///
/// # Parameters
/// - `scrolled`: left-over fractions per axis (updated).
/// - `delta`: what the wheel or touchpad reported.
/// - `phase`: the touch phase of the event.
/// - `cell`: the size of one cell (to turn touchpad pixels into lines).
/// - `cols`, `rows`: the screen size in cells.
/// - `speed`: the user's scroll speed factor (1.0 = as Ghostty).
/// - `mac_wheel`: whether wheel notches are counted the macOS way ([`macos_wheel_steps`]).
///
/// # Returns
/// Steps on x and y; positive y is "scroll up" (towards older output).
// TEST:input::tests[macos_wheel_counts_at_least_one_tick_times_three, touchpad_moves_add_up_to_whole_lines]
#[allow(clippy::too_many_arguments)]
pub fn scroll_delta_steps(
    scrolled: &mut Point<f32>,
    delta: ScrollDelta,
    phase: TouchPhase,
    cell: Size<Pixels>,
    cols: u16,
    rows: u16,
    speed: f32,
    mac_wheel: bool,
) -> Point<i32> {
    let lines = match delta {
        // As in Ghostty, a sideways notch moves one column; a vertical one, three lines.
        ScrollDelta::Lines(p) if mac_wheel => {
            if speed == 1.0 {
                return point(macos_wheel_steps(p.x) / 3, macos_wheel_steps(p.y));
            }
            let y = if p.y == 0.0 {
                0.0
            } else {
                p.y.signum() * p.y.abs().max(1.0) * 3.0 * speed
            };
            return point(
                macos_wheel_steps(p.x) / 3,
                scroll_steps(&mut scrolled.y, phase, y, rows as f32),
            );
        }
        ScrollDelta::Lines(p) => p,
        ScrollDelta::Pixels(p) => point(p.x / cell.width, p.y / cell.height),
    };
    point(
        scroll_steps(&mut scrolled.x, phase, lines.x, cols as f32),
        scroll_steps(&mut scrolled.y, phase, lines.y * speed, rows as f32),
    )
}
/// The bytes that wheel steps make for a program that tracks the mouse: buttons 4 and 5 for vertical steps,
/// 6 and 7 for horizontal ones, one press per step.
///
/// # Parameters
/// - `vt`: the screen (its mouse mode decides the encoding).
/// - `steps`: whole steps per axis from [`scroll_delta_steps`].
/// - `mods`: the modifier keys held.
/// - `x`, `y`: the pointer in device pixels inside the grid.
/// - `size`: columns, rows, cell width and height in device pixels.
///
/// # Returns
/// The bytes to send (empty when the program's mouse mode reports nothing).
// TEST:input::tests[wheel_steps_become_mouse_button_presses]
pub fn scroll_mouse_bytes(
    vt: &mut Vt,
    steps: Point<i32>,
    mods: Modifiers,
    x: f32,
    y: f32,
    size: GridSize,
) -> Vec<u8> {
    let mut out = Vec::new();
    for (steps, positive, negative) in [
        (
            steps.y,
            GHOSTTY_MOUSE_BUTTON_FOUR,
            GHOSTTY_MOUSE_BUTTON_FIVE,
        ),
        (
            steps.x,
            GHOSTTY_MOUSE_BUTTON_SIX,
            GHOSTTY_MOUSE_BUTTON_SEVEN,
        ),
    ] {
        let button = if steps > 0 { positive } else { negative };
        for _ in 0..steps.unsigned_abs() {
            out.extend(vt.encode_mouse(
                GHOSTTY_MOUSE_ACTION_PRESS,
                Some(button),
                mouse_mods(mods),
                x,
                y,
                size,
                false,
            ));
        }
    }
    out
}
/// Whether a program that tracks the mouse would get a click: it asked for mouse reports, the pointer is on its screen
/// and Shift is not held (Shift keeps the mouse for the terminal itself, as in every terminal).
///
/// # Parameters
/// - `tracking`: whether the program asked for mouse reports.
/// - `shift`: whether Shift is held.
/// - `on_screen`: whether the pointer is over the terminal's screen (not on a line or a bar around it) and the cells
///   are measured.
///
/// # Returns
/// `true` when [`crate::view::TerminalView`] would send the click to the program instead of using it itself.
// TEST:input::tests[a_program_takes_the_mouse_only_on_its_screen_without_shift]
pub fn program_takes_mouse(tracking: bool, shift: bool, on_screen: bool) -> bool {
    tracking && !shift && on_screen
}
/// Keeps the list of buttons that went down in this view, and says whether an event belongs to the view.
/// A release or a move of a button that never went down here (it went down in another view) is not ours.
///
/// # Parameters
/// - `buttons`: the buttons held down (updated: a press adds, a release removes).
/// - `action`: press, release or motion.
/// - `button`: the button of the event (`None` for plain motion).
///
/// # Returns
/// `false` when the event is for a button that is not down here and must be ignored, otherwise `true`.
// TEST:input::tests[only_buttons_pressed_here_are_followed]
pub fn track_mouse_button(
    buttons: &mut Vec<MouseButton>,
    action: GhosttyMouseAction,
    button: Option<MouseButton>,
) -> bool {
    if let Some(button) = button {
        if action == GHOSTTY_MOUSE_ACTION_PRESS {
            if !buttons.contains(&button) {
                buttons.push(button);
            }
        } else if !buttons.contains(&button) {
            return false;
        } else if action == GHOSTTY_MOUSE_ACTION_RELEASE {
            buttons.retain(|b| *b != button);
        }
    }
    true
}
/// How many lines a selection drag scrolls while the pointer is outside the screen: one per cell of distance,
/// at least 1 and at most 5, up when above and down when below.
///
/// # Parameters
/// - `y`: the pointer's y inside the grid (negative above it).
/// - `cell_height`: height of one cell.
/// - `rows`: the screen height in rows.
///
/// # Returns
/// Signed lines (negative = towards older output); 0 while the pointer is inside the screen.
// TEST:input::tests[selection_autoscroll_only_runs_outside_the_screen_and_caps_speed]
pub fn selection_scroll_lines(y: f32, cell_height: f32, rows: u16) -> isize {
    let height = cell_height * rows as f32;
    let outside = if y < 0.0 {
        y
    } else if y >= height {
        y - height + 1.0
    } else {
        return 0;
    };
    (outside / cell_height).abs().ceil().clamp(1.0, 5.0) as isize
        * if outside < 0.0 { -1 } else { 1 }
}
/// What an input method (Pinyin, Japanese, Korean, dead keys) is composing and has not committed yet.
/// The text is shown at the cursor and is not sent to the program until it is committed. Positions an input method
/// asks about are in UTF-16 units, as the operating systems count them.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Composition {
    /// The preview text, `None` while nothing is being composed.
    text: Option<String>,
}
impl Composition {
    /// The preview text, if any.
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref().filter(|t| !t.is_empty())
    }
    /// Replaces the preview (an empty text ends it).
    ///
    /// # Parameters
    /// - `text`: what the input method shows now.
    pub fn set(&mut self, text: &str) {
        self.text = (!text.is_empty()).then(|| text.to_owned());
    }
    /// Ends the composition (committed, cancelled or unmarked).
    pub fn clear(&mut self) {
        self.text = None;
    }
    /// The slice of the preview an input method asks for.
    ///
    /// # Parameters
    /// - `range`: UTF-16 units asked for (clamped to the text).
    ///
    /// # Returns
    /// The text in the clamped range and the clamped range itself.
    // TEST:input::tests[composition_answers_in_utf16_units]
    pub fn slice(&self, range: std::ops::Range<usize>) -> (String, std::ops::Range<usize>) {
        let units: Vec<u16> = self.text.as_deref().unwrap_or("").encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        (String::from_utf16_lossy(&units[range.clone()]), range)
    }
    /// The length of the preview in UTF-16 units (0 when there is none).
    pub fn len_utf16(&self) -> usize {
        self.text.as_deref().map_or(0, |t| t.encode_utf16().count())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Modifiers, px, size};
    fn key(key: &str, m: Modifiers) -> Keystroke {
        Keystroke {
            modifiers: m,
            key: key.to_owned(),
            key_char: None,
        }
    }
    #[test]
    fn the_link_key_is_cmd_on_mac_and_ctrl_elsewhere() {
        let cmd = Modifiers {
            platform: true,
            ..Default::default()
        };
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert!(link_key(&cmd, true));
        assert!(!link_key(&ctrl, true));
        assert!(link_key(&ctrl, false));
        assert!(!link_key(&cmd, false));
        // Nothing held, or another key with it: links stay quiet.
        assert!(!link_key(&Modifiers::default(), true));
        assert!(!link_key(&Modifiers { shift: true, ..cmd }, true));
        assert!(!link_key(&Modifiers { alt: true, ..cmd }, true));
        assert!(!link_key(
            &Modifiers {
                platform: true,
                control: true,
                ..Default::default()
            },
            true
        ));
    }
    #[test]
    fn shortcuts_follow_the_system() {
        let cmd = Modifiers {
            platform: true,
            ..Default::default()
        };
        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        };
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(shortcut(&key("c", cmd), true, false), Some(Shortcut::Copy));
        assert_eq!(shortcut(&key("v", cmd), true, false), Some(Shortcut::Paste));
        assert_eq!(
            shortcut(&key("a", cmd), true, false),
            Some(Shortcut::SelectAll)
        );
        assert_eq!(shortcut(&key("f", cmd), true, false), Some(Shortcut::Find));
        assert_eq!(
            shortcut(&key("f", ctrl_shift), false, false),
            Some(Shortcut::Find)
        );
        // Ctrl+F alone is a program's own key (a shell moves the cursor forward).
        assert_eq!(shortcut(&key("f", ctrl), false, false), None);
        // Ctrl+C is the program's interrupt on every system; it is never a copy.
        assert_eq!(shortcut(&key("c", ctrl), true, false), None);
        assert_eq!(shortcut(&key("c", ctrl), false, true), None);
        assert_eq!(
            shortcut(&key("c", ctrl_shift), false, false),
            Some(Shortcut::Copy)
        );
        // The other system's chord does nothing.
        assert_eq!(shortcut(&key("c", cmd), false, false), None);
        assert_eq!(shortcut(&key("c", ctrl_shift), true, false), None);
        // Cmd+Shift+C is not copy; other letters are not commands.
        let cmd_shift = Modifiers {
            platform: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(shortcut(&key("c", cmd_shift), true, false), None);
        assert_eq!(shortcut(&key("x", cmd), true, false), None);
    }

    /// Only bare Ctrl+V depends on the switch; extra modifiers and macOS retain their own meaning.
    #[test]
    fn paste_shortcuts_keep_program_keys_separate() {
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        let ctrl_shift = Modifiers {
            shift: true,
            ..ctrl
        };
        assert_eq!(
            shortcut(&key("v", ctrl), false, true),
            Some(Shortcut::Paste)
        );
        for enabled in [false, true] {
            assert_eq!(shortcut(&key("v", ctrl), true, enabled), None);
            assert_eq!(
                shortcut(&key("v", ctrl_shift), false, enabled),
                Some(Shortcut::Paste)
            );
            assert_eq!(
                shortcut(&key("insert", shift), false, enabled),
                Some(Shortcut::Paste)
            );
            assert_eq!(shortcut(&key("insert", shift), true, enabled), None);
            for modifiers in [ctrl, alt, ctrl_shift, Modifiers { alt: true, ..shift }] {
                assert_eq!(shortcut(&key("insert", modifiers), false, enabled), None);
            }
            for modifiers in [
                Modifiers { alt: true, ..ctrl },
                Modifiers {
                    alt: true,
                    ..ctrl_shift
                },
                Modifiers {
                    platform: true,
                    ..ctrl
                },
                Modifiers {
                    function: true,
                    ..ctrl
                },
            ] {
                assert_eq!(shortcut(&key("v", modifiers), false, enabled), None);
            }
        }
        assert_eq!(shortcut(&key("v", ctrl), false, false), None);
    }

    #[test]
    fn mouse_mods_carry_shift_alt_ctrl_only() {
        let all = Modifiers {
            shift: true,
            alt: true,
            control: true,
            platform: true,
            ..Default::default()
        };
        let want = (GHOSTTY_MODS_SHIFT | GHOSTTY_MODS_ALT | GHOSTTY_MODS_CTRL) as GhosttyMods;
        assert_eq!(mouse_mods(all), want);
        assert_eq!(mouse_mods(Modifiers::default()), 0);
    }
    #[test]
    fn macos_wheel_counts_at_least_one_tick_times_three() {
        assert_eq!(macos_wheel_steps(0.0), 0);
        // A slow notch (0.1) still counts as one tick: three lines.
        assert_eq!(macos_wheel_steps(0.1), 3);
        assert_eq!(macos_wheel_steps(-0.1), -3);
        assert_eq!(macos_wheel_steps(2.0), 6);
        // Wheel events at the default speed: sideways moves one column per notch, vertical three lines.
        let mut left = Point::default();
        let cell = size(px(8.), px(18.));
        let steps = scroll_delta_steps(
            &mut left,
            ScrollDelta::Lines(point(1.0, 1.0)),
            TouchPhase::Moved,
            cell,
            80,
            24,
            1.0,
            true,
        );
        assert_eq!((steps.x, steps.y), (1, 3));
        // A faster setting goes through the touchpad accumulator: 1 tick * 3 * 2.0 = 6 lines.
        let mut left = Point::default();
        let steps = scroll_delta_steps(
            &mut left,
            ScrollDelta::Lines(point(0.0, 1.0)),
            TouchPhase::Moved,
            cell,
            80,
            24,
            2.0,
            true,
        );
        assert_eq!(steps.y, 6);
    }
    #[test]
    fn touchpad_moves_add_up_to_whole_lines() {
        let mut left = 0.0;
        assert_eq!(scroll_steps(&mut left, TouchPhase::Started, 0.0, 24.0), 0);
        // Four moves of 0.4 line: 0, 0, 1 (at 1.2), then 0 (at 1.6) and 1 again at 2.0.
        let got: Vec<i32> = (0..5)
            .map(|_| scroll_steps(&mut left, TouchPhase::Moved, 0.4, 24.0))
            .collect();
        assert_eq!(got, vec![0, 0, 1, 0, 1]);
        // A new gesture forgets the leftovers.
        scroll_steps(&mut left, TouchPhase::Started, 0.0, 24.0);
        assert_eq!(left, 0.0);
        // The end of a gesture scrolls nothing.
        assert_eq!(scroll_steps(&mut left, TouchPhase::Ended, 5.0, 24.0), 0);
        // Pixels of a touchpad become lines by the cell height: 36 px is two 18 px lines.
        let mut p = Point::default();
        let cell = size(px(8.), px(18.));
        let steps = scroll_delta_steps(
            &mut p,
            ScrollDelta::Pixels(point(px(0.), px(36.))),
            TouchPhase::Moved,
            cell,
            80,
            24,
            1.0,
            false,
        );
        assert_eq!(steps.y, 2);
    }
    #[test]
    fn wheel_steps_become_mouse_button_presses() {
        let mut vt = Vt::new(80, 24);
        let size = (80, 24, 8.0, 18.0);
        // Without mouse mode in the program there is nothing to report.
        let none = scroll_mouse_bytes(&mut vt, point(0, 2), Modifiers::default(), 10.0, 10.0, size);
        assert!(none.is_empty(), "no mouse mode, got {none:?}");
        // Mouse reporting on (1000) in SGR form (1006): one press report per step, `ESC [ < 64 ; col ; row M` for up.
        vt.write(b"\x1b[?1000h\x1b[?1006h");
        let up = scroll_mouse_bytes(&mut vt, point(0, 2), Modifiers::default(), 10.0, 10.0, size);
        let text = String::from_utf8(up).expect("ascii");
        assert_eq!(text.matches("\x1b[<64;").count(), 2, "{text:?}");
        let down = scroll_mouse_bytes(
            &mut vt,
            point(0, -1),
            Modifiers::default(),
            10.0,
            10.0,
            size,
        );
        assert!(
            String::from_utf8(down)
                .expect("ascii")
                .starts_with("\x1b[<65;")
        );
    }
    #[test]
    fn a_program_takes_the_mouse_only_on_its_screen_without_shift() {
        // Asked for reports, pointer on the screen, no Shift: the program gets the click.
        assert!(program_takes_mouse(true, false, true));
        // Shift keeps the click for the terminal.
        assert!(!program_takes_mouse(true, true, true));
        // A program that never asked for the mouse has nothing to get.
        assert!(!program_takes_mouse(false, false, true));
        // On the pane's line, or before the cells are measured, the click is not on the program's screen.
        assert!(!program_takes_mouse(true, false, false));
    }
    #[test]
    fn only_buttons_pressed_here_are_followed() {
        let mut down = Vec::new();
        // A release of a button that went down elsewhere is not ours.
        assert!(!track_mouse_button(
            &mut down,
            GHOSTTY_MOUSE_ACTION_RELEASE,
            Some(MouseButton::Left)
        ));
        assert!(track_mouse_button(
            &mut down,
            GHOSTTY_MOUSE_ACTION_PRESS,
            Some(MouseButton::Left)
        ));
        assert_eq!(down, vec![MouseButton::Left]);
        // Plain motion is always ours; a drag of the pressed button too.
        assert!(track_mouse_button(
            &mut down,
            GHOSTTY_MOUSE_ACTION_MOTION,
            None
        ));
        assert!(track_mouse_button(
            &mut down,
            GHOSTTY_MOUSE_ACTION_MOTION,
            Some(MouseButton::Left)
        ));
        assert!(!track_mouse_button(
            &mut down,
            GHOSTTY_MOUSE_ACTION_MOTION,
            Some(MouseButton::Right)
        ));
        assert!(track_mouse_button(
            &mut down,
            GHOSTTY_MOUSE_ACTION_RELEASE,
            Some(MouseButton::Left)
        ));
        assert!(down.is_empty());
    }
    #[test]
    fn selection_autoscroll_only_runs_outside_the_screen_and_caps_speed() {
        // 24 rows of 18 px: the screen is 432 px high.
        assert_eq!(selection_scroll_lines(0.0, 18.0, 24), 0);
        assert_eq!(selection_scroll_lines(431.0, 18.0, 24), 0);
        // Just below: one line down; just above: one line up.
        assert_eq!(selection_scroll_lines(432.0, 18.0, 24), 1);
        assert_eq!(selection_scroll_lines(-1.0, 18.0, 24), -1);
        // Further away is faster, but never more than 5 lines.
        assert_eq!(selection_scroll_lines(432.0 + 36.0, 18.0, 24), 3);
        assert_eq!(selection_scroll_lines(5000.0, 18.0, 24), 5);
        assert_eq!(selection_scroll_lines(-5000.0, 18.0, 24), -5);
    }
    #[test]
    fn composition_answers_in_utf16_units() {
        let mut c = Composition::default();
        assert_eq!(c.text(), None);
        assert_eq!(c.len_utf16(), 0);
        // An empty preview is no composition.
        c.set("");
        assert_eq!(c.text(), None);
        // One emoji is two UTF-16 units, a Chinese character one.
        c.set("你😀好");
        assert_eq!(c.len_utf16(), 4);
        assert_eq!(c.slice(1..3), ("😀".to_owned(), 1..3));
        // Asking past the end is clamped, not an error.
        assert_eq!(c.slice(3..99), ("好".to_owned(), 3..4));
        c.clear();
        assert_eq!(c.text(), None);
        assert_eq!(c.slice(0..4), (String::new(), 0..0));
    }
}
