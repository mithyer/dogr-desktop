//! The agent dots of a machine card: how all the agents of a machine are shown at once.
//!
//! While there are few agents each gets a dot; once there are too many for two rows the card shows one dot with a
//! count for each level ("dot x10, dot x5"). The idea is the one of `AgentDotPlan` of the iOS app
//! (`app-ios/CollieKit/Sources/CollieKit/Models/AgentDotPlan.swift`), written as plain code without a window so it can
//! be tested. Unlike the phone, a row is as long as the card is wide ([`dots_per_row`]): a row is filled first and the
//! next one starts when it is full. The idle dots of a row are stacked: each one covers a quarter of the one before it, so a
//! machine with many idle agents needs little room for them, while every other dot keeps its own place ([`STACK_STEP`]).
//! A commander's dot is a square: it stands before the agents of its level and is never part of a stack, where the others would
//! hide its shape. In the counts it is one agent like the others.
//! The view maps a level to a theme colour; shells are not agents and never count.

use dogr_shell::Machine;

use crate::commander::Commanders;
use crate::identity::pane_key;
use crate::unseen::Unseen;
use crate::world_view::MachineView;

/// The most rows of dots on a card.
pub const MAX_ROWS: usize = 2;

/// How far a stacked idle dot sits from the dot before it, as a part of a dot's side: a quarter of it is covered (owner,
/// 2026-12-07: first half of a dot, then looser). A separate dot takes its side and a gap (8 and 4 px, 12 px in all), a
/// stacked one only 6 px, half of that.
pub const STACK_STEP: f32 = 0.75;

/// What a separate dot takes of a row, in the unit of [`STACK_COST`] (a dot with its gap: 12 px).
const SLOT_COST: usize = 2;

/// What a stacked idle dot takes of a row, half of what a separate dot takes (6 px of 12 px). Keep it in step with
/// [`STACK_STEP`]: step times side, over a separate dot's room.
const STACK_COST: usize = 1;

/// How urgent an agent is. The order of the variants is the order of urgency: the last one is the most urgent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// Idle or silent: nothing to do with it now.
    Recent,
    /// Working on a turn.
    Working,
    /// Finished its turn.
    Ready,
    /// Stopped and needs the person (a question, a permission, an error).
    Needs,
}

impl Level {
    /// Every level, most urgent first (the order of the counts).
    pub const ALL: [Level; 4] = [Level::Needs, Level::Ready, Level::Working, Level::Recent];
}

/// One agent among the dots of a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dot {
    /// How urgent it is, which is the dot's colour.
    pub level: Level,
    /// Whether it is the commander of its space, which is the dot's shape.
    pub commander: bool,
}

impl Dot {
    /// The dot of an agent that is no commander.
    ///
    /// # Parameters
    /// - `level`: how urgent it is.
    pub fn agent(level: Level) -> Self {
        Self {
            level,
            commander: false,
        }
    }

    /// Whether it is one of the idle dots that are stacked at the end of a row.
    // TEST:agent_dots[an_idle_commander_is_not_stacked]
    pub fn stacks(self) -> bool {
        self.level == Level::Recent && !self.commander
    }
}

/// What a card draws for its agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DotPlan {
    /// One dot per agent, in rows from the top: most urgent first, then row by row.
    Dots(Vec<Vec<Dot>>),
    /// One entry per level that has agents, most urgent first: the level and how many agents are at it.
    Counts(Vec<(Level, usize)>),
}

/// How many dots fit in a row of this width.
///
/// # Parameters
/// - `width`: the room for the row in logical pixels (what the card leaves inside its padding).
/// - `gap`: the space between two dots, in the same unit.
///
/// # Returns
/// The number of dots that fit side by side, at least one (a card never has less than one dot of room).
///
/// TEST:agent_dots[a_row_holds_as_many_dots_as_the_width_allows]
pub fn dots_per_row(width: f32, gap: f32) -> usize {
    let side = crate::status_dot::DOT_SIDE;
    // n dots take n * side + (n - 1) * gap, so n <= (width + gap) / (side + gap).
    let n = ((width + gap) / (side + gap)).floor();
    if n.is_finite() && n >= 1.0 {
        n as usize
    } else {
        1
    }
}

