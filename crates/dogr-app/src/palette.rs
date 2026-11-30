//! Colours of the app: the theme's tokens turned into what the windows draw with.
//!
//! Every colour on screen comes from a theme (AGENTS.md rule 5): the tokens of [`dogr_theme`] are read here, once, into
//! a [`Palette`] for our own drawing, into the terminal's colours, and into the UI toolkit's theme (so its resize
//! handles, scroll bars and buttons match). No other module writes a colour.
use dogr_term::vt::{Rgb, Theme as TerminalTheme};
use dogr_theme::Theme as Tokens;
use gpui_kit::component::scroll::ScrollbarMode;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::*;

/// A token as a GPUI colour.
///
/// # Parameters
/// - `tokens`: the resolved theme.
/// - `name`: the token, such as `canvas`.
///
/// # Returns
/// The colour (with its alpha for a `#rrggbbaa` token); magenta when the token is missing, so a mistake shows.
pub fn colour(tokens: &Tokens, name: &str) -> Hsla {
    match dogr_theme::rgba(tokens, name) {
        Some([r, g, b, a]) => Rgba {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
        .into(),
        None => rgb(0xff00ff).into(),
    }
}

/// The colours the three columns are drawn with, named like the tokens (and like the iOS app's palette).
#[derive(Clone)]
pub struct Palette {
    /// Behind the cards (the page).
    pub canvas: Hsla,
    /// Bars and the spaces column.
    pub chrome: Hsla,
    /// Cards and the machines column.
    pub popover: Hsla,
    /// A slightly lifted surface.
    pub raised: Hsla,
    /// Under the pointer.
    pub hover: Hsla,
    /// The chosen row.
    pub selected: Hsla,
    /// Lines between things.
    pub border: Hsla,
    /// The terminal's page colour.
    pub background: Hsla,
    /// Normal text.
    pub foreground: Hsla,
    /// Quiet text.
    pub muted: Hsla,
    /// Quieter text and disabled things.
    pub dim: Hsla,
    /// The accent (chosen outline, solid buttons).
    pub accent: Hsla,
    /// Text on the accent.
    pub accent_foreground: Hsla,
    /// A pane whose agent works.
    pub working: Hsla,
    /// A pane that waits for the person.
    pub blocked: Hsla,
    /// A pane whose agent has finished.
    pub done: Hsla,
    /// A pane where nothing happens.
    pub idle: Hsla,
    /// The six colours a space can have (the same order as `workspaces::COLOUR_TOKENS`: cyan, yellow, blue, magenta, green,
    /// red), read from the theme's ANSI colours so no literal colour is drawn.
    pub space: [Hsla; 6],
}

impl Palette {
    /// Reads the palette from a theme.
    ///
    /// # Parameters
    /// - `tokens`: the resolved theme.
    pub fn new(tokens: &Tokens) -> Palette {
        let c = |name: &str| colour(tokens, name);
        Palette {
            canvas: c("canvas"),
            chrome: c("chrome"),
            popover: c("popover"),
            raised: c("raised"),
            hover: c("hover"),
            selected: c("selected"),
            border: c("border"),
            background: c("background"),
            foreground: c("foreground"),
            muted: c("muted"),
            dim: c("dim"),
            accent: c("accent"),
            accent_foreground: c("accent_foreground"),
            working: c("working"),
            blocked: c("blocked"),
            done: c("done"),
            idle: c("idle"),
            space: crate::workspaces::COLOUR_TOKENS.map(c),
        }
    }
}

/// The terminal's colours from a theme: its background, foreground, cursor, selection and the sixteen ANSI colours.
///
/// # Parameters
/// - `tokens`: the resolved theme.
///
/// # Returns
/// The colours for `Vt::set_theme` and `TerminalView::set_theme`.
/// TEST:palette::tests[terminal_theme_reads_the_tokens]
pub fn terminal_theme(tokens: &Tokens) -> TerminalTheme {
    // A bad or missing token becomes magenta, like herdr-app's own parser does.
    let byte = |name: &str| {
        dogr_theme::rgba(tokens, name).map_or(Rgb(0xff, 0x00, 0xff), |[r, g, b, _]| Rgb(r, g, b))
    };
    let mut palette16 = [Rgb::default(); 16];
    for (i, slot) in palette16.iter_mut().enumerate() {
        *slot = byte(&format!("ansi{i}"));
    }
    TerminalTheme {
        fg: byte("terminal_foreground"),
        bg: byte("background"),
        cursor: byte("cursor"),
        selection_bg: byte("selection"),
        palette16,
        minimum_contrast: 1.0,
    }
}

/// Puts the theme into the UI toolkit's global theme, so its own parts (resize handles, scroll bars, buttons) match.
///
/// The mapping is herdr-app's `apply_theme` (src/mods.rs): the tokens that carry the same meaning go to the toolkit
/// colour of that meaning. Colours the toolkit has and the theme has no token for keep the toolkit's light or dark
/// defaults.
///
/// # Parameters
/// - `tokens`: the resolved theme.
/// - `cx`: the app context.
pub fn apply_to_toolkit(tokens: &Tokens, cx: &mut App) {
    let mode = if dogr_theme::is_light_theme(tokens) {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    // Switching the mode loads that mode's defaults and replaces the colours, so it is its own update.
    Theme::change(mode, None, cx);
    let c = |name: &str| colour(tokens, name);
    Theme::update(cx, |theme| {
        theme.background = c("background");
        theme.foreground = c("foreground");
        theme.popover = c("popover");
        theme.popover_foreground = c("foreground");
        theme.primary = c("accent");
        theme.primary_foreground = c("accent_foreground");
        // The toolkit's primary Button reads its own four colours, not `primary`: without them it keeps the stock dark fill.
        theme.button_primary = c("accent");
        theme.button_primary_foreground = c("accent_foreground");
        theme.button_primary_hover = c("accent").opacity(0.9);
        theme.button_primary_active = c("accent").opacity(0.8);
        theme.secondary = c("raised");
        theme.secondary_foreground = c("foreground");
        theme.muted = c("raised");
        theme.muted_foreground = c("muted");
        theme.accent = c("hover");
        theme.accent_foreground = c("foreground");
        theme.danger = c("blocked");
        theme.border = c("border");
        theme.input = c("input");
        theme.ring = c("ring");
        theme.selection = c("selection");
        theme.sidebar = c("chrome");
        theme.sidebar_foreground = c("foreground");
        theme.sidebar_border = c("border");
        theme.list_hover = c("hover");
        theme.list_active = c("selected");
    });
    // Scroll bars show while a list scrolls and fade out about two seconds after it rests (the toolkit's own timing,
    // the same as the terminal's thumb in `dogr_term::scrollbar`); while the pointer rests on a bar in sight it stays.
    Theme::set_scrollbar_mode(ScrollbarMode::Scrolling, cx);
}

#[cfg(test)]
mod tests {
    // Named imports: `use super::*` would also pull in GPUI's `test` macro and break `#[test]`.
    use super::{Rgb, Tokens, colour, terminal_theme};
    use gpui_kit::Rgba;

    #[test]
    fn terminal_theme_reads_the_tokens() {
        let tokens = dogr_theme::default_theme();
        let theme = terminal_theme(&tokens);
        // The dogr theme file's own values.
        assert_eq!(theme.bg, Rgb(0xff, 0xfd, 0xf6));
        assert_eq!(theme.fg, Rgb(0x23, 0x41, 0x3b));
        assert_eq!(theme.selection_bg, Rgb(0xbf, 0xe3, 0xd3));
        assert_eq!(theme.palette16[1], Rgb(0xd0, 0x46, 0x3a));
        assert_eq!(theme.palette16[15], Rgb(0x10, 0x26, 0x1c));
        // No cursor in the file: the foreground is the cursor (herdr-app's rule, done by `resolve`).
        assert_eq!(theme.cursor, theme.fg);
    }

    #[test]
    fn a_missing_token_is_magenta() {
        let empty = Tokens::new();
        assert_eq!(terminal_theme(&empty).bg, Rgb(0xff, 0x00, 0xff));
        let c = Rgba::from(colour(&empty, "nope"));
        assert_eq!((c.r, c.g, c.b, c.a), (1.0, 0.0, 1.0, 1.0));
    }
}
