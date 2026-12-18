//! Machine groups: sets of machines that are looked at together, the way the iOS app has them.
//!
//! A group is a name, the machines in it (in the order the person chose, which is also the order of their badges) and its own
//! listing (list kind, fold switch and the person's own order of the first-level cards across machines). A machine may be in
//! several groups. The built-in group "all machines" is not saved: it is made from the machine list, comes first, cannot be
//! edited or deleted and keeps its own listing under its own key.
//!
//! This module is plain data and pure functions (no GPUI), tested on its own. What the store keeps is in `store.rs`, the
//! choice of a group in `model.rs` and the drawing in `ui/groups_area.rs`. The rules follow the iOS app's
//! `MachineGroup.swift` (the kernel) so the two apps agree.
// TEST:groups::tests (this file)
use dogr_shell::{LinkState, Machine};
use serde::{Deserialize, Serialize};

use crate::store::Mode;
use crate::workspaces::{Card, UrgentRow, tree_rows, urgency_cmp};
use crate::world_view::MachineView;

/// The id of the built-in group of all machines. It is never saved in the group list.
pub const ALL_ID: &str = "all";

/// The pictures a machine can wear instead of its automatic round badge: the first 26 (twelve animals, six foods and eight
/// things) are the iOS app's list in the same order (`MachineEmoji.choices`); there is no dog on purpose. The 30 after them
/// (ten animals, eight foods, twelve things) are the desktop's own: the iOS app does not know them and draws its automatic
/// badge for a machine that wears one (the picture is shared through the core's document, schema 2). Add new ones at the end
/// only, so that the order of the first ones stays the same on both.
pub const EMOJI: [&str; 56] = [
    "🐱", "🦊", "🐼", "🐸", "🐙", "🦄", "🐝", "🦉", "🐢", "🐳", "🦋", "🐧", "🍎", "🍋", "🍇", "🍑",
    "🥑", "🍄", "⭐", "🔥", "🌙", "⚡", "🌈", "🍀", "🚀", "💎",
    // The desktop's own: animals, foods, things.
    "🐯", "🦁", "🐨", "🐰", "🐹", "🦖", "🐬", "🦈", "🦜", "🐞", "🍓", "🍒", "🍍", "🥝", "🍉", "🥕",
    "🍕", "🍩", "🎈", "🎯", "🎲", "🧩", "🔮", "🌸", "🌻", "🌵", "🪐", "🛸", "🎸", "🧭",
];

/// Keeps a machine's picture only when it is one of [`EMOJI`].
///
/// # Parameters
/// - `text`: what was read (from the file or from a hand-edited value).
///
/// # Returns
/// The picture, or `None` for anything else (the machine then wears its automatic badge).
// TEST:groups::tests[only_the_listed_pictures_are_kept]
pub fn normalized_emoji(text: &str) -> Option<&'static str> {
    EMOJI.iter().copied().find(|e| *e == text)
}

/// The colour slot of a machine's automatic round badge: the same machine always gets the same slot, whatever else is in the
/// list. It is the 64-bit FNV-1a hash of the machine's key, taken modulo the number of slots (the iOS app does the same over
/// the machine id, so the two agree for equal keys).
///
/// # Parameters
/// - `machine`: the machine's key (`""` is this computer).
/// - `slots`: how many colours there are (at least 1).
///
/// # Returns
/// A number below `slots`.
// TEST:groups::tests[the_badge_colour_follows_the_machine_and_stays]
pub fn avatar_slot(machine: &str, slots: usize) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in machine.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    // `slots` is small, so the remainder fits in a usize on every platform.
    (hash % slots.max(1) as u64) as usize
}

/// Whether a machine cannot be reached now: offline or waiting for a login. A machine that is still dialling does not count.
/// Its cards keep the last data, are drawn faded and go last in the urgency list.
///
/// # Parameters
/// - `machine`: the machine.
// TEST:groups::tests[only_an_offline_or_unpaired_machine_is_away]
pub fn is_away(machine: &Machine) -> bool {
    // The machine the core runs on has no link to lose: only another computer can be away. A link state this library does
    // not know (`LinkState::Other`) is neither away nor broken. A Rex server's machine is the host of its own connection,
    // but it is another computer: it can be away (the same test as `MachineView::is_this_computer`).
    !machine.is_this_computer()
        && matches!(machine.link, LinkState::Unreachable | LinkState::NeedsLogin)
}