/// The dot of every agent of a machine. Terminals that run a plain shell are not agents.
///
/// # Parameters
/// - `machine`: the machine.
/// - `unseen`: which finished turns nobody has looked at (they are the "ready" level).
/// - `commanders`: which panes are commanders.
///
/// # Returns
/// One dot per agent, in the order the panes are listed.
///
/// TEST:agent_dots[shells_are_not_agents, the_commander_is_told_among_the_agents_of_a_machine]
pub fn dots(machine: &Machine, unseen: &Unseen, commanders: &Commanders) -> Vec<Dot> {
    machine
        .panes()
        .filter_map(|pane| {
            unseen.level(pane).map(|level| Dot {
                level,
                commander: commanders.marks(machine, &pane_key(&pane.id)),
            })
        })
        .collect()
}

/// Plans the dots of these agents.
///
/// # Parameters
/// - `dots`: every agent, in any order.
/// - `per_row`: the most dots in one row (at least one).
/// - `max_rows`: the most rows (at least one). With more agents than `per_row * max_rows` the plan is one count per
///   level.
///
/// # Returns
/// The dots, or the counts when there are too many agents.
///
/// TEST:agent_dots[a_row_is_filled_before_the_next_one_starts, a_full_plan_turns_into_counts, a_commander_stands_before_the_agents_of_its_level]
pub fn plan(dots: &[Dot], per_row: usize, max_rows: usize) -> DotPlan {
    let per_row = per_row.max(1);
    // Most urgent first, so the dots that matter come first when reading from the top left. The idle ones are last, so
    // they are the stack at the end of the last rows. Of one level the commander comes first.
    let mut sorted = dots.to_vec();
    sorted.sort_by_key(|dot| std::cmp::Reverse((dot.level, dot.commander)));
    let rows = rows(&sorted, per_row);
    // Too many agents for the rows: the card shows a count for each level instead.
    if rows.len() > max_rows.max(1) {
        let levels: Vec<Level> = sorted.iter().map(|dot| dot.level).collect();
        return DotPlan::Counts(tallies(&levels));
    }
    DotPlan::Dots(rows)
}

/// How many agents there are at each level.
///
/// # Parameters
/// - `levels`: the level of every agent, in any order.
///
/// # Returns
/// One entry per level that has agents, most urgent first.
///
/// TEST:agent_dots[tallies_skip_empty_levels]
pub fn tallies(levels: &[Level]) -> Vec<(Level, usize)> {
    Level::ALL
        .iter()
        .filter_map(|level| {
            let count = levels.iter().filter(|l| *l == level).count();
            (count > 0).then_some((*level, count))
        })
        .collect()
}

