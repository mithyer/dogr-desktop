//! Cards that hold no terminal ("hollow" cards): the rules, as plain data.
//!
//! The core knows a workspace only through its live terminals, so when the last terminal of a card is closed (or its shell
//! ends) the space is gone from the core's world. The person decided (2026-12-09) that closing the last terminal must not
//! make the card vanish, the same as a Rex session that stays on its server. Dogr keeps such a card instead: it remembers
//! the card (its id and folder, `Store::set_hollow`) and puts an empty [`dogr_shell::Workspace`] back into every world that
//! arrives (`DogrApp::with_hollow`). The card then shows its worktrees (if any) and a note that it has no terminal, and its
//! plus menu still starts a terminal, an agent or a worktree in the folder (which makes the space real again).
//!
//! A card goes only when the person lets it go: its "Remove" button (`DogrApp::drop_hollow`, or `DogrApp::close_space` for
//! a card that still had terminals, which is why that one is passed to [`plan`] as `leaving`), or when a terminal of the
//! same space comes back.
//!
//! This module decides when a card is kept and when it is let go; it does not touch the store or the window.
// TEST:hollow::tests (this file)
use std::collections::HashSet;

/// A space of the previous world that had at least one terminal.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    /// The space id.
    pub id: String,
    /// The space's folder (the one the core or Dogr gave it, not a private override of the window).
    pub folder: String,
}

/// What to do with the cards that are or may be kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The cards to put into the world and to remember: space id and folder.
    pub keep: Vec<(String, String)>,
    /// The space ids to forget (and not to put into the world).
    pub clear: Vec<String>,
}

/// Decides, for one machine and one new world, which empty cards are kept.
///
/// A space that the previous world had with terminals and the new world does not list is kept, unless the person was
/// closing the whole card. A card that was kept before stays until its space has terminals again (it is a real card then)
/// or the person lets it go. So a world that arrives empty (the machine is still filling in, or its core was restarted)
/// lets nothing go either; the cards come back to life when their spaces are listed again.
///
/// # Parameters
/// - `hosts`: the spaces of the previous world that had terminals (the ones that can leave the world now).
/// - `marked`: the cards remembered as kept, with their folders.
/// - `alive`: the space ids of the new world as the core reports them, before any kept card is put in.
/// - `leaving`: the space ids the person is closing on purpose (their last terminal going is not "the last terminal was
///   closed" but "the card was removed"); they are not kept and are forgotten.
///
/// # Returns
/// The cards to keep and the ones to forget.
// TEST:hollow::tests[closing_the_last_pane_keeps_the_card, a_card_with_terminals_again_is_forgotten, a_remembered_card_comes_back_after_a_start, a_card_closed_on_purpose_goes, an_empty_world_keeps_every_card]
pub fn plan(
    hosts: &[Host],
    marked: &[(String, String)],
    alive: &HashSet<&str>,
    leaving: &HashSet<&str>,
) -> Plan {
    let mut plan = Plan::default();
    let mut decided: HashSet<&str> = HashSet::new();
    // One entry for every candidate: a space of the previous world first (its folder is the fresher one), then the cards
    // that only the store remembers.
    let candidates = hosts
        .iter()
        .map(|h| (h.id.as_str(), h.folder.as_str()))
        .chain(
            marked
                .iter()
                .map(|(id, folder)| (id.as_str(), folder.as_str())),
        );
    for (id, folder) in candidates {
        if !decided.insert(id) {
            continue;
        }
        // Its own terminals are back (or never left), or the person is closing it: nothing to keep.
        if alive.contains(id) || leaving.contains(id) {
            plan.clear.push(id.to_owned());
        } else {
            plan.keep.push((id.to_owned(), folder.to_owned()));
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: &str) -> Host {
        Host {
            id: id.to_owned(),
            folder: format!("/{id}"),
        }
    }

    fn mark(id: &str) -> (String, String) {
        (id.to_owned(), format!("/{id}"))
    }

    fn ids<'a>(list: &[&'a str]) -> HashSet<&'a str> {
        list.iter().copied().collect()
    }

    #[test]
    fn closing_the_last_pane_keeps_the_card() {
        // `sp1` had terminals in the previous world and is gone from the new one; `sp2` is still there.
        let plan = plan(&[host("sp1"), host("sp2")], &[], &ids(&["sp2"]), &ids(&[]));
        assert_eq!(plan.keep, vec![mark("sp1")]);
        // `sp2` is a real card: nothing to keep, and a stale memory of it is let go.
        assert_eq!(plan.clear, vec!["sp2".to_owned()]);
    }

    #[test]
    fn a_card_with_terminals_again_is_forgotten() {
        let marked = [mark("sp1")];
        let plan = plan(&[], &marked, &ids(&["sp1"]), &ids(&[]));
        assert!(plan.keep.is_empty());
        assert_eq!(plan.clear, vec!["sp1".to_owned()]);
    }

    #[test]
    fn a_remembered_card_comes_back_after_a_start() {
        // The previous world knows nothing yet (the app has just started): the remembered card is put in.
        let plan = plan(&[], &[mark("sp1")], &ids(&["sp2"]), &ids(&[]));
        assert_eq!(plan.keep, vec![mark("sp1")]);
        assert!(plan.clear.is_empty());
    }

    #[test]
    fn a_card_closed_on_purpose_goes() {
        // The person removed `sp1` (it had terminals) and `sp2` (it was kept already): neither is kept.
        let plan = plan(
            &[host("sp1")],
            &[mark("sp2")],
            &ids(&["sp3"]),
            &ids(&["sp1", "sp2"]),
        );
        assert!(plan.keep.is_empty());
        assert_eq!(plan.clear, vec!["sp1".to_owned(), "sp2".to_owned()]);
    }

    #[test]
    fn an_empty_world_keeps_every_card() {
        // A connected machine that lists no space at all (its core was restarted, or it is still filling in): every space
        // of the previous world and every kept card stays as an empty card.
        let plan = plan(&[host("sp1")], &[mark("sp2")], &ids(&[]), &ids(&[]));
        assert_eq!(plan.keep, vec![mark("sp1"), mark("sp2")]);
        assert!(plan.clear.is_empty());
    }

    #[test]
    fn a_space_in_both_lists_counts_once_and_the_fresher_folder_wins() {
        let hosts = [Host {
            id: "sp1".to_owned(),
            folder: "/new".to_owned(),
        }];
        let marked = [("sp1".to_owned(), "/old".to_owned())];
        let plan = plan(&hosts, &marked, &ids(&[]), &ids(&[]));
        assert_eq!(plan.keep, vec![("sp1".to_owned(), "/new".to_owned())]);
    }
}
