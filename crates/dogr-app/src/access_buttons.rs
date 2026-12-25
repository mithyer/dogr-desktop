//! The row of buttons that leads a person to Full Disk Access for a dogr-backend run from its Mac app.
//!
//! Three places draw the same row: the card about a question macOS is asking (`ui/access_area.rs`), the one-time card that
//! suggests the switch before any question comes, and the settings row of the Components page (`settings_panel.rs`). The
//! window only points: it opens System Settings on the page, shows the app in Finder and copies its path. It never turns
//! the switch on and never asks macOS anything.
use crate::access_toast::FULL_DISK_ACCESS_URL;
use crate::i18n::t;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::*;

/// Draws "Open Full Disk Access", "Show app in Finder" and "Copy path".
///
/// # Parameters
/// - `ids`: the element ids of the three buttons; they must differ between the places that draw the row at the same time.
/// - `app`: the path of the app to add, as the core reported it. When it is empty (the core did not say) only the button
///   that opens System Settings shows, because the other two have nothing to work on.
/// - `cx`: the context of the view that draws the row (the click handlers listen to it).
///
/// # Returns
/// The row, not placed.
// TEST:access_toast::tests (what shows and for which app); the drawing is checked in a real window
pub fn access_buttons<V: 'static>(
    ids: [&'static str; 3],
    app: &str,
    cx: &mut Context<V>,
) -> AnyElement {
    let mut buttons = h_flex().gap_2().flex_wrap().items_center().child(
        Button::new(ids[0])
            .primary()
            .small()
            .label(t("desktop.access.openSettings"))
            .on_click(cx.listener(|_, _, _, _| {
                dogr_term::links::open(&dogr_term::links::Target::Url(
                    FULL_DISK_ACCESS_URL.to_owned(),
                ));
            })),
    );
    if !app.is_empty() {
        let shown = app.to_owned();
        let copied = app.to_owned();
        buttons = buttons
            .child(
                Button::new(ids[1])
                    .outline()
                    .small()
                    .label(t("desktop.access.showApp"))
                    .on_click(cx.listener(move |_, _, _, _| {
                        // A failed start of Finder has no place to be told here, and the other buttons still work.
                        let _ = dogr_platform::reveal::reveal(std::path::Path::new(&shown));
                    })),
            )
            // The "+" file chooser of System Settings hides `~/.local`, so the path is also offered as text to paste
            // after Cmd+Shift+G.
            .child(
                Button::new(ids[2])
                    .outline()
                    .small()
                    .label(t("desktop.access.copyPath"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    })),
            );
    }
    buttons.into_any_element()
}
