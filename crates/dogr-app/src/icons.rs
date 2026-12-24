//! The pictures of the programs (herdr-app's icons, see `NOTICE`), and how they are drawn.
//!
//! A picture is an SVG file embedded in the program. Two things are done to it on the way to the screen:
//! - the root tag is rewritten so that the picture is square (some are 14 x 12 or 56 x 48; the engine would stretch
//!   them to the square it draws into) and 96 units wide (the engine draws a picture it is given as an image at its own
//!   size, so a small size would be blurred when it is enlarged);
//! - a one-colour program ([`Program::tint`]) is drawn as a mask in the text colour of the theme, the others keep their
//!   own colours.

use dogr_hc::programs::Program;
use gpui_kit::component::Icon;
use gpui_kit::{
    AnyElement, AssetSource, Hsla, IntoElement, ObjectFit, Pixels, SharedString, Styled,
    StyledImage, img, px, svg,
};
use std::borrow::Cow;

/// The folder part of the asset path of every picture (`program-icons/<key>.svg`).
pub const PREFIX: &str = "program-icons/";

/// The asset path of the branch picture (Lucide's `git-branch`, see `NOTICE`): the line of a branch under a card's title
/// and the button of the built-in git tool. The toolkit's own icon set does not carry it.
pub const BRANCH_PATH: &str = "icons/git-branch.svg";

/// The text of the branch picture.
const BRANCH_FILE: &str = include_str!("../assets/icons/git-branch.svg");

/// The asset path of the fork picture (Lucide's `git-fork`, see `NOTICE`): one stem that splits into two branches, the
/// mark of a worktree card. The toolkit's own icon set does not carry it.
pub const FORK_PATH: &str = "icons/git-fork.svg";

/// The text of the fork picture.
const FORK_FILE: &str = include_str!("../assets/icons/git-fork.svg");

/// The asset path of the swap picture (Lucide's `arrow-left-right`, see `NOTICE`): the "Swap" button in the small window
/// of a pane's "more" button, which swaps the pane's place with another pane. The toolkit's own icon set does not carry it.
pub const SWAP_PATH: &str = "icons/arrow-left-right.svg";

/// The text of the swap picture.
const SWAP_FILE: &str = include_str!("../assets/icons/arrow-left-right.svg");

/// The pictures of the clipboard (Lucide's `clipboard`, `pin`, `paperclip`, `file-image` and `trash`, see `NOTICE`):
/// the clipboard button of the bar, the pin of an item, the chips of its attachments, and the delete button of a row.
/// The toolkit's own icon set does not carry them. Each is its asset path and its text.
// TEST:icons[the_clipboard_pictures_are_served]
const CLIP_PICTURES: [(&str, &str); 5] = [
    (
        "icons/clipboard.svg",
        include_str!("../assets/icons/clipboard.svg"),
    ),
    ("icons/pin.svg", include_str!("../assets/icons/pin.svg")),
    (
        "icons/paperclip.svg",
        include_str!("../assets/icons/paperclip.svg"),
    ),
    (
        "icons/file-image.svg",
        include_str!("../assets/icons/file-image.svg"),
    ),
    ("icons/trash.svg", include_str!("../assets/icons/trash.svg")),
];

/// The asset path of the commander's picture: the dog's head of the app icon without its ground, the mark of the agent that
/// directs the others of its space. It is our own artwork with its own colours, not a theme colour.
pub const COMMANDER_PATH: &str = "icons/dog-head.svg";

/// The text of the commander's picture.
const COMMANDER_FILE: &str = include_str!("../assets/icons/dog-head.svg");

/// The asset path of the pencil picture (Lucide's `pencil`, see `NOTICE`): the "Rename" buttons of the small windows.
/// The toolkit's own icon set does not carry it.
pub const PENCIL_PATH: &str = "icons/pencil.svg";

/// The text of the pencil picture.
const PENCIL_FILE: &str = include_str!("../assets/icons/pencil.svg");

/// The asset path of the conversation picture (Lucide's `message-square-text`, see `NOTICE`): the button in the
/// corner of a pane's screen that shows the questions and answers of its agent. The toolkit's own icon set does not carry it.
pub const CONVERSATION_PATH: &str = "icons/message-square-text.svg";

