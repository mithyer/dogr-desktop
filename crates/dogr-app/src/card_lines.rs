//! Which lines a card with a commander shows, as plain data: a solid one from the card's title to the commander, and a dashed
//! one from the commander to everything it directs.
//!
//! In such a card the lines say who directs whom and never what is chosen, so they stay as they are whatever is clicked, and
//! a terminal the person opened has none. A card without a commander has the line to what is chosen instead
//! ([`crate::workspaces::Card::line_end`]). The drawing of both is in `ui/tree_area.rs`.
use crate::workspaces::{Card, Child, Lead, TabGroup};

/// Where the lines of a card begin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// A solid line leads from the card's title to the row of this pane, the commander; the dashed one goes on from there.
    Commander(String),
    /// The same with the empty box of a commander that is not running.
    Stopped,
    /// A worktree's card: the dashed line of the card around it ends at the title, and this card's goes on from that dot.
    Around,
}

/// Something the commander directs: an end of the dashed line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// The row of the agent in this pane.
    Row(String),
    /// The title of the worktree's card with this space id.
    Worktree(String),
}

/// The lines of one card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lines {
    /// Where they begin.
    pub head: Head,
    /// Where the dashed one ends, from the top of the card down.
    pub ends: Vec<End>,
    /// Whether they are drawn pale, because the commander is not running.
    pub pale: bool,
}

/// The space whose commander the lines of a card belong to.
///
/// # Parameters
/// - `card`: the card.
///
/// # Returns
/// The id of the space; `None` for a card without lines of a commander.
fn home(card: &Card) -> Option<&str> {
    match &card.lead {
        Lead::Here | Lead::Stopped => Some(&card.id),
        Lead::Around { home, .. } => Some(home),
        Lead::Nobody | Lead::Beside => None,
    }
}

/// The lines of a card that a commander works in.
///
/// # Parameters
/// - `card`: the card, with its children in the order they are drawn in.
///
/// # Returns
/// The lines; `None` for a card without a commander and for a worktree's card the commander has nothing to do with.
// TEST:card_lines::tests[a_commander_leads_to_its_agents_only, a_worktree_goes_on_from_its_title, the_lines_of_a_stopped_commander_are_pale, no_lines_without_a_commander]
pub fn of(card: &Card) -> Option<Lines> {
    let home = home(card)?;
    let (head, pale) = match &card.lead {
        Lead::Here => match card.children.first() {
            // The commander is the first row of its card (`workspaces::sort_children`).
            Some(Child::Tab(group)) => (Head::Commander(group.rows.first()?.key.clone()), false),
            _ => return None,
        },
        Lead::Stopped => (Head::Stopped, true),
        Lead::Around { stopped, .. } => (Head::Around, *stopped),
        Lead::Nobody | Lead::Beside => return None,
    };
    let mut ends = Vec::new();
    for child in &card.children {
        match child {
            Child::Tab(group) => ends.extend(
                (group.rows.iter())
                    .filter(|row| row.directed_by.as_deref() == Some(home))
                    .map(|row| End::Row(row.key.clone())),
            ),
            Child::Worktree(kid) => {
                if matches!(&kid.lead, Lead::Around { home: around, .. } if around == home) {
                    ends.push(End::Worktree(kid.id.clone()));
                }
            }
        }
    }
    Some(Lines { head, ends, pale })
}

