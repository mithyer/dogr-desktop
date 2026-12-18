//! The foot of the settings page: the Discord and Telegram groups with their QR codes, and the address of the
//! open-source repository.
//!
//! The settings page scrolls, and a QR code that sits at the end of a long page is never found. So the foot is given to
//! the pop window as a separate part ([`PopWindow::footer`]): it stays in sight under the scrolling page whatever the
//! scroll position. The pop window draws it as a card of its own (border, ground, rounded corners) with a transparent
//! gap between it and the settings panel; this file only fills the card. What goes in it (addresses, QR codes, sizes) is
//! plain data in `crate::community`.
//!
//! Layout (at a scale of 100 %, 720 wide):
//!
//! ```text
//! +----------------------------------------------------------+
//! |                    settings panel                        |
//! +----------------------------------------------------------+
//!                   (transparent gap)
//! +----------------------------------------------------------+
//! | [QR 100x100]  Discord            [QR 100x100]  Telegram  |
//! |               Questions, ideas …               Questions |
//! |               discord.gg/…                     t.me/…    |
//! | Open source (Apache-2.0)       github.com/mithyer/dogr-… |
//! +----------------------------------------------------------+
//! ```
//!
//! A click on a QR code or on an address line opens the address in the system's way (the Discord or Telegram app when it
//! is installed, else the browser); a phone scans the code instead.
use super::*;
use crate::community::{self, FOOTER_CONTENT, GROUPS, Group, QR_SIDE, SOURCE_LINK_ID, SOURCE_URL};
use crate::pop_window::BORDER;

/// Hands an address to the system's default handler.
///
/// # Parameters
/// - `url`: the address (one of the constants of `crate::community`).
fn open_address(url: &'static str) {
    dogr_term::links::open(&dogr_term::links::Target::Url(url.to_owned()));
}

impl DogrApp {
    /// The content of the foot of the settings page and the height of the card the pop window puts it in.
    ///
    /// # Returns
    /// The element (it fills the card, which has a fixed height), and the card's height in logical pixels: the content at
    /// the interface scale in use plus the card's two border lines, which the pop window draws and which do not scale.
    /// Every box inside has a fixed height that adds up to the content, so the pop window can reserve exactly this room
    /// under the scrolling page.
    // TEST:community::tests[the_footer_is_as_high_as_its_parts]; the drawing is checked in a real window
    pub(super) fn community_footer(&self) -> (AnyElement, f32) {
        let p = &self.palette;
        let groups = h_flex()
            .h(self.ui(QR_SIDE))
            .w_full()
            .gap(self.ui(12.0))
            .children(GROUPS.iter().map(|group| self.community_card(group)));
        // The repository has no code: a phone finds it from the name, and a computer opens it from here.
        let source = h_flex()
            .h(self.ui(community::SOURCE_ROW))
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .whitespace_nowrap()
                    .child(t("desktop.settings.community.source")),
            )
            .child(self.community_address(SOURCE_LINK_ID, SOURCE_URL));
        let footer = v_flex()
            .size_full()
            .px(self.ui(16.0))
            .py(self.ui(community::PAD_Y))
            .gap(self.ui(community::ROW_GAP))
            .overflow_hidden()
            .child(groups)
            .child(source);
        (
            footer.into_any_element(),
            self.scaled(FOOTER_CONTENT) + 2.0 * BORDER,
        )
    }

    /// One group: its QR code on the left, and on the right its name, one line about it and its address.
    ///
    /// # Parameters
    /// - `group`: the group.
    fn community_card(&self, group: &'static Group) -> impl IntoElement {
        let p = &self.palette;
        let side = self.ui(QR_SIDE);
        let url = group.url;
        // The picture has a white ground and its own quiet zone (a scanner needs both on any theme), so it is the one
        // thing in the window that does not take theme colours.
        let code = div()
            .id(group.qr_id)
            .flex_none()
            .size(side)
            .rounded_sm()
            .overflow_hidden()
            .cursor_pointer()
            .hover(|style| style.opacity(0.85))
            .on_click(move |_, _, _| open_address(url))
            .child(
                img(group.qr)
                    .size(side)
                    .flex_none()
                    .object_fit(ObjectFit::Contain),
            );
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_1()
            .justify_center()
            .overflow_hidden()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.foreground)
                    .child(group.name),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    // Three lines at most: the card has a fixed height, and some languages need more words.
                    .line_clamp(3)
                    .child(t("desktop.settings.community.hint")),
            )
            .child(self.community_address(group.link_id, url));
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(self.ui(10.0))
            .items_center()
            .child(code)
            .child(words)
    }

    /// An address as a line of underlined text that opens it when clicked.
    ///
    /// # Parameters
    /// - `id`: the element id (unique among what the window draws).
    /// - `url`: the address; the line shows it without its scheme ([`community::shown`]).
    fn community_address(&self, id: &'static str, url: &'static str) -> impl IntoElement {
        let p = &self.palette;
        div()
            .id(id)
            .text_xs()
            .text_color(p.accent)
            .underline()
            .whitespace_nowrap()
            .truncate()
            .cursor_pointer()
            .hover(|style| style.text_color(p.foreground))
            .on_click(move |_, _, _| open_address(url))
            // An address is data, not a translated text.
            .child(SharedString::from(community::shown(url)))
    }
}
