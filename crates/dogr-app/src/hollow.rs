//! Main cards that hold only worktrees ("hollow" cards): the rules, as plain data.
//!
//! The core knows a workspace only through its live terminals, so when the last terminal of a main checkout's card is
//! closed the space is gone from the world, and the worktree cards that hung inside it would jump out to the first level.
//! Dogr keeps such a card instead: it remembers the card (its id and folder, `Store::set_hollow`) and puts an empty
//! [`dogr_hc::world::Space`] back into every world that arrives (`DogrApp::with_hollow`). The card then shows its worktrees
//! and nothing else, and its plus menu still starts a terminal, an agent or a worktree in the main folder (which makes the
//! space real again).
//!
//! This module decides when a card is kept and when it is let go; it does not touch the store or the window.
// TEST:hollow::tests (this file)
use crate::workspaces::{Card, Child};
use std::collections::HashSet;

/// A first-level card of the previous world that held worktrees.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    /// The card's space id.
    pub id: String,
    /// The card's folder.
    pub folder: String,
    /// The space ids of the worktree cards inside it.
    pub children: Vec<String>,
}

/// What to do with the cards that are or may be kept for their worktrees.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The cards to put into the world and to remember: space id and folder.
    pub keep: Vec<(String, String)>,
    /// The space ids to forget (and not to put into the world).
    pub clear: Vec<String>,
}

/// The cards that hold at least one worktree.
///
/// # Parameters
/// - `cards`: the first-level cards of a machine, built without any filter.
///
/// # Returns
/// One entry per such card, in the order of the cards.
// TEST:hollow::tests[hosts_are_the_cards_with_worktrees]
pub fn hosts(cards: &[Card]) -> Vec<Host> {
    cards
        .iter()
        .filter_map(|card| {
            let children: Vec<String> = card
                .children
                .iter()
                .filter_map(|c| match c {
                    Child::Worktree(k) => Some(k.id.clone()),
                    Child::Tab(_) => None,
                })
                .collect();
            (!children.is_empty()).then(|| Host {
                id: card.id.clone(),
                folder: card.folder.clone(),
                children,
            })
        })
        .collect()
}

