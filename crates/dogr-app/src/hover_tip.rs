//! The look and the timing of the hover hint: when the pointer rests on a first-level button of the main window for a
//! moment, a small translucent dark bubble with light text and an arrow that points at the button says what the button
//! does.
//!
//! "First-level" means the buttons drawn straight in the window (the bars, the corner buttons, the pane's top line);
//! the buttons inside a pop window or a dialog are not given one, because the page they live on already explains them.
//!
//! The bubble is always dark with light text, on a light theme and on a dark one. Every colour still comes from the
//! theme (project rule 5): [`bubble_colours`] takes the darker of the theme's background and foreground colours for the
//! fill and the lighter one for the text, so no colour is written here as a literal.
//!
//! The wait differs by kind: a button's explanation comes after a second ([`SHOW_DELAY`]), the whole of a cut text after
//! a short moment ([`CUT_DELAY`]), because the person who rests the pointer on "abc..." wants to read the rest now.
//!
//! This file holds only the pure part (the colours, the delays and the test for a cut text). The bubble itself is `pop_window::Hint::hover` (the
//! same arrow as every pop window), and the wiring (which button is hovered, the timer, the drawing) lives in
//! `ui/hover_area.rs`.

use gpui_kit::Hsla;
use std::time::Duration;

/// How long the pointer must rest on a button before its hint shows. Half a second pops up while the pointer is only
/// passing over; a second feels deliberate.
pub const SHOW_DELAY: Duration = Duration::from_millis(1000);

/// How long the pointer must rest on a text that is cut with an ellipsis before its whole content shows. Short on
/// purpose: the hint only exists for a text that really is cut, so a quick one cannot pop up on every pass over a card
/// (a text that fits shows nothing), and the person reading "abc..." wants the rest at once. It is still long enough
/// that a pointer crossing the list does not flash a bubble on every card it passes.
pub const CUT_DELAY: Duration = Duration::from_millis(150);

/// How opaque the fill is (the window shows through a little).
pub const FILL: f32 = 0.85;

/// How strong the thin edge line is, as a share of the text colour; it keeps the bubble readable on a dark theme, where
/// its fill is close to the window's own.
pub const EDGE: f32 = 0.3;

/// What a hover hint says, which decides the picture in front of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An explanation of what a button does: a circle with a question mark in front.
    Help,
    /// A text that the screen could only show cut, shown whole: a circle with an i in front.
    Full,
}

impl Kind {
    /// How long the pointer must rest before a hint of this kind shows.
    ///
    /// # Returns
    /// [`SHOW_DELAY`] for the explanation of a button, [`CUT_DELAY`] for a cut text shown whole.
    // TEST:hover_tip::tests[a_cut_text_shows_sooner_than_a_button_hint]
    pub fn delay(self) -> Duration {
        match self {
            Kind::Help => SHOW_DELAY,
            Kind::Full => CUT_DELAY,
        }
    }

    /// The asset path of the picture that goes in front of the hint's text.
    ///
    /// # Returns
    /// The path of a one-colour picture (see `icons::HELP_PATH` and `icons::INFO_PATH`).
    // TEST:hover_tip::tests[each_kind_has_its_own_picture]
    pub fn picture(self) -> &'static str {
        match self {
            Kind::Help => crate::icons::HELP_PATH,
            Kind::Full => crate::icons::INFO_PATH,
        }
    }
}

/// The text of a shortcut that is the command key (Cmd on macOS, Ctrl elsewhere) and one more key, as shown in the
/// shortcut line of a hover hint.
///
/// # Parameters
/// - `key`: the second key, such as `,`.
///
/// # Returns
/// `Cmd+,` on macOS and `Ctrl+,` elsewhere.
// TEST:hover_tip::tests[the_command_key_is_named_for_the_system]
pub fn command_caps(key: &str) -> String {
    let command = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    format!("{command}+{key}")
}

/// The colours of the bubble: the fill (translucent) and the text.
///
/// The darker of the two theme colours is the fill and the lighter one the text, so the bubble is dark with light text
/// whatever the theme is. When both are equally light the background is the fill.
///
/// # Parameters
/// - `background`: the theme's background colour.
/// - `foreground`: the theme's text colour.
///
/// # Returns
/// `(fill, ink)`: the fill with its see-through alpha applied, and the full-strength text colour.
// TEST:hover_tip::tests[the_bubble_is_dark_with_light_text_on_either_theme]
pub fn bubble_colours(background: Hsla, foreground: Hsla) -> (Hsla, Hsla) {
    let (dark, light) = if foreground.l < background.l {
        (foreground, background)
    } else {
        (background, foreground)
    };
    (dark.opacity(FILL), light)
}