/// Whether a thin line tells a tab group from the one above it. There is none between a commander and its agents: each agent
/// has a tab of its own, so there would be one between every two of them, and they belong together.
///
/// # Parameters
/// - `card`: the card.
/// - `at`: the index of the tab group among the card's children.
// TEST:card_lines::tests[no_divider_between_a_commander_and_its_agents]
pub fn divided(card: &Card, at: usize) -> bool {
    let above = at.checked_sub(1).and_then(|above| card.children.get(above));
    let (Some(Child::Tab(above)), Some(Child::Tab(group))) = (above, card.children.get(at)) else {
        return false;
    };
    let Some(home) = home(card) else {
        return true;
    };
    // The commander is the first row of all. It is told by its place and not by `PaneRow::commander`, which is not set yet while
    // it is being started: the divider would go away when it runs.
    let first = usize::from(at == 1 && card.lead == Lead::Here);
    let led = |group: &TabGroup, from: usize| {
        (group.rows.iter().skip(from)).all(|row| row.directed_by.as_deref() == Some(home))
    };
    !(led(above, first) && led(group, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspaces::testing::{card, row};

    /// The card of a space `a` with a commander `t1`, an agent `t2` of it, the person's own terminal `t3`, another agent `t4`
    /// and a worktree `a.w1` with the agent `t5` and a terminal `t6`.
    fn led(lead: Lead) -> Card {
        let directed = |key: &str| {
            let mut row = row(key, None, 0);
            row.directed_by = Some("a".to_owned());
            row
        };
        let mut commander = row("t1", None, 0);
        commander.commander = true;
        let mut kid = card("a.w1", vec![vec![directed("t5")], vec![row("t6", None, 0)]]);
        kid.nested = true;
        kid.lead = Lead::Around {
            home: "a".to_owned(),
            stopped: lead == Lead::Stopped,
        };
        let mut led = card(
            "a",
            vec![
                vec![commander],
                vec![directed("t2")],
                vec![row("t3", None, 0)],
                vec![directed("t4")],
            ],
        );
        led.lead = lead;
        led.children.push(Child::Worktree(Box::new(kid)));
        led
    }

    /// The worktree's card in [`led`].
    fn kid(card: &Card) -> &Card {
        match card.children.last() {
            Some(Child::Worktree(kid)) => kid,
            _ => panic!("no worktree"),
        }
    }

    #[test]
    fn a_commander_leads_to_its_agents_only() {
        let lines = of(&led(Lead::Here)).unwrap();
        assert_eq!(lines.head, Head::Commander("t1".to_owned()));
        assert!(!lines.pale);
        // The person's own terminal between the agents has no end.
        let ends = [
            End::Row("t2".to_owned()),
            End::Row("t4".to_owned()),
            End::Worktree("a.w1".to_owned()),
        ];
        assert_eq!(lines.ends, ends);
        // A worktree the commander has nothing to do with has none either.
        let mut card = led(Lead::Here);
        if let Some(Child::Worktree(kid)) = card.children.last_mut() {
            kid.lead = Lead::Beside;
        }
        assert_eq!(of(&card).unwrap().ends, ends[..2]);
    }

    #[test]
    fn a_worktree_goes_on_from_its_title() {
        let card = led(Lead::Here);
        let lines = of(kid(&card)).unwrap();
        assert_eq!(lines.head, Head::Around);
        assert_eq!(lines.ends, [End::Row("t5".to_owned())]);
    }

    #[test]
    fn the_lines_of_a_stopped_commander_are_pale() {
        let mut card = led(Lead::Stopped);
        // Its terminal is gone, so there is no row of it.
        card.children.remove(0);
        let lines = of(&card).unwrap();
        assert_eq!((lines.head, lines.pale), (Head::Stopped, true));
        assert_eq!(lines.ends.len(), 3);
        assert!(of(kid(&card)).unwrap().pale);
    }

    #[test]
    fn no_lines_without_a_commander() {
        assert_eq!(of(&led(Lead::Nobody)), None);
        assert_eq!(of(&led(Lead::Beside)), None);
    }

    #[test]
    fn no_divider_between_a_commander_and_its_agents() {
        let card = led(Lead::Here);
        let divided = |card: &Card| -> Vec<bool> {
            (0..card.children.len())
                .map(|at| super::divided(card, at))
                .collect()
        };
        // Commander, its agent, the person's terminal, an agent, the worktree (which is a box of its own).
        assert_eq!(divided(&card), [false, false, true, true, false]);
        assert_eq!(divided(kid(&card)), [false, true]);
        // One that is being started is not marked as the commander yet, and nothing moves when it is.
        let mut starting = led(Lead::Here);
        if let Some(Child::Tab(group)) = starting.children.first_mut() {
            group.rows[0].commander = false;
        }
        assert_eq!(divided(&starting), divided(&card));
        // Without a commander every two tabs are told apart, as ever.
        assert_eq!(
            divided(&led(Lead::Nobody)),
            [false, true, true, true, false]
        );
    }
}