/// The text of the conversation picture.
const CONVERSATION_FILE: &str = include_str!("../assets/icons/message-square-text.svg");

/// The asset path of the float picture (Lucide's `picture-in-picture-2`, see `NOTICE`): the "Float" button in the small
/// window of a pane's "more" button, which lifts the pane into a window over the pane area. The toolkit's own icon set
/// does not carry it.
pub const FLOAT_PATH: &str = "icons/picture-in-picture-2.svg";

/// The text of the float picture.
const FLOAT_FILE: &str = include_str!("../assets/icons/picture-in-picture-2.svg");

/// The asset path of the "help" picture (Lucide's `circle-question-mark`, see `NOTICE`): a circle with a question mark, in
/// front of a hover hint that explains what a button does.
pub const HELP_PATH: &str = "icons/circle-question-mark.svg";

/// The text of the help picture.
const HELP_FILE: &str = include_str!("../assets/icons/circle-question-mark.svg");

/// The asset path of the "info" picture (Lucide's `info`, see `NOTICE`): a circle with an i, in front of a hover hint
/// that shows a text in full because the screen could only show it cut.
pub const INFO_PATH: &str = "icons/info.svg";

/// The text of the info picture.
const INFO_FILE: &str = include_str!("../assets/icons/info.svg");

/// The asset path of the keyboard picture (Lucide's `keyboard`, see `NOTICE`): in front of the shortcut line of a hover
/// hint.
pub const KEYBOARD_PATH: &str = "icons/keyboard.svg";

/// The text of the keyboard picture.
const KEYBOARD_FILE: &str = include_str!("../assets/icons/keyboard.svg");

/// The asset path of the app's own picture (the iOS app icon: the dog's head on the mint ground), drawn in the strip at
/// the top of the first column. It is artwork with its own colours, not a theme colour, and is not an icon of the toolkit.
pub const APP_PATH: &str = "icons/dogr-app.svg";

/// The same checked-in icon snapshot used by the macOS packager, originally from the iOS app.
/// TEST:icons[the_app_picture_is_served]
const APP_FILE: &str = include_str!("../../../resources/app-icon.svg");

/// The asset path of the QR code of the Discord group (the same file as `site/img/qr-discord.svg` of the dogr.dev site;
/// our own artwork made by the site's `tools/make-qr.swift`, so there is no entry in `NOTICE`). Black and white on purpose:
/// a scanner needs the dark modules on a light ground with its quiet zone, so it is not drawn in theme colours.
pub const QR_DISCORD_PATH: &str = "qr/discord.svg";

/// The asset path of the QR code of the Telegram group (see [`QR_DISCORD_PATH`]).
pub const QR_TELEGRAM_PATH: &str = "qr/telegram.svg";

/// The text of the Discord QR code, exactly as the site has it.
const QR_DISCORD_FILE: &str = include_str!("../assets/qr/discord.svg");

/// The text of the Telegram QR code, exactly as the site has it.
const QR_TELEGRAM_FILE: &str = include_str!("../assets/qr/telegram.svg");

/// The side, in SVG units, a QR code is rewritten to. The engine draws an SVG given as an image at its own size, so a code
/// with only a `viewBox` (33 or 37 units) would be drawn tiny and enlarged blurred; twice the size it is shown at
/// (`community::QR_SIDE`) keeps the modules sharp on a screen of twice the density and clean when scaled down.
const QR_SIDE: u32 = 200;

/// Gives a QR code file an explicit size.
///
/// # Parameters
/// - `text`: the SVG text, which starts with an `<svg ` tag that has a `viewBox` and no `width` or `height`.
///
/// # Returns
/// The text with `width` and `height` of [`QR_SIDE`] put into the root tag; unchanged when the tag is not in the expected
/// shape (a damaged file is then drawn at its own size rather than not at all).
// TEST:icons[the_qr_codes_are_served_with_a_size]
fn sized_qr(text: &str) -> String {
    match text.strip_prefix("<svg ") {
        Some(rest) => format!("<svg width=\"{QR_SIDE}\" height=\"{QR_SIDE}\" {rest}"),
        None => text.to_owned(),
    }
}