/// Which space of which machine. Space ids repeat between machines, so a space is always named with its machine.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SpaceKey {
    /// The machine's key (`""` is this computer).
    pub machine: String,
    /// The space id on that machine.
    pub space: String,
}

impl SpaceKey {
    /// A key from its two parts.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space id.
    pub fn new(machine: &str, space: &str) -> SpaceKey {
        SpaceKey {
            machine: machine.to_owned(),
            space: space.to_owned(),
        }
    }

    /// The key as one piece of text, for the places that name a card with a single string (the drag and drop of cards:
    /// [`crate::reorder::Container::Group`]). The two parts are joined by the unit separator, which no machine name or
    /// space id contains.
    // TEST:groups::tests[a_space_key_survives_being_a_token]
    pub fn token(&self) -> String {
        format!("{}{TOKEN_SEPARATOR}{}", self.machine, self.space)
    }

    /// The key a [`SpaceKey::token`] was made from.
    ///
    /// # Parameters
    /// - `token`: the text.
    ///
    /// # Returns
    /// The key, or `None` when the text has no separator.
    // TEST:groups::tests[a_space_key_survives_being_a_token]
    pub fn from_token(token: &str) -> Option<SpaceKey> {
        token
            .split_once(TOKEN_SEPARATOR)
            .map(|(machine, space)| SpaceKey::new(machine, space))
    }
}

/// Joins the two parts of a [`SpaceKey::token`] (the ASCII unit separator).
const TOKEN_SEPARATOR: char = '\u{1f}';

/// How a group shows its spaces: the list kind, the fold switch and the person's own order of the first-level cards.
///
/// A group has its own settings, apart from the settings of each machine in it: the merged list is another list, and what
/// suits one computer may not suit three. The order of what is inside one space (its panes, tabs and worktrees) stays the
/// order of its machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupListing {
    /// Which kind of list is on.
    #[serde(default)]
    pub mode: Mode,
    /// Whether the tree folds every first-level card that is not the chosen one (off is not written).
    #[serde(default, skip_serializing_if = "is_false")]
    pub fold: bool,
    /// The person's own order of the first-level cards across all machines; empty until a card was moved, which means
    /// "machine by machine, each in its own order".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<SpaceKey>,
}

/// Serde helper: a switch that is off is left out of the file.
fn is_false(value: &bool) -> bool {
    !*value
}

impl GroupListing {
    /// Moves a first-level card next to another one among all cards of the group.
    ///
    /// # Parameters
    /// - `key`: the card to move.
    /// - `target`: the card it lands next to.
    /// - `after`: whether it lands after `target` (else before).
    /// - `cards`: the cards as they are drawn now.
    ///
    /// # Returns
    /// `true` when the order changed. Nothing changes for a move onto itself or for a key that is not drawn.
    // TEST:groups::tests[a_card_moves_across_machines_and_the_order_is_kept]
    pub fn move_card(
        &mut self,
        key: &SpaceKey,
        target: &SpaceKey,
        after: bool,
        cards: &[SpaceKey],
    ) -> bool {
        if key == target || !cards.contains(key) || !cards.contains(target) {
            return false;
        }
        let mut moved: Vec<SpaceKey> = cards.iter().filter(|c| *c != key).cloned().collect();
        // The target is still in the list (it is not the moved card), so the position is found.
        let Some(at) = moved.iter().position(|c| c == target) else {
            return false;
        };
        moved.insert(at + usize::from(after), key.clone());
        if moved == cards {
            return false;
        }
        self.place(moved);
        true
    }

    /// Takes the order the cards are drawn in as the person's own order.
    ///
    /// # Parameters
    /// - `drawn`: the cards in the new order, as they are drawn now.
    ///
    /// # Returns
    /// `true` when the saved order changed.
    // TEST:groups::tests[a_card_moves_across_machines_and_the_order_is_kept, a_drawn_order_is_saved_and_unseen_cards_keep_their_place]
    pub fn place(&mut self, drawn: Vec<SpaceKey>) -> bool {
        let mut order = drawn;
        // Cards that are not shown now (a machine that is away, a list that failed to read) keep their old place at the end.
        let rest: Vec<SpaceKey> = self
            .order
            .iter()
            .filter(|k| !order.contains(k))
            .cloned()
            .collect();
        order.extend(rest);
        let changed = order != self.order;
        self.order = order;
        changed
    }