/// Whether a text is cut: the engine draws a text that does not fit as a shorter one that ends with an ellipsis, so a
/// text that is drawn differently from how it was given has been cut.
///
/// # Parameters
/// - `given`: the text as it was given to the element.
/// - `drawn`: the text as the engine shaped it (`TextLayout::text`).
///
/// # Returns
/// `true` when the drawn text is not the whole given text.
// TEST:hover_tip::tests[a_text_is_cut_when_the_drawn_text_differs]
pub fn is_cut(given: &str, drawn: &str) -> bool {
    given != drawn
}

#[cfg(test)]
mod tests {
    use super::{CUT_DELAY, FILL, Kind, SHOW_DELAY, bubble_colours, command_caps, is_cut};
    use gpui_kit::hsla;

    /// The two kinds of hint use two different pictures, both of them ones the app serves.
    // TEST:hover_tip[Kind::picture]
    #[test]
    fn each_kind_has_its_own_picture() {
        use gpui_kit::AssetSource;
        assert_ne!(Kind::Help.picture(), Kind::Full.picture());
        for kind in [Kind::Help, Kind::Full] {
            assert!(crate::icons::Assets.load(kind.picture()).unwrap().is_some());
        }
    }

    /// A cut text shows its whole content after a short moment; a button's explanation keeps the longer wait, and the
    /// short one is still a real wait (not zero), so a pointer that only passes over a card shows nothing.
    // TEST:hover_tip[Kind::delay]
    #[test]
    fn a_cut_text_shows_sooner_than_a_button_hint() {
        assert_eq!(Kind::Help.delay(), SHOW_DELAY);
        assert_eq!(Kind::Full.delay(), CUT_DELAY);
        assert!(CUT_DELAY < SHOW_DELAY);
        assert!(CUT_DELAY >= std::time::Duration::from_millis(100));
    }

    /// The command key is Cmd on macOS and Ctrl elsewhere, followed by the other key.
    // TEST:hover_tip[command_caps]
    #[test]
    fn the_command_key_is_named_for_the_system() {
        let caps = command_caps(",");
        assert!(caps.ends_with("+,"));
        assert_eq!(caps.starts_with("Cmd"), cfg!(target_os = "macos"));
    }

    /// A light theme (dark text on a light background) and a dark one both get a dark fill and light text.
    // TEST:hover_tip[bubble_colours]
    #[test]
    fn the_bubble_is_dark_with_light_text_on_either_theme() {
        let light_bg = hsla(0.0, 0.0, 0.95, 1.0);
        let dark_fg = hsla(0.0, 0.0, 0.1, 1.0);
        // Light theme: the text colour of the theme is the dark one.
        let (fill, ink) = bubble_colours(light_bg, dark_fg);
        assert!((fill.l - 0.1).abs() < 1e-6 && (ink.l - 0.95).abs() < 1e-6);
        assert!((fill.a - FILL).abs() < 1e-6, "the fill is see-through");
        assert!((ink.a - 1.0).abs() < 1e-6, "the text is solid");
        // Dark theme: the background is the dark one.
        let (fill, ink) = bubble_colours(dark_fg, light_bg);
        assert!((fill.l - 0.1).abs() < 1e-6 && (ink.l - 0.95).abs() < 1e-6);
    }

    /// A text drawn as given is whole; one drawn shorter, with the ellipsis, is cut.
    // TEST:hover_tip[is_cut]
    #[test]
    fn a_text_is_cut_when_the_drawn_text_differs() {
        assert!(!is_cut("a whole name", "a whole name"));
        assert!(is_cut("a name that is far too long", "a name that is…"));
        assert!(!is_cut("", ""));
    }

    /// Two equally light colours still give a fill and a text (the background is the fill).
    // TEST:hover_tip[bubble_colours]
    #[test]
    fn equal_lightness_uses_the_background_as_the_fill() {
        let a = hsla(0.1, 0.5, 0.5, 1.0);
        let b = hsla(0.6, 0.5, 0.5, 1.0);
        let (fill, ink) = bubble_colours(a, b);
        assert!((fill.h - a.h).abs() < 1e-6 && (ink.h - b.h).abs() < 1e-6);
    }
}