/// The side of the square a picture is rewritten to, in SVG units.
const SIDE: u32 = 96;

/// Every picture by program key.
// TEST:icons[every_program_has_a_picture_and_nothing_else_does]
const FILES: &[(&str, &str)] = &[
    ("claude", include_str!("../assets/program-icons/claude.svg")),
    ("codex", include_str!("../assets/program-icons/codex.svg")),
    ("pi", include_str!("../assets/program-icons/pi.svg")),
    ("pig", include_str!("../assets/program-icons/pig.svg")),
    (
        "opencode",
        include_str!("../assets/program-icons/opencode.svg"),
    ),
    ("cursor", include_str!("../assets/program-icons/cursor.svg")),
    (
        "copilot",
        include_str!("../assets/program-icons/copilot.svg"),
    ),
    ("amp", include_str!("../assets/program-icons/amp.svg")),
    ("grok", include_str!("../assets/program-icons/grok.svg")),
    (
        "dsh-tui",
        include_str!("../assets/program-icons/dsh-tui.svg"),
    ),
    ("goose", include_str!("../assets/program-icons/goose.svg")),
    (
        "antigravity",
        include_str!("../assets/program-icons/antigravity.svg"),
    ),
    ("kimi", include_str!("../assets/program-icons/kimi.svg")),
    ("kiro", include_str!("../assets/program-icons/kiro.svg")),
    ("hermes", include_str!("../assets/program-icons/hermes.svg")),
    (
        "mastracode",
        include_str!("../assets/program-icons/mastracode.svg"),
    ),
    ("qoder", include_str!("../assets/program-icons/qoder.svg")),
    ("muse", include_str!("../assets/program-icons/muse.svg")),
    ("crush", include_str!("../assets/program-icons/crush.svg")),
    (
        "command-code",
        include_str!("../assets/program-icons/command-code.svg"),
    ),
    (
        "prime-agent",
        include_str!("../assets/program-icons/prime-agent.svg"),
    ),
    ("gemini", include_str!("../assets/program-icons/gemini.svg")),
    ("ollama", include_str!("../assets/program-icons/ollama.svg")),
    ("omp", include_str!("../assets/program-icons/omp.svg")),
    ("agent", include_str!("../assets/program-icons/agent.svg")),
    ("shell", include_str!("../assets/program-icons/shell.svg")),
    (
        "program",
        include_str!("../assets/program-icons/program.svg"),
    ),
];

/// The asset path of a program's picture.
///
/// # Parameters
/// - `key`: the program's key.
pub fn path_of(key: &str) -> String {
    format!("{PREFIX}{key}.svg")
}

/// The raw text of a program's picture.
///
/// # Parameters
/// - `key`: the program's key.
///
/// # Returns
/// The SVG text, or `None` for a key that has no picture.
fn file_of(key: &str) -> Option<&'static str> {
    FILES.iter().find(|(k, _)| *k == key).map(|(_, text)| *text)
}

/// Finds the value of an attribute inside a tag.
///
/// # Parameters
/// - `tag`: the text of one tag, from `<` to `>`.
/// - `name`: the attribute's name (`width` does not match `stroke-width`).
///
/// # Returns
/// The byte range of the whole attribute (leading space included) and its value; `None` when the tag has no such
/// attribute.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<(std::ops::Range<usize>, &'a str)> {
    let needle = format!("{name}=\"");
    let mut from = 0;
    while let Some(found) = tag[from..].find(&needle) {
        let at = from + found;
        let value_start = at + needle.len();
        let before = tag[..at].chars().next_back();
        // The name must start after white space: `stroke-width=` is not `width=`.
        if before.is_some_and(char::is_whitespace) {
            let end = value_start + tag[value_start..].find('"')?;
            return Some((at - 1..end + 1, &tag[value_start..end]));
        }
        from = value_start;
    }
    None
}

/// A number from an attribute value, when it is a plain number (`24`, `0.5`; not `1em`).
fn number(text: &str) -> Option<f32> {
    text.trim().parse::<f32>().ok().filter(|n| n.is_finite())
}