    /// Forgets the places of the cards of machines that are not in the group any more.
    ///
    /// # Parameters
    /// - `machines`: the machines that stay.
    ///
    /// # Returns
    /// `true` when something was dropped.
    // TEST:groups::tests[leaving_a_group_drops_the_places_of_that_machines_cards]
    pub fn keep_only(&mut self, machines: &[String]) -> bool {
        let before = self.order.len();
        self.order.retain(|k| machines.contains(&k.machine));
        before != self.order.len()
    }

    /// Forgets the places of the cards of one machine (it was removed).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    ///
    /// # Returns
    /// `true` when something was dropped.
    pub fn forget(&mut self, machine: &str) -> bool {
        let before = self.order.len();
        self.order.retain(|k| k.machine != machine);
        before != self.order.len()
    }
}

/// A set of machines that are looked at together. A machine may be in several groups.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// The group's id; [`ALL_ID`] for the built-in group.
    pub id: String,
    /// The name the person gave; empty for the built-in group (the app shows a translated name for it).
    pub name: String,
    /// The machines' keys, in the order the person chose (also the order of the badges and of the sources of the merged list).
    pub machines: Vec<String>,
    /// How the group shows its spaces.
    #[serde(default)]
    pub listing: GroupListing,
}

impl Group {
    /// The built-in group of all machines.
    ///
    /// # Parameters
    /// - `machines`: every machine's key, in the machine list's order.
    /// - `listing`: the listing it keeps under its own key.
    pub fn all(machines: Vec<String>, listing: GroupListing) -> Group {
        Group {
            id: ALL_ID.to_owned(),
            name: String::new(),
            machines,
            listing,
        }
    }

    /// Whether this is the built-in group of all machines.
    pub fn is_built_in(&self) -> bool {
        self.id == ALL_ID
    }

    /// Whether the group merges machines: with one machine it behaves exactly like that machine (its own list, no corner tags).
    // TEST:groups::tests[a_group_of_one_machine_is_not_merged]
    pub fn is_merged(&self) -> bool {
        self.machines.len() > 1
    }
}

/// What one machine brings into a merged list.
#[derive(Clone, Debug)]
pub struct Source {
    /// The machine's key.
    pub machine: String,
    /// Its first-level cards in its own order (already cut down by the group's "only what needs you" switch).
    pub cards: Vec<Card>,
    /// Whether the machine cannot be reached now ([`is_away`]).
    pub away: bool,
}

/// A first-level card of a merged list.
#[derive(Clone, Debug)]
pub struct GroupCard<'a> {
    /// Which space of which machine.
    pub key: SpaceKey,
    /// The card; the worktrees under it are inside it.
    pub card: &'a Card,
    /// Whether its machine cannot be reached now.
    pub away: bool,
}

/// The first-level cards of the merged tree.
///
/// # Parameters
/// - `sources`: what each machine brings, in the order of the group.
/// - `listing`: the group's listing; its own order of cards wins.
///
/// # Returns
/// The cards: the ones the person placed first, in that order, then the others machine by machine, each machine in its own
/// order.
// TEST:groups::tests[the_tree_follows_the_groups_own_order_and_new_cards_go_to_the_end]
pub fn merged_cards<'a>(sources: &'a [Source], listing: &GroupListing) -> Vec<GroupCard<'a>> {
    let mut all: Vec<GroupCard> = sources
        .iter()
        .flat_map(|s| {
            s.cards.iter().map(|c| GroupCard {
                key: SpaceKey::new(&s.machine, &c.id),
                card: c,
                away: s.away,
            })
        })
        .collect();
    // Stable: a card with no place keeps its place among the others (machine order, then the machine's own order).
    all.sort_by_key(|c| {
        listing
            .order
            .iter()
            .position(|k| *k == c.key)
            .unwrap_or(usize::MAX)
    });
    all
}

/// A pane of the merged urgency list.
#[derive(Clone, Debug)]
pub struct GroupUrgent {
    /// The machine the pane lives on.
    pub machine: String,
    /// The pane and its space.
    pub row: UrgentRow,
    /// Whether its machine cannot be reached now.
    pub away: bool,
}

