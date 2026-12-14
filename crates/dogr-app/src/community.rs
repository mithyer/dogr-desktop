//! The places a person can go to from the settings page: the Discord and Telegram groups, and the open-source
//! repository.
//!
//! The addresses are the ones the dogr.dev site and the iOS app already show (`site/page.html`, `Feedback.discordGroup`
//! and `Feedback.telegramGroup`). The two groups also have a QR code (the same files as on the site, see
//! [`crate::icons::QR_DISCORD_PATH`]), because the people who want to join are often reading this on a computer with the
//! phone in hand. This module is plain data and text (no GPUI): the drawing is `ui/community_area.rs`.
// TEST:community::tests (this file), icons[the_qr_codes_are_served_with_a_size]

/// One chat group the settings page links to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Group {
    /// The name of the service, shown as it is (a brand name is not translated).
    pub name: &'static str,
    /// The invitation address; the system opens it (the Discord or Telegram app when installed, else the browser).
    pub url: &'static str,
    /// The asset path of the group's QR code ([`crate::icons::Assets`] serves it).
    pub qr: &'static str,
    /// The element id of the QR picture (unique among what the window draws).
    pub qr_id: &'static str,
    /// The element id of the address line (unique among what the window draws).
    pub link_id: &'static str,
}

/// The two chat groups, in the order the settings page shows them (left to right).
pub const GROUPS: [Group; 2] = [
    Group {
        name: "Discord",
        url: "https://discord.gg/dprTGeM7U",
        qr: crate::icons::QR_DISCORD_PATH,
        qr_id: "community-discord-qr",
        link_id: "community-discord-link",
    },
    Group {
        name: "Telegram",
        url: "https://t.me/herdogr",
        qr: crate::icons::QR_TELEGRAM_PATH,
        qr_id: "community-telegram-qr",
        link_id: "community-telegram-link",
    },
];

/// The address of the open-source repository of Dogr Desktop (Apache-2.0).
pub const SOURCE_URL: &str = "https://github.com/mithyer/dogr-desktop";

/// The element id of the repository's address line.
pub const SOURCE_LINK_ID: &str = "community-source-link";

/// The side of a QR code as drawn, in logical pixels at an interface scale of 100 %. Large enough for a phone to read
/// from an arm's length; the picture's own size is twice this ([`crate::icons`]).
pub const QR_SIDE: f32 = 100.0;

/// The space above and below the footer's content, in logical pixels at a scale of 100 %.
pub const PAD_Y: f32 = 10.0;

/// The gap between the row of groups and the repository line, in logical pixels at a scale of 100 %.
pub const ROW_GAP: f32 = 8.0;

/// The height of the repository line, in logical pixels at a scale of 100 %.
pub const SOURCE_ROW: f32 = 22.0;

/// The height of the footer's content (the two paddings, the QR codes, the gap and the repository line), in logical
/// pixels at a scale of 100 %. The card around it (its border, its ground and its corners) is drawn by the pop window,
/// which adds the two border lines and reserves exactly this room under the scrolling page, so every box in the footer
/// has a fixed height.
pub const FOOTER_CONTENT: f32 = PAD_Y + QR_SIDE + ROW_GAP + SOURCE_ROW + PAD_Y;

/// The address as people read it: without the scheme, and without a trailing slash.
///
/// # Parameters
/// - `url`: an address such as `https://t.me/herdogr`.
///
/// # Returns
/// The same address without `https://` (or `http://`), for example `t.me/herdogr`.
pub fn shown(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    rest.trim_end_matches('/')
}

#[cfg(test)]
mod tests {
    use super::{FOOTER_CONTENT, GROUPS, SOURCE_URL, shown};
    use std::collections::HashSet;

    #[test]
    fn the_scheme_and_a_closing_slash_are_not_shown() {
        assert_eq!(shown("https://t.me/herdogr"), "t.me/herdogr");
        assert_eq!(shown("http://example.org/"), "example.org");
        assert_eq!(shown("no-scheme.dev/x"), "no-scheme.dev/x");
    }

    #[test]
    fn every_address_is_a_plain_https_link() {
        let urls = GROUPS.iter().map(|g| g.url).chain([SOURCE_URL]);
        for url in urls {
            assert!(url.starts_with("https://"), "{url}");
            // Handed to the system's opener as one argument; nothing in it may need quoting.
            assert!(
                url.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/:._-".contains(c)),
                "{url}"
            );
        }
    }

    #[test]
    fn no_two_elements_share_an_id() {
        let mut ids: Vec<&str> = GROUPS.iter().flat_map(|g| [g.qr_id, g.link_id]).collect();
        ids.push(super::SOURCE_LINK_ID);
        let unique: HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn the_footer_is_as_high_as_its_parts() {
        // Two paddings, the QR code, the gap and the repository line.
        assert_eq!(FOOTER_CONTENT, 10.0 + 100.0 + 8.0 + 22.0 + 10.0);
    }
}