/// Rewrites the root tag of a picture so that it is a square of [`SIDE`] units with its content centred.
///
/// # Parameters
/// - `svg`: the picture's text.
///
/// # Returns
/// The rewritten text; the text unchanged when the root tag has neither a view box nor a plain width and height.
// TEST:icons[a_wide_picture_is_centred_in_a_square, a_square_picture_keeps_its_box, a_picture_without_a_box_is_left_alone]
pub fn squared(svg: &str) -> String {
    let Some(start) = svg.find("<svg") else {
        return svg.to_owned();
    };
    let Some(close) = svg[start..].find('>') else {
        return svg.to_owned();
    };
    let end = start + close;
    let tag = &svg[start..=end];
    let boxed = attribute(tag, "viewBox").and_then(|(_, value)| {
        let parts: Vec<f32> = value
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(number)
            .collect();
        (parts.len() == 4).then(|| (parts[0], parts[1], parts[2], parts[3]))
    });
    let (x, y, w, h) = match boxed {
        Some(found) => found,
        None => {
            let w = attribute(tag, "width").and_then(|(_, v)| number(v));
            let h = attribute(tag, "height").and_then(|(_, v)| number(v));
            match (w, h) {
                (Some(w), Some(h)) => (0.0, 0.0, w, h),
                _ => return svg.to_owned(),
            }
        }
    };
    if w <= 0.0 || h <= 0.0 {
        return svg.to_owned();
    }
    let side = w.max(h);
    let new_box = format!(
        "viewBox=\"{} {} {} {}\" width=\"{SIDE}\" height=\"{SIDE}\"",
        x - (side - w) / 2.0,
        y - (side - h) / 2.0,
        side,
        side
    );
    // Cut out the three attributes (from the back, so the ranges stay right), then put the new ones in front of `>`.
    let mut ranges: Vec<std::ops::Range<usize>> = ["viewBox", "width", "height"]
        .iter()
        .filter_map(|name| attribute(tag, name).map(|(range, _)| range))
        .collect();
    ranges.sort_by_key(|r| std::cmp::Reverse(r.start));
    let mut new_tag = tag.to_owned();
    for range in ranges {
        new_tag.replace_range(range, "");
    }
    let tail = if new_tag.ends_with("/>") { 2 } else { 1 };
    new_tag.insert_str(new_tag.len() - tail, &format!(" {new_box}"));
    format!("{}{}{}", &svg[..start], new_tag, &svg[end + 1..])
}

/// The programs whose colour picture is mostly white, so it would vanish on a light theme: they get a dark tile behind
/// them (the iOS app bakes the same tile into its PNGs). This is artwork, not theme, like the pixel dog of the iOS app.
const TILED: &[&str] = &["kimi"];

/// The colour of the tile behind a [`TILED`] picture (herdr-app's own tile colour for these programs).
const TILE: &str = "#1c1d21";

/// What share of the tile the picture itself takes; the rest is the tile's margin.
const TILE_FILL: f32 = 0.72;

/// Puts a dark rounded tile behind a squared picture and shrinks the picture a little so it sits inside the tile.
///
/// # Parameters
/// - `svg`: the text of a picture already made square by [`squared`].
///
/// # Returns
/// The picture on a tile, or the text unchanged when it has no square box to put a tile on.
// TEST:icons[a_tile_goes_behind_a_white_picture]
pub fn tiled(svg: &str) -> String {
    let Some(start) = svg.find("<svg") else {
        return svg.to_owned();
    };
    let Some(close) = svg[start..].find('>') else {
        return svg.to_owned();
    };
    let end = start + close;
    let Some(last) = svg.rfind("</svg>") else {
        return svg.to_owned();
    };
    let Some((_, value)) = attribute(&svg[start..=end], "viewBox") else {
        return svg.to_owned();
    };
    let parts: Vec<f32> = value
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(number)
        .collect();
    let [x, y, side, _] = parts[..] else {
        return svg.to_owned();
    };
    let (cx, cy) = (x + side / 2.0, y + side / 2.0);
    let tile = format!(
        "<rect x=\"{x}\" y=\"{y}\" width=\"{side}\" height=\"{side}\" rx=\"{}\" fill=\"{TILE}\"/><g transform=\"translate({cx} {cy}) scale({TILE_FILL}) translate({} {})\">",
        side * 0.22,
        -cx,
        -cy
    );
    format!(
        "{}{}{}</g>{}",
        &svg[..=end],
        tile,
        &svg[end + 1..last],
        &svg[last..]
    )
}