/// The merged urgency list: every pane of every machine, ranked like the list of one machine, but the panes of a machine that
/// cannot be reached come last (among themselves in the same urgency order).
///
/// # Parameters
/// - `sources`: what each machine brings, in the order of the group.
/// - `held`: the pane keys in the order the list had a moment ago; while it is given that order is kept (a pane it does
///   not know goes to the end, sorted). Addresses are unique across machines.
///
/// # Returns
/// The panes.
// TEST:groups::tests[the_urgency_list_is_one_list_and_an_away_machine_goes_last, a_held_order_keeps_the_merged_list_still]
pub fn merged_urgent(sources: &[Source], held: Option<&[String]>) -> Vec<GroupUrgent> {
    let all: Vec<GroupUrgent> = sources
        .iter()
        .flat_map(|s| {
            tree_rows(&s.cards).into_iter().map(|row| GroupUrgent {
                machine: s.machine.clone(),
                row,
                away: s.away,
            })
        })
        .collect();
    // The rule of "away machines last, then the urgency rule" is in one place; the sort is stable, so ties keep the source order.
    let sorted = |mut rows: Vec<GroupUrgent>| {
        rows.sort_by(|a, b| {
            a.away
                .cmp(&b.away)
                .then_with(|| urgency_cmp(&a.row, &b.row))
        });
        rows
    };
    let Some(held) = held else {
        return sorted(all);
    };
    let (mut known, unknown): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|r| held.contains(&r.row.row.key));
    known.sort_by_key(|r| held.iter().position(|a| *a == r.row.row.key));
    known.extend(sorted(unknown));
    known
}

/// The place to give [`GroupListing::move_card`] after a drop: where the card under the pointer is.
///
/// # Parameters
/// - `target`: the card under the pointer.
/// - `id`: the card that is moved.
/// - `cards`: the cards as drawn now.
///
/// # Returns
/// The target's index; `None` for a drop on itself or on an unknown card.
// TEST:groups::tests[a_drop_on_itself_or_a_stranger_goes_nowhere]
pub fn place_of(target: &SpaceKey, id: &SpaceKey, cards: &[SpaceKey]) -> Option<usize> {
    if target == id {
        return None;
    }
    cards.iter().position(|c| c == target)
}

#[cfg(test)]
mod tests {
    use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
    use dogr_shell::{LinkState, Machine};

    use crate::testing as t;

    use super::{
        ALL_ID, EMOJI, Group, GroupListing, Source, SpaceKey, avatar_slot, is_away, merged_cards,
        merged_urgent, normalized_emoji, place_of,
    };
    use crate::agent_dots::Level;
    use crate::workspaces::{Card, Child, PaneRow, TabGroup};

    /// A row; an agent when `level` is given.
    fn row(address: &str, level: Option<Level>, since_ms: u64) -> PaneRow {
        let agent = if level.is_some() { "pi" } else { SHELL_AGENT };
        PaneRow {
            key: address.into(),
            agent,
            program: dogr_hc::programs::program_of(agent, ""),
            status: AgentStatus::Idle,
            level,
            failed: false,
            title: address.into(),
            branch: "~".into(),
            age: None,
            since_ms,
            folder: String::new(),
        }
    }

    /// A first-level card of one tab with these rows.
    fn card(id: &str, rows: Vec<PaneRow>) -> Card {
        Card {
            id: id.into(),
            title: id.into(),
            initial: "X".into(),
            slot: 0,
            git_line: None,
            git_branch: None,
            folder: String::new(),
            nested: false,
            is_worktree: false,
            missing: false,
            last_pane: None,
            children: vec![Child::Tab(TabGroup {
                id: format!("{id}-t"),
                label: "1".into(),
                named: false,
                rows,
            })],
        }
    }

    /// What a machine brings.
    fn source(machine: &str, cards: Vec<Card>, away: bool) -> Source {
        Source {
            machine: machine.into(),
            cards,
            away,
        }
    }

    /// The keys of the cards of a merged list.
    fn keys(cards: &[super::GroupCard]) -> Vec<(String, String)> {
        cards
            .iter()
            .map(|c| (c.key.machine.clone(), c.key.space.clone()))
            .collect()
    }

    /// A machine of the core in a given link state (`None`: the machine the core runs on).
    fn machine_in(link: Option<LinkState>) -> Machine {
        match link {
            None => t::machine("box", Vec::new()),
            Some(link) => {
                let mut machine = t::machine_on("box", Vec::new());
                machine.link = link;
                machine
            }
        }
    }