/// Decides, for one machine and one new world, which cards are kept for their worktrees.
///
/// A card that held worktrees and has no space in the new world is kept while one of those worktrees is still there, and
/// forgotten when the last one is gone. A card that was kept before but is not a host of the previous world (the app has
/// just started, or the machine has just come back, so nothing says yet what hangs in it) is kept; one that the previous
/// world did hold as an empty space but showed no card for is forgotten once git has answered about every folder (so the
/// missing card is real, not a git answer that has not come yet). A card whose space has terminals again is forgotten: it
/// is a real card now.
///
/// # Parameters
/// - `hosts`: the cards of the previous world that held worktrees (see [`hosts`]).
/// - `marked`: the cards remembered as kept, with their folders.
/// - `old_spaces`: the space ids of the previous world (kept cards that were put into it included).
/// - `alive`: the space ids of the new world as the core reports them, before any kept card is put in.
/// - `settled`: whether git has answered about every folder of the previous world.
///
/// # Returns
/// The cards to keep and the ones to forget.
// TEST:hollow::tests[closing_the_last_pane_keeps_the_card_while_a_worktree_is_left, the_last_worktree_going_lets_the_card_go, a_card_with_terminals_again_is_forgotten, a_remembered_card_comes_back_after_a_start, a_card_that_never_got_a_worktree_goes_when_git_has_answered, an_empty_world_changes_nothing]
pub fn plan(
    hosts: &[Host],
    marked: &[(String, String)],
    old_spaces: &HashSet<&str>,
    alive: &HashSet<&str>,
    settled: bool,
) -> Plan {
    let mut plan = Plan::default();
    // A world with no space at all may be a connection that is still filling in: nothing is let go then.
    let nothing_alive = alive.is_empty();
    let mut decided: HashSet<&str> = HashSet::new();
    for host in hosts {
        decided.insert(host.id.as_str());
        if alive.contains(host.id.as_str()) {
            // Its own terminals are back (or never left): a real card, nothing to keep.
            plan.clear.push(host.id.clone());
        } else if nothing_alive || host.children.iter().any(|c| alive.contains(c.as_str())) {
            plan.keep.push((host.id.clone(), host.folder.clone()));
        } else {
            plan.clear.push(host.id.clone());
        }
    }
    for (id, folder) in marked {
        if decided.contains(id.as_str()) {
            continue;
        }
        if alive.contains(id.as_str()) {
            plan.clear.push(id.clone());
        } else if nothing_alive || !old_spaces.contains(id.as_str()) || !settled {
            plan.keep.push((id.clone(), folder.clone()));
        } else {
            plan.clear.push(id.clone());
        }
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card with the given worktree children (ids) and nothing else.
    fn card(id: &str, worktrees: &[&str]) -> Card {
        let kid = |id: &str| {
            Child::Worktree(Box::new(Card {
                children: Vec::new(),
                nested: true,
                is_worktree: true,
                ..card_of(id)
            }))
        };
        Card {
            children: worktrees.iter().map(|w| kid(w)).collect(),
            ..card_of(id)
        }
    }

    /// A bare card.
    fn card_of(id: &str) -> Card {
        Card {
            id: id.to_owned(),
            title: id.to_owned(),
            initial: "X".to_owned(),
            slot: 0,
            git_line: None,
            repo_line: None,
            git_branch: None,
            folder: format!("/{id}"),
            nested: false,
            is_worktree: false,
            last_pane: None,
            children: Vec::new(),
        }
    }

    fn host(id: &str, children: &[&str]) -> Host {
        Host {
            id: id.to_owned(),
            folder: format!("/{id}"),
            children: children.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn ids<'a>(list: &[&'a str]) -> HashSet<&'a str> {
        list.iter().copied().collect()
    }

    #[test]
    fn hosts_are_the_cards_with_worktrees() {
        let cards = [card("sp1", &["wt1", "wt2"]), card("sp2", &[])];
        assert_eq!(hosts(&cards), vec![host("sp1", &["wt1", "wt2"])]);
    }

    #[test]
    fn closing_the_last_pane_keeps_the_card_while_a_worktree_is_left() {
        let hosts = [host("sp1", &["wt1", "wt2"])];
        // `sp1` is gone from the world, `wt2` is still there.
        let plan = plan(
            &hosts,
            &[],
            &ids(&["sp1", "wt1", "wt2"]),
            &ids(&["wt2"]),
            true,
        );
        assert_eq!(plan.keep, vec![("sp1".to_owned(), "/sp1".to_owned())]);
        assert!(plan.clear.is_empty());
    }

    #[test]
    fn the_last_worktree_going_lets_the_card_go() {
        // The card was kept and held one worktree; both the card's terminals and that worktree are gone.
        let hosts = [host("sp1", &["wt1"])];
        let marked = [("sp1".to_owned(), "/sp1".to_owned())];
        let plan = plan(
            &hosts,
            &marked,
            &ids(&["sp1", "wt1", "other"]),
            &ids(&["other"]),
            true,
        );
        assert!(plan.keep.is_empty());
        assert_eq!(plan.clear, vec!["sp1".to_owned()]);
    }

    #[test]
    fn a_card_with_terminals_again_is_forgotten() {
        let marked = [("sp1".to_owned(), "/sp1".to_owned())];
        // As a host of the previous world, and as a card that only the store remembers.
        let with_host = plan(
            &[host("sp1", &["wt1"])],
            &marked,
            &ids(&["sp1"]),
            &ids(&["sp1", "wt1"]),
            true,
        );
        assert!(with_host.keep.is_empty());
        assert_eq!(with_host.clear, vec!["sp1".to_owned()]);
        let without = plan(&[], &marked, &ids(&[]), &ids(&["sp1"]), true);
        assert!(without.keep.is_empty());
        assert_eq!(without.clear, vec!["sp1".to_owned()]);
    }

    #[test]
    fn a_remembered_card_comes_back_after_a_start() {
        // The previous world knows nothing yet (the app has just started): the remembered card is put in.
        let marked = [("sp1".to_owned(), "/sp1".to_owned())];
        let plan = plan(&[], &marked, &ids(&[]), &ids(&["wt1"]), true);
        assert_eq!(plan.keep, vec![("sp1".to_owned(), "/sp1".to_owned())]);
        assert!(plan.clear.is_empty());
    }

    #[test]
    fn a_card_that_never_got_a_worktree_goes_when_git_has_answered() {
        // The previous world held the empty space but showed no card for it (it is not a host).
        let marked = [("sp1".to_owned(), "/sp1".to_owned())];
        let old = ids(&["sp1", "wt1"]);
        let alive = ids(&["wt1"]);
        // Git has not answered about every folder yet: the missing card may only be a missing answer, so it is kept.
        assert_eq!(plan(&[], &marked, &old, &alive, false).keep.len(), 1);
        // Git has answered: nothing hangs in it, so it goes.
        let settled = plan(&[], &marked, &old, &alive, true);
        assert!(settled.keep.is_empty());
        assert_eq!(settled.clear, vec!["sp1".to_owned()]);
    }

    #[test]
    fn an_empty_world_changes_nothing() {
        // A connected machine that lists no space at all may still be filling in: nothing is let go.
        let hosts = [host("sp1", &["wt1"])];
        let marked = [("sp2".to_owned(), "/sp2".to_owned())];
        let plan = plan(&hosts, &marked, &ids(&["sp1", "sp2"]), &ids(&[]), true);
        assert_eq!(plan.keep.len(), 2);
        assert!(plan.clear.is_empty());
    }
}