/// The asset source of the app: the toolkit's icons, plus the pictures of the programs under [`PREFIX`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Assets;

impl AssetSource for Assets {
    /// Loads an asset.
    ///
    /// # Parameters
    /// - `path`: the asset path: `program-icons/<key>.svg` for a program's picture, [`BRANCH_PATH`] for the branch
    ///   picture, [`FORK_PATH`] for the fork picture of a worktree card, [`SWAP_PATH`] for the swap picture, [`PENCIL_PATH`] for the pencil picture, [`CONVERSATION_PATH`] for the conversation picture, [`FLOAT_PATH`] for the
    ///   float picture, [`HELP_PATH`],
    ///   [`INFO_PATH`] and [`KEYBOARD_PATH`] for the three pictures of the hover hints, anything else is the toolkit's.
    // TEST:icons[the_branch_picture_is_served, the_fork_picture_is_served, the_swap_picture_is_served, the_commander_picture_is_served, the_pencil_picture_is_served, the_conversation_picture_is_served, the_float_picture_is_served, the_hint_pictures_are_served, the_app_picture_is_served, the_qr_codes_are_served_with_a_size]
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if path == BRANCH_PATH {
            return Ok(Some(Cow::Borrowed(BRANCH_FILE.as_bytes())));
        }
        if path == FORK_PATH {
            return Ok(Some(Cow::Borrowed(FORK_FILE.as_bytes())));
        }
        if path == SWAP_PATH {
            return Ok(Some(Cow::Borrowed(SWAP_FILE.as_bytes())));
        }
        if path == COMMANDER_PATH {
            return Ok(Some(Cow::Borrowed(COMMANDER_FILE.as_bytes())));
        }
        if path == PENCIL_PATH {
            return Ok(Some(Cow::Borrowed(PENCIL_FILE.as_bytes())));
        }
        if path == CONVERSATION_PATH {
            return Ok(Some(Cow::Borrowed(CONVERSATION_FILE.as_bytes())));
        }
        if path == FLOAT_PATH {
            return Ok(Some(Cow::Borrowed(FLOAT_FILE.as_bytes())));
        }
        if path == HELP_PATH {
            return Ok(Some(Cow::Borrowed(HELP_FILE.as_bytes())));
        }
        if path == INFO_PATH {
            return Ok(Some(Cow::Borrowed(INFO_FILE.as_bytes())));
        }
        if path == KEYBOARD_PATH {
            return Ok(Some(Cow::Borrowed(KEYBOARD_FILE.as_bytes())));
        }
        if path == APP_PATH {
            return Ok(Some(Cow::Borrowed(APP_FILE.as_bytes())));
        }
        if let Some((_, file)) = CLIP_PICTURES.iter().find(|(known, _)| *known == path) {
            return Ok(Some(Cow::Borrowed(file.as_bytes())));
        }
        if path == QR_DISCORD_PATH {
            return Ok(Some(Cow::Owned(sized_qr(QR_DISCORD_FILE).into_bytes())));
        }
        if path == QR_TELEGRAM_PATH {
            return Ok(Some(Cow::Owned(sized_qr(QR_TELEGRAM_FILE).into_bytes())));
        }
        if let Some(rest) = path.strip_prefix(PREFIX) {
            let key = rest.strip_suffix(".svg").unwrap_or(rest);
            return Ok(file_of(key).map(|text| {
                let square = squared(text);
                let text = if TILED.contains(&key) {
                    tiled(&square)
                } else {
                    square
                };
                Cow::Owned(text.into_bytes())
            }));
        }
        gpui_kit::assets::Assets.load(path)
    }

    /// Lists assets.
    ///
    /// # Parameters
    /// - `path`: the folder to list.
    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