    #[test]
    fn only_the_listed_pictures_are_kept() {
        assert_eq!(EMOJI.len(), 56);
        // The first 26 are the iOS list, in its order; the desktop's own come after them.
        assert_eq!(EMOJI[0], "🐱");
        assert_eq!(EMOJI[25], "💎");
        // No picture is listed twice (a repeated one would show two cells that mean the same).
        let mut seen = std::collections::HashSet::new();
        assert!(EMOJI.iter().all(|e| seen.insert(*e)));
        assert_eq!(normalized_emoji("🦊"), Some("🦊"));
        assert_eq!(normalized_emoji("🎸"), Some("🎸"));
        assert_eq!(normalized_emoji("🐶"), None);
        assert_eq!(normalized_emoji(""), None);
        assert_eq!(normalized_emoji("🦊🦊"), None);
    }

    #[test]
    fn the_badge_colour_follows_the_machine_and_stays() {
        assert_eq!(avatar_slot("box", 6), avatar_slot("box", 6));
        assert!((0..6).contains(&avatar_slot("", 6)));
        // The 64-bit FNV-1a of the empty string is its offset basis.
        assert_eq!(
            avatar_slot("", 1_000_003),
            (0xcbf2_9ce4_8422_2325_u64 % 1_000_003) as usize
        );
        // One slot always gives 0, and zero slots do not divide by zero.
        assert_eq!(avatar_slot("box", 1), 0);
        assert_eq!(avatar_slot("box", 0), 0);
    }

    #[test]
    fn only_an_offline_or_unpaired_machine_is_away() {
        assert!(!is_away(&machine_in(None)));
        assert!(!is_away(&machine_in(Some(LinkState::Connected))));
        assert!(!is_away(&machine_in(Some(LinkState::Connecting))));
        assert!(!is_away(&machine_in(Some(LinkState::Other(
            "needs_update".into()
        )))));
        assert!(is_away(&machine_in(Some(LinkState::Unreachable))));
        assert!(is_away(&machine_in(Some(LinkState::NeedsLogin))));
    }

    #[test]
    // TEST:rex_hosts::tests[a_machine_is_told_by_its_connection]
    fn a_rex_server_that_does_not_answer_is_away() {
        let mut rex = machine_in(Some(LinkState::Unreachable));
        rex.origin = dogr_shell::Origin::Host;
        rex.id.connection = dogr_shell::ConnectionId::new("rex-abc");
        assert!(is_away(&rex));
        rex.link = LinkState::Connected;
        assert!(!is_away(&rex));
    }

    #[test]
    fn a_group_of_one_machine_is_not_merged() {
        let one = Group::all(vec!["".into()], GroupListing::default());
        let two = Group::all(vec!["".into(), "box".into()], GroupListing::default());
        assert!(one.is_built_in() && !one.is_merged());
        assert!(two.is_merged());
        assert_eq!(one.id, ALL_ID);
    }

    #[test]
    fn the_tree_follows_the_groups_own_order_and_new_cards_go_to_the_end() {
        let sources = vec![
            source("", vec![card("a", vec![]), card("b", vec![])], false),
            source("box", vec![card("a", vec![]), card("c", vec![])], false),
        ];
        // No own order: machine by machine, each in its own order; the same space id on two machines stays two cards.
        let none = merged_cards(&sources, &GroupListing::default());
        assert_eq!(
            keys(&none),
            [("", "a"), ("", "b"), ("box", "a"), ("box", "c")]
                .map(|(m, s)| (m.to_owned(), s.to_owned()))
        );
        // A saved order wins; a card it does not name goes after the placed ones, in the default order.
        let listing = GroupListing {
            order: vec![SpaceKey::new("box", "c"), SpaceKey::new("", "b")],
            ..GroupListing::default()
        };
        let placed = merged_cards(&sources, &listing);
        assert_eq!(
            keys(&placed),
            [("box", "c"), ("", "b"), ("", "a"), ("box", "a")]
                .map(|(m, s)| (m.to_owned(), s.to_owned()))
        );
    }

    #[test]
    fn a_card_moves_across_machines_and_the_order_is_kept() {
        let a = SpaceKey::new("", "a");
        let b = SpaceKey::new("", "b");
        let c = SpaceKey::new("box", "c");
        let drawn = vec![a.clone(), b.clone(), c.clone()];
        let mut listing = GroupListing::default();
        // A card of another machine goes before the first one.
        assert!(listing.move_card(&c, &a, false, &drawn));
        assert_eq!(listing.order, vec![c.clone(), a.clone(), b.clone()]);
        // Moving it to where it already is changes nothing, and neither does a move onto itself.
        assert!(!listing.move_card(&c, &a, false, &[c.clone(), a.clone(), b.clone()]));
        assert!(!listing.move_card(&a, &a, true, &drawn));
        // A card that is not drawn is not moved.
        assert!(!listing.move_card(&SpaceKey::new("x", "y"), &a, true, &drawn));
        // A card that is not drawn now (its machine is away) keeps its old place at the end.
        let away = SpaceKey::new("far", "z");
        let mut kept = GroupListing {
            order: vec![a.clone(), away.clone()],
            ..GroupListing::default()
        };
        assert!(kept.move_card(&b, &a, false, &[a.clone(), b.clone()]));
        assert_eq!(kept.order, vec![b, a, away]);
    }