/// Splits dots into rows: a row is filled up to `per_row` dots before the next one starts (nine separate dots at eight a
/// row are 8 and 1; the card is as wide as it is, so the row takes all the room it has). An idle dot that follows another
/// idle dot in the same row is stacked on it and takes half of the room ([`STACK_COST`] of [`SLOT_COST`]); the first
/// idle dot of a row, and every other dot, takes a whole place. An idle commander is not stacked and nothing is stacked on it.
///
/// # Parameters
/// - `sorted`: the agents, most urgent first, so the idle ones are last.
/// - `per_row`: how many separate dots a row holds.
///
/// # Returns
/// The rows from the top; empty when there is nothing to show. Within a row the dots that stack ([`Dot::stacks`]) are a
/// suffix: the view draws them as one stack.
///
/// TEST:agent_dots[idle_dots_are_stacked_and_take_less_room, a_stack_starts_again_in_the_next_row, an_idle_commander_is_not_stacked]
fn rows(sorted: &[Dot], per_row: usize) -> Vec<Vec<Dot>> {
    let room = per_row * SLOT_COST;
    let mut rows: Vec<Vec<Dot>> = Vec::new();
    let mut row: Vec<Dot> = Vec::new();
    let mut used = 0;
    for &dot in sorted {
        let stacked = dot.stacks() && row.last().is_some_and(|last| last.stacks());
        let mut cost = if stacked { STACK_COST } else { SLOT_COST };
        // The dot does not fit: it starts the next row, as the first dot of it (never stacked on the row before).
        if used + cost > room && !row.is_empty() {
            rows.push(std::mem::take(&mut row));
            used = 0;
            cost = SLOT_COST;
        }
        row.push(dot);
        used += cost;
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::{Dot, DotPlan, Level, MAX_ROWS, Unseen, dots, dots_per_row, plan, tallies};
    use crate::commander::Commanders;
    use crate::testing as t;
    use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
    use dogr_shell::Pane;

    /// A row of eight dots (what a card of a middle width holds).
    const EIGHT: usize = 8;

    /// Agents at these levels, none of them a commander.
    fn agents(levels: &[Level]) -> Vec<Dot> {
        levels.iter().copied().map(Dot::agent).collect()
    }

    /// A pane that runs `agent` with this status.
    fn pane(agent: &'static str, status: AgentStatus) -> Pane {
        t::pane("this", "t1", agent, status, "")
    }

    #[test]
    fn nothing_to_show_is_no_rows() {
        assert_eq!(plan(&[], EIGHT, MAX_ROWS), DotPlan::Dots(Vec::new()));
    }

    #[test]
    fn dots_are_sorted_most_urgent_first() {
        let got = plan(
            &agents(&[Level::Recent, Level::Needs, Level::Working, Level::Ready]),
            EIGHT,
            MAX_ROWS,
        );
        assert_eq!(
            got,
            DotPlan::Dots(vec![agents(&[
                Level::Needs,
                Level::Ready,
                Level::Working,
                Level::Recent
            ])])
        );
    }

    #[test]
    fn a_row_is_filled_before_the_next_one_starts() {
        let DotPlan::Dots(rows) = plan(&agents(&[Level::Working; 9]), EIGHT, MAX_ROWS) else {
            panic!("nine agents still get a dot each");
        };
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), vec![8, 1]);
    }

    #[test]
    fn a_row_holds_as_many_dots_as_the_width_allows() {
        // Eight pixel dots with a four pixel gap: n dots need 12 n - 4 pixels.
        assert_eq!(dots_per_row(8.0, 4.0), 1);
        assert_eq!(dots_per_row(19.9, 4.0), 1);
        assert_eq!(dots_per_row(20.0, 4.0), 2);
        assert_eq!(dots_per_row(116.0, 4.0), 10);
        assert_eq!(dots_per_row(127.9, 4.0), 10);
        assert_eq!(dots_per_row(128.0, 4.0), 11);
        // A card without room, or a width that is not a number, still gets one dot.
        assert_eq!(dots_per_row(0.0, 4.0), 1);
        assert_eq!(dots_per_row(-30.0, 4.0), 1);
        assert_eq!(dots_per_row(f32::NAN, 4.0), 1);
    }

    #[test]
    fn sixteen_dots_fill_two_rows_of_eight() {
        let DotPlan::Dots(rows) = plan(&agents(&[Level::Ready; 16]), EIGHT, MAX_ROWS) else {
            panic!("sixteen agents still get a dot each");
        };
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), vec![8, 8]);
    }

    #[test]
    fn a_full_plan_turns_into_counts() {
        let mut all = vec![Level::Working; 10];
        all.extend([Level::Needs; 5]);
        all.extend([Level::Recent; 2]);
        assert_eq!(
            plan(&agents(&all), EIGHT, MAX_ROWS),
            DotPlan::Counts(vec![
                (Level::Needs, 5),
                (Level::Working, 10),
                (Level::Recent, 2)
            ])
        );
    }

    #[test]
    fn a_single_row_turns_into_counts_as_soon_as_it_is_full() {
        // A folded card has one row of eight: the ninth agent turns the dots into counts.
        assert!(matches!(
            plan(&agents(&[Level::Working; 8]), 8, 1),
            DotPlan::Dots(_)
        ));
        assert!(matches!(
            plan(&agents(&[Level::Working; 9]), 8, 1),
            DotPlan::Counts(_)
        ));
    }

    #[test]
    fn idle_dots_are_stacked_and_take_less_room() {
        // A row of eight places holds fifteen stacked idle dots (a whole place for the first, half of one for each of the
        // others), where eight separate dots would fill it.
        let DotPlan::Dots(rows) = plan(&agents(&[Level::Recent; 15]), EIGHT, 1) else {
            panic!("fifteen idle agents fit one row when they are stacked");
        };
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), vec![15]);
        // One more does not fit the single row of a folded card: counts.
        assert!(matches!(
            plan(&agents(&[Level::Recent; 16]), EIGHT, 1),
            DotPlan::Counts(_)
        ));
        // The other levels keep a whole place each: six working dots and five idle ones leave room for the first idle dot
        // and two stacked ones, the fourth starts the next row.
        let mut mixed = vec![Level::Working; 6];
        mixed.extend([Level::Recent; 5]);
        let DotPlan::Dots(rows) = plan(&agents(&mixed), EIGHT, MAX_ROWS) else {
            panic!("eleven agents still get a dot each");
        };
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), vec![9, 2]);
        assert!(rows[0][..6].iter().all(|dot| dot.level == Level::Working));
    }

    #[test]
    fn a_stack_starts_again_in_the_next_row() {
        // Seven working dots and the first idle dot fill the first row (14 + 2 of 16 halves); the next idle dot would
        // stack on it but does not fit, so it opens the second row, where a new stack starts with a whole place.
        let mut all = vec![Level::Working; 7];
        all.extend([Level::Recent; 30]);
        let DotPlan::Dots(rows) = plan(&agents(&all), EIGHT, 3) else {
            panic!("three rows hold them");
        };
        assert_eq!(
            rows.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![8, 15, 14]
        );
    }

    #[test]
    fn a_commander_stands_before_the_agents_of_its_level() {
        let commander = |level| Dot {
            level,
            commander: true,
        };
        let mut all = agents(&[Level::Working, Level::Needs, Level::Working]);
        all.push(commander(Level::Working));
        // The level decides first: it does not jump over an agent that needs the person.
        let mut expected = agents(&[Level::Needs, Level::Working, Level::Working]);
        expected.insert(1, commander(Level::Working));
        assert_eq!(plan(&all, EIGHT, MAX_ROWS), DotPlan::Dots(vec![expected]));
        // It is counted with the others.
        assert_eq!(
            plan(&all, 1, 1),
            DotPlan::Counts(vec![(Level::Needs, 1), (Level::Working, 3)])
        );
    }

    #[test]
    fn an_idle_commander_is_not_stacked() {
        let mut all = agents(&[Level::Recent; 3]);
        all.push(Dot {
            level: Level::Recent,
            commander: true,
        });
        // Two whole places for it and the first idle agent, and half of one for each of the other two.
        let DotPlan::Dots(rows) = plan(&all, 3, 1) else {
            panic!("they fill one row of three places");
        };
        assert!(rows[0][0].commander && !rows[0][0].stacks());
        assert!(rows[0][1..].iter().all(|dot| dot.stacks()));
        assert!(matches!(plan(&all, 2, 1), DotPlan::Counts(_)));
    }

    #[test]
    fn tallies_skip_empty_levels() {
        assert_eq!(
            tallies(&[Level::Recent, Level::Needs, Level::Recent]),
            vec![(Level::Needs, 1), (Level::Recent, 2)]
        );
        assert!(tallies(&[]).is_empty());
    }

    #[test]
    fn shells_are_not_agents() {
        let machine = t::machine(
            "this",
            vec![t::space(
                "s",
                "",
                vec![t::tab(
                    "1",
                    vec![
                        pane(SHELL_AGENT, AgentStatus::Unknown),
                        pane("pi", AgentStatus::Blocked),
                        pane("claude", AgentStatus::Working),
                    ],
                )],
            )],
        );
        assert_eq!(
            dots(&machine, &Unseen::new(), &Commanders::default()),
            agents(&[Level::Needs, Level::Working])
        );
    }

    #[test]
    fn the_commander_is_told_among_the_agents_of_a_machine() {
        let working = |terminal, agent| t::pane("this", terminal, agent, AgentStatus::Working, "");
        let tab = t::tab("1", vec![working("t1", "pi"), working("t2", "dgrm")]);
        let machine = t::machine("this", vec![t::space("s", "", vec![tab])]);
        let told = |commanders: &Commanders| -> Vec<bool> {
            (dots(&machine, &Unseen::new(), commanders).iter())
                .map(|dot| dot.commander)
                .collect()
        };
        assert_eq!(
            told(&Commanders::claiming(&machine, "s", "t2")),
            [false, true]
        );
        // One that nobody claimed is an agent like the others, as in its card.
        assert_eq!(told(&Commanders::default()), [false, false]);
    }
}