/// Draws the picture of a program.
///
/// # Parameters
/// - `program`: the program.
/// - `side`: the side of the square it is drawn in.
/// - `ink`: the colour of a one-colour picture (the theme's text colour); a colour picture ignores it.
///
/// # Returns
/// The element; it does not shrink.
pub fn program_icon(program: &Program, side: Pixels, ink: Hsla) -> AnyElement {
    let path = path_of(program.key);
    if program.tint {
        svg()
            .path(path)
            .size(side)
            .flex_none()
            .text_color(ink)
            .into_any_element()
    } else {
        img(path)
            .size(side)
            .flex_none()
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    }
}

/// Draws the branch picture, a one-colour line drawing that takes the colour it is given.
///
/// # Parameters
/// - `side`: the side of the square it is drawn in.
/// - `ink`: its colour.
///
/// # Returns
/// The element; it does not shrink.
pub fn branch_icon(side: Pixels, ink: Hsla) -> AnyElement {
    svg()
        .path(BRANCH_PATH)
        .size(side)
        .flex_none()
        .text_color(ink)
        .into_any_element()
}

/// Draws the fork picture (one stem that splits in two), a one-colour line drawing that takes the colour it is given: the
/// mark of a worktree card.
///
/// # Parameters
/// - `side`: the side of the square it is drawn in.
/// - `ink`: its colour.
///
/// # Returns
/// The element; it does not shrink.
// TEST:icons[the_fork_picture_is_served]
pub fn fork_icon(side: Pixels, ink: Hsla) -> AnyElement {
    svg()
        .path(FORK_PATH)
        .size(side)
        .flex_none()
        .text_color(ink)
        .into_any_element()
}

/// The swap picture (two arrows, one each way), a one-colour line drawing that takes the colour of the text around it.
/// It is an [`Icon`] (not a bare picture) so that a button can take it as its icon.
///
/// # Returns
/// The icon; its size is chosen by whoever draws it.
pub fn swap_icon() -> Icon {
    Icon::empty().path(SWAP_PATH)
}

/// One of the clipboard's pictures, a one-colour line drawing that takes the text colour around it.
///
/// # Parameters
/// - `at`: its place in [`CLIP_PICTURES`].
fn clip_icon(at: usize) -> Icon {
    Icon::empty().path(CLIP_PICTURES[at].0)
}

/// The clipboard picture (the button of the bar that opens the clipboard).
pub fn clipboard_icon() -> Icon {
    clip_icon(0)
}

/// The pin picture (a pinned item of the clipboard, and its pin button).
pub fn pin_icon() -> Icon {
    clip_icon(1)
}

/// The paperclip picture (an attachment that is not a picture, and the add button of the attachments).
pub fn paperclip_icon() -> Icon {
    clip_icon(2)
}

/// The picture of a picture file (an attachment the preview can show).
pub fn picture_file_icon() -> Icon {
    clip_icon(3)
}

/// The trash can picture (the delete button of a clipboard row; the toolkit's `Delete` is a backspace key, which reads
/// as "erase a character", not "throw the item away").
pub fn trash_icon() -> Icon {
    clip_icon(4)
}