    #[test]
    fn a_space_key_survives_being_a_token() {
        for key in [SpaceKey::new("", "sp1"), SpaceKey::new("box", "sp 2")] {
            assert_eq!(SpaceKey::from_token(&key.token()), Some(key));
        }
        // This computer has an empty machine key: the token still tells the two parts apart.
        assert_ne!(
            SpaceKey::new("", "a").token(),
            SpaceKey::new("a", "").token()
        );
        assert_eq!(SpaceKey::from_token("no separator"), None);
    }

    #[test]
    fn a_drawn_order_is_saved_and_unseen_cards_keep_their_place() {
        let (a, b) = (SpaceKey::new("", "a"), SpaceKey::new("box", "b"));
        let away = SpaceKey::new("far", "z");
        let mut listing = GroupListing {
            order: vec![a.clone(), away.clone()],
            ..GroupListing::default()
        };
        // The same order again changes nothing.
        assert!(!listing.place(vec![a.clone()]));
        assert!(listing.place(vec![b.clone(), a.clone()]));
        assert_eq!(listing.order, vec![b, a, away]);
    }

    #[test]
    fn leaving_a_group_drops_the_places_of_that_machines_cards() {
        let mut listing = GroupListing {
            order: vec![SpaceKey::new("", "a"), SpaceKey::new("box", "c")],
            ..GroupListing::default()
        };
        assert!(listing.keep_only(&["".to_owned()]));
        assert_eq!(listing.order, vec![SpaceKey::new("", "a")]);
        assert!(!listing.keep_only(&["".to_owned()]));
        assert!(listing.forget(""));
        assert!(listing.order.is_empty());
    }

    #[test]
    fn the_urgency_list_is_one_list_and_an_away_machine_goes_last() {
        let sources = vec![
            source(
                "",
                vec![card(
                    "a",
                    vec![row("t1", Some(Level::Recent), 5), row("t2", None, 0)],
                )],
                false,
            ),
            source(
                "box",
                vec![card("a", vec![row("box/t1", Some(Level::Needs), 1)])],
                false,
            ),
            source(
                "far",
                vec![card("a", vec![row("far/t1", Some(Level::Needs), 9)])],
                true,
            ),
        ];
        let list = merged_urgent(&sources, None);
        let order: Vec<&str> = list.iter().map(|r| r.row.row.key.as_str()).collect();
        // What needs a person first, then the resting agent, then the shell; the away machine's pane is last although it needs a person.
        assert_eq!(order, ["box/t1", "t1", "t2", "far/t1"]);
        assert!(list[3].away && !list[0].away);
    }

    #[test]
    fn a_held_order_keeps_the_merged_list_still() {
        let sources = vec![
            source(
                "",
                vec![card("a", vec![row("t1", Some(Level::Recent), 5)])],
                false,
            ),
            source(
                "box",
                vec![card(
                    "a",
                    vec![
                        row("box/t1", Some(Level::Needs), 1),
                        row("box/t2", Some(Level::Needs), 2),
                    ],
                )],
                false,
            ),
        ];
        let held = vec!["t1".to_owned(), "box/t1".to_owned()];
        let list = merged_urgent(&sources, Some(&held));
        let order: Vec<&str> = list.iter().map(|r| r.row.row.key.as_str()).collect();
        // The held order stays; a pane it does not know goes to the end.
        assert_eq!(order, ["t1", "box/t1", "box/t2"]);
    }

    #[test]
    fn a_drop_on_itself_or_a_stranger_goes_nowhere() {
        let a = SpaceKey::new("", "a");
        let b = SpaceKey::new("box", "b");
        let drawn = vec![a.clone(), b.clone()];
        assert_eq!(place_of(&b, &a, &drawn), Some(1));
        assert_eq!(place_of(&a, &a, &drawn), None);
        assert_eq!(place_of(&SpaceKey::new("x", "y"), &a, &drawn), None);
    }
}
