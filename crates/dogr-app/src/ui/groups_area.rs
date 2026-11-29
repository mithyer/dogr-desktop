//! Machine groups in the window: the round mark of a machine (an emoji or a coloured circle with a letter), the picker
//! that chooses it, and (in later steps) the groups section of the machines column.
//!
//! The data and the rules live in [`crate::groups`] and [`crate::store`]; this file only draws and wires them. The marks
//! follow the iOS app (`MachineBadge.swift`): an emoji sits on a quiet disc, the automatic mark is a circle in one of the
//! six space colours with the first letter of the name.

use super::*;
use crate::groups::{self, EMOJI};

/// Side of one cell of the emoji picker, in logical pixels at a scale of 100 %.
const PICKER_CELL: f32 = 32.0;

/// Side of the mark inside a picker cell, in logical pixels at a scale of 100 %.
const PICKER_MARK: f32 = 24.0;

/// Share of the mark's side that an emoji fills.
const EMOJI_SHARE: f32 = 0.62;

/// Share of the mark's side that the letter of the automatic mark fills.
const LETTER_SHARE: f32 = 0.55;

/// How strongly the quiet disc behind an emoji shows (the text colour at this opacity).
const DISC_OPACITY: f32 = 0.1;

impl DogrApp {
    /// The round mark of a machine: its emoji on a quiet disc, or a circle with the first letter of its name in a colour
    /// that is fixed by the machine's key (so a rename never changes it).
    ///
    /// The emoji keeps its own colours on every theme (it is artwork, like the pixel dog of the iOS app); the disc and the
    /// letter colour come from the palette.
    ///
    /// # Parameters
    /// - `seed`: the machine's key, which fixes the colour of the automatic mark.
    /// - `name`: the name whose first letter the automatic mark shows.
    /// - `emoji`: the emoji to draw, or `None` for the automatic mark.
    /// - `side`: the diameter in logical pixels at a scale of 100 %.
    ///
    /// # Returns
    /// The round element (it does not shrink).
    // TEST:groups::tests[the_badge_colour_follows_the_machine_and_stays]
    pub(super) fn badge(&self, seed: &str, name: &str, emoji: Option<&str>, side: f32) -> Div {
        let p = &self.palette;
        let shell = div()
            .size(self.ui(side))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full();
        match emoji {
            Some(emoji) => shell
                .bg(p.foreground.opacity(DISC_OPACITY))
                .border_1()
                .border_color(p.border)
                .text_size(px(self.scaled(side * EMOJI_SHARE)))
                .child(emoji.to_owned()),
            None => shell
                .bg(p.space[groups::avatar_slot(seed, p.space.len())])
                // The page colour reads on every one of the six colours, light theme or dark.
                .text_color(p.background)
                .text_size(px(self.scaled(side * LETTER_SHARE)))
                .font_weight(FontWeight::BOLD)
                .child(workspaces::initial(name)),
        }
    }

    /// The round mark of a machine as the person chose it.
    ///
    /// # Parameters
    /// - `machine`: the machine.
    /// - `side`: the diameter in logical pixels at a scale of 100 %.
    ///
    /// # Returns
    /// The round element.
    pub(super) fn machine_badge(&self, machine: &MachineWorld, side: f32) -> Div {
        let key = machine_key(machine);
        self.badge(
            key,
            &self.machine_title(machine),
            self.store.emoji(key),
            side,
        )
    }

    /// The grid that picks the mark of a machine on the rename page: "Automatic" first, then the emoji of the shared list.
    /// A click changes [`DogrApp::rename_emoji`]; the page's Save button keeps it.
    ///
    /// # Parameters
    /// - `machine`: the machine being marked (its key and name draw the automatic cell).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The grid element.
    // TEST:groups::tests[only_the_listed_pictures_are_kept]
    pub(super) fn emoji_picker(
        &self,
        machine: &MachineWorld,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let key = machine_key(machine).to_owned();
        let name = self.machine_title(machine);
        let chosen = self.rename_emoji;
        let cells = std::iter::once(None).chain(EMOJI.iter().copied().map(Some));
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(cells.enumerate().map(|(index, emoji)| {
                div()
                    .id(("emoji-choice", index))
                    .size(self.ui(PICKER_CELL))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_2()
                    // The chosen mark has a ring in the accent colour.
                    .border_color(if chosen == emoji {
                        p.accent
                    } else {
                        transparent_black()
                    })
                    .hover(|s| s.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.rename_emoji = emoji;
                        cx.notify();
                    }))
                    .child(self.badge(&key, &name, emoji, PICKER_MARK))
            }))
            .into_any_element()
    }
}