/// Draws the commander's picture (the dog's head) in its own colours.
///
/// # Parameters
/// - `side`: the side of the square it is drawn in.
///
/// # Returns
/// The element; it does not shrink.
// TEST:icons[the_commander_picture_is_served]
pub fn commander_icon(side: Pixels) -> AnyElement {
    // An image and not an `Icon`: an icon is a mask in one colour and would lose the fur.
    img(COMMANDER_PATH)
        .size(side)
        .flex_none()
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

/// The pencil picture, a one-colour line drawing that takes the text colour of the button it sits in.
///
/// # Returns
/// The icon; its size is chosen by whoever draws it.
pub fn pencil_icon() -> Icon {
    Icon::empty().path(PENCIL_PATH)
}

/// The conversation picture (a speech bubble with lines of text), a one-colour line drawing that takes the text colour of
/// the button it sits in.
///
/// # Returns
/// The icon; its size is chosen by whoever draws it.
pub fn conversation_icon() -> Icon {
    Icon::empty().path(CONVERSATION_PATH)
}

/// The float picture (a small window inside a larger one), a one-colour line drawing that takes the text colour of the
/// button it sits in.
///
/// # Returns
/// The icon; its size is chosen by whoever draws it.
pub fn float_icon() -> Icon {
    Icon::empty().path(FLOAT_PATH)
}

/// The side of the small picture in a pane row, at an interface scale of 100 % (drawn through `DogrApp::ui`).
pub const ROW_SIDE: Pixels = px(16.0);

#[cfg(test)]
mod tests {
    use super::{FILES, SIDE, attribute, file_of, squared};
    use dogr_hc::programs::PROGRAMS;
    use std::collections::HashSet;

    /// The viewBox numbers and the width and height of a rewritten picture.
    fn boxed(svg: &str) -> ([f32; 4], f32, f32) {
        let tag = &svg[svg.find("<svg").unwrap()..];
        let tag = &tag[..=tag.find('>').unwrap()];
        let nums: Vec<f32> = attribute(tag, "viewBox")
            .unwrap()
            .1
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect();
        let width = attribute(tag, "width").unwrap().1.parse().unwrap();
        let height = attribute(tag, "height").unwrap().1.parse().unwrap();
        ([nums[0], nums[1], nums[2], nums[3]], width, height)
    }

    #[test]
    fn a_wide_picture_is_centred_in_a_square() {
        let out =
            squared(r#"<svg xmlns="x" width="56" height="48" viewBox="0 0 14 12"><path/></svg>"#);
        let (view, w, h) = boxed(&out);
        assert_eq!(view, [0.0, -1.0, 14.0, 14.0]);
        assert_eq!((w, h), (SIDE as f32, SIDE as f32));
        assert!(out.ends_with("<path/></svg>"));
    }

    #[test]
    fn a_square_picture_keeps_its_box() {
        let out = squared(
            r#"<svg height="1em" style="flex:none" viewBox="0 0 24 24" width="1em" xmlns="x"><path/></svg>"#,
        );
        let (view, w, h) = boxed(&out);
        assert_eq!(view, [0.0, 0.0, 24.0, 24.0]);
        assert_eq!((w, h), (SIDE as f32, SIDE as f32));
        // Unrelated attributes stay.
        assert!(out.contains(r#"style="flex:none""#) && out.contains(r#"xmlns="x""#));
    }

    #[test]
    fn a_picture_without_a_box_is_left_alone() {
        let plain = r#"<svg xmlns="x" width="1em"><path/></svg>"#;
        assert_eq!(squared(plain), plain);
        assert_eq!(squared("not a picture"), "not a picture");
    }

    #[test]
    fn a_picture_with_only_a_width_and_height_gets_a_box() {
        let (view, _, _) = boxed(&squared(
            r#"<svg xmlns="x" width="46" height="40"><path/></svg>"#,
        ));
        assert_eq!(view, [0.0, -3.0, 46.0, 46.0]);
    }

    #[test]
    fn a_stroke_width_is_not_mistaken_for_the_width() {
        let svg = r#"<svg stroke-width="2" viewBox="0 0 24 24" xmlns="x"><path/></svg>"#;
        let (view, w, _) = boxed(&squared(svg));
        assert_eq!(view, [0.0, 0.0, 24.0, 24.0]);
        assert_eq!(w, SIDE as f32);
        assert!(squared(svg).contains(r#"stroke-width="2""#));
    }

    #[test]
    fn a_tile_goes_behind_a_white_picture() {
        let square = squared(file_of("kimi").unwrap());
        let tiled = super::tiled(&square);
        // The tile comes first, the picture follows inside a group, and the file is still one svg.
        let rect = tiled.find("<rect").unwrap();
        let path = tiled.find("<path").unwrap();
        assert!(rect < path);
        assert!(tiled.contains("<g transform"));
        assert!(tiled.ends_with("</svg>") || tiled.trim_end().ends_with("</svg>"));
        assert_eq!(tiled.matches("<g ").count(), tiled.matches("</g>").count());
        // A text without a square box is not touched.
        assert_eq!(super::tiled("<svg></svg>"), "<svg></svg>");
        assert_eq!(super::tiled("no picture"), "no picture");
    }

    #[test]
    fn every_picture_becomes_a_square() {
        for (key, text) in FILES {
            let (view, w, h) = boxed(&squared(text));
            assert_eq!(view[2], view[3], "{key} is square");
            assert_eq!((w, h), (SIDE as f32, SIDE as f32), "{key}");
        }
    }

    #[test]
    fn the_branch_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets.load(super::BRANCH_PATH).unwrap().unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        // A line drawing in the text colour: the engine paints it as a mask.
        assert!(text.contains("<svg") && text.contains("currentColor"));
        // A path that is not ours falls through to the toolkit's own set.
        assert!(super::Assets.load("icons/plus.svg").unwrap().is_some());
    }

    #[test]
    fn the_fork_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets.load(super::FORK_PATH).unwrap().unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        // A line drawing in the text colour, and not the branch picture.
        assert!(text.contains("<svg") && text.contains("currentColor"));
        assert_ne!(text, super::BRANCH_FILE);
    }

    #[test]
    fn the_swap_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets.load(super::SWAP_PATH).unwrap().unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        assert!(text.contains("<svg") && text.contains("currentColor"));
    }

    #[test]
    fn the_clipboard_pictures_are_served() {
        use gpui_kit::AssetSource;
        for (path, _) in super::CLIP_PICTURES {
            let served = super::Assets.load(path).unwrap().unwrap();
            let text = String::from_utf8(served.into_owned()).unwrap();
            assert!(
                text.contains("<svg") && text.contains("currentColor"),
                "{path}"
            );
        }
    }

    #[test]
    fn the_commander_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets.load(super::COMMANDER_PATH).unwrap().unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        // The head keeps its own colours (no `currentColor`) and comes without the ground of the app icon.
        assert!(text.contains("<svg") && text.contains("#DA8A4E"));
        assert!(!text.contains("currentColor") && !text.contains("#97C9B5"));
    }

    #[test]
    fn the_pencil_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets.load(super::PENCIL_PATH).unwrap().unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        assert!(text.contains("<svg") && text.contains("currentColor"));
    }

    #[test]
    fn the_conversation_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets
            .load(super::CONVERSATION_PATH)
            .unwrap()
            .unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        assert!(text.contains("<svg") && text.contains("currentColor"));
    }

    #[test]
    fn the_float_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets.load(super::FLOAT_PATH).unwrap().unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        assert!(text.contains("<svg") && text.contains("currentColor"));
    }

    #[test]
    fn the_hint_pictures_are_served() {
        use gpui_kit::AssetSource;
        for path in [super::HELP_PATH, super::INFO_PATH, super::KEYBOARD_PATH] {
            let served = super::Assets.load(path).unwrap().unwrap();
            let text = String::from_utf8(served.into_owned()).unwrap();
            assert!(
                text.contains("<svg") && text.contains("currentColor"),
                "{path}"
            );
        }
    }

    #[test]
    fn the_app_picture_is_served() {
        use gpui_kit::AssetSource;
        let served = super::Assets.load(super::APP_PATH).unwrap().unwrap();
        let text = String::from_utf8(served.into_owned()).unwrap();
        // The shared icon snapshot keeps its own colours (no `currentColor`).
        assert!(text.contains("<svg") && text.contains("#97C9B5"));
    }

    #[test]
    fn the_qr_codes_are_served_with_a_size() {
        use gpui_kit::AssetSource;
        for path in [super::QR_DISCORD_PATH, super::QR_TELEGRAM_PATH] {
            let served = super::Assets.load(path).unwrap().unwrap();
            let text = String::from_utf8(served.into_owned()).unwrap();
            // One root tag, now with a size; the modules are the site's own (dark on a white ground).
            assert!(
                text.starts_with("<svg width=\"200\" height=\"200\" "),
                "{path}"
            );
            assert_eq!(text.matches("<svg").count(), 1, "{path}");
            assert!(
                text.contains("viewBox=") && text.contains("fill=\"#fff\""),
                "{path}"
            );
        }
        // A file in another shape is left alone.
        assert_eq!(super::sized_qr("<g/>"), "<g/>");
    }

    #[test]
    fn every_program_has_a_picture_and_nothing_else_does() {
        let programs: HashSet<&str> = PROGRAMS.iter().map(|p| p.key).collect();
        let files: HashSet<&str> = FILES.iter().map(|(k, _)| *k).collect();
        assert_eq!(programs, files);
        assert!(file_of("claude").is_some());
        assert!(file_of("nope").is_none());
    }
}
