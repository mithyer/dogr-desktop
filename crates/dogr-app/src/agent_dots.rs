//! The agent dots of a machine card: how all the agents of a machine are shown at once.
//!
//! While there are few agents each gets a dot; once there are too many for two rows the card shows one dot with a
//! count for each level ("dot x10, dot x5"). The idea is the one of `AgentDotPlan` of the iOS app
//! (`app-ios/CollieKit/Sources/CollieKit/Models/AgentDotPlan.swift`), written as plain code without a window so it can
//! be tested. Unlike the phone, a row is as long as the card is wide ([`dots_per_row`]): a row is filled first and the
//! next one starts when it is full. The idle dots of a row are stacked: each one covers a quarter of the one before it, so a
//! machine with many idle agents needs little room for them, while every other dot keeps its own place ([`STACK_STEP`]).
//! A commander's dot is a square, and a short line joins it to the dots of the agents it directs (owner, 2026-12-28), in the
//! colour of the lines of an open card. So a commander and its agents stand side by side as one team, which takes the place of
//! its most urgent dot; the idle ones of a team are a stack of their own, joined as one. The square is never part of a stack,
//! where the others would hide its shape. In the counts it is one agent like the others.
//! The view maps a level to a theme colour; shells are not agents and never count.

use dogr_shell::Machine;
use std::cmp::Reverse;

use crate::commander::{self, Commanders};
use crate::unseen::Unseen;
use crate::world_view::{PaneView, WorkspaceView};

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

/// What an agent has to do with a commander.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role<'a> {
    /// Nothing.
    Alone,
    /// It is the commander of the space with this id, which is the dot's shape.
    Leads(&'a str),
    /// The commander of the space with this id directs it.
    Directed(&'a str),
}

impl<'a> Role<'a> {
    /// The id of the commander's space, which names the team; `None` for an agent without one.
    fn team(self) -> Option<&'a str> {
        match self {
            Self::Alone => None,
            Self::Leads(space) | Self::Directed(space) => Some(space),
        }
    }
}

/// One agent among the dots of a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dot<'a> {
    /// How urgent it is, which is the dot's colour.
    pub level: Level,
    /// What it has to do with a commander.
    pub role: Role<'a>,
}

impl Dot<'_> {
    /// The dot of an agent that has nothing to do with a commander.
    ///
    /// # Parameters
    /// - `level`: how urgent it is.
    pub fn agent(level: Level) -> Self {
        Self {
            level,
            role: Role::Alone,
        }
    }

    /// Whether it is the commander of its space.
    pub fn commander(self) -> bool {
        matches!(self.role, Role::Leads(_))
    }

    /// Whether it is one of the idle dots that are stacked.
    // TEST:agent_dots[an_idle_commander_is_not_stacked]
    pub fn stacks(self) -> bool {
        self.level == Level::Recent && !self.commander()
    }
}

/// How a dot is tied to the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not at all: there is a gap.
    Apart,
    /// A line crosses the gap: both are of one commander's team. The first dot of a row has it when its team began in the row
    /// above, and then the line comes in from the left.
    Line,
    /// It lies over the one before it: both are idle and of the same team, or of none.
    Stack,
}

/// A dot at its place in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed<'a> {
    /// The dot.
    pub dot: Dot<'a>,
    /// How it is tied to the one before it.
    pub link: Link,
}

/// What a card draws for its agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DotPlan<'a> {
    /// One dot per agent, in rows from the top: most urgent first, a commander's team in one piece, then row by row.
    Dots(Vec<Vec<Placed<'a>>>),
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
/// - `commanders`: which panes are commanders. Whom one directs is told by the label of the agent's own terminal.
///
/// # Returns
/// One dot per agent, in the order the panes are listed.
///
/// TEST:agent_dots[shells_are_not_agents, the_commander_and_its_agents_are_told_among_those_of_a_machine]
pub fn dots<'a>(machine: &'a Machine, unseen: &Unseen, commanders: &Commanders) -> Vec<Dot<'a>> {
    let mut dots = Vec::new();
    for workspace in &machine.workspaces {
        let space = workspace.space_id();
        let leader = commanders.pane_of(machine, space);
        for pane in workspace.panes() {
            let Some(level) = unseen.level(pane) else {
                continue;
            };
            let role = if leader.as_deref().is_some_and(|key| pane.key_is(key)) {
                Role::Leads(space)
            } else {
                commander::home_of(pane).map_or(Role::Alone, Role::Directed)
            };
            dots.push(Dot { level, role });
        }
    }
    dots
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
/// TEST:agent_dots[a_row_is_filled_before_the_next_one_starts, a_full_plan_turns_into_counts]
pub fn plan<'a>(dots: &[Dot<'a>], per_row: usize, max_rows: usize) -> DotPlan<'a> {
    let per_row = per_row.max(1);
    let rows = rows(&in_order(dots), per_row);
    // Too many agents for the rows: the card shows a count for each level instead.
    if rows.len() > max_rows.max(1) {
        let levels: Vec<Level> = dots.iter().map(|dot| dot.level).collect();
        return DotPlan::Counts(tallies(&levels));
    }
    DotPlan::Dots(rows)
}

/// Puts the dots in the order they are drawn in: most urgent first, so the dots that matter come first when reading from the
/// top left and the idle ones are last. A commander and the agents it directs stay together, the commander first and then its
/// agents by urgency, and stand where the most urgent of them would, before the single dots of that level.
///
/// # Parameters
/// - `dots`: every agent, in any order.
///
/// # Returns
/// The dots in order. An agent whose commander is not among them (it does not run, or has another card) has nothing to be
/// joined to and is a single dot.
///
/// TEST:agent_dots[dots_are_sorted_most_urgent_first, a_commander_stands_with_the_agents_it_directs, agents_without_their_commander_are_single_dots]
fn in_order<'a>(dots: &[Dot<'a>]) -> Vec<Dot<'a>> {
    // The teams as they are listed, each with its most urgent level.
    let mut teams: Vec<(&str, Level)> = dots
        .iter()
        .filter(|dot| dot.commander())
        .filter_map(|dot| dot.role.team().map(|team| (team, dot.level)))
        .collect();
    let mut placed: Vec<(Option<usize>, Dot<'a>)> = Vec::with_capacity(dots.len());
    for &dot in dots {
        let team = (dot.role.team()).and_then(|id| teams.iter().position(|(team, _)| *team == id));
        match team {
            Some(at) => {
                teams[at].1 = teams[at].1.max(dot.level);
                placed.push((team, dot));
            }
            None => placed.push((None, Dot::agent(dot.level))),
        }
    }
    placed.sort_by_key(|(team, dot)| {
        (
            Reverse(team.map_or(dot.level, |at| teams[at].1)),
            // Teams before single dots, and each in one piece.
            team.unwrap_or(usize::MAX),
            !dot.commander(),
            Reverse(dot.level),
        )
    });
    placed.into_iter().map(|(_, dot)| dot).collect()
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
/// idle dot of the same team in the same row is stacked on it and takes half of the room ([`STACK_COST`] of [`SLOT_COST`]);
/// every other dot takes a whole place. An idle commander is not stacked and nothing is stacked on it. The line that joins two
/// dots of a team lies in the gap between them and takes no room.
///
/// # Parameters
/// - `sorted`: the agents in the order of [`in_order`].
/// - `per_row`: how many separate dots a row holds.
///
/// # Returns
/// The rows from the top; empty when there is nothing to show.
///
/// TEST:agent_dots[idle_dots_are_stacked_and_take_less_room, a_stack_starts_again_in_the_next_row, an_idle_commander_is_not_stacked, the_idle_agents_of_a_commander_are_a_stack_of_their_own, a_team_goes_on_in_the_next_row]
fn rows<'a>(sorted: &[Dot<'a>], per_row: usize) -> Vec<Vec<Placed<'a>>> {
    let room = per_row * SLOT_COST;
    let mut rows: Vec<Vec<Placed>> = Vec::new();
    let mut row: Vec<Placed> = Vec::new();
    // The dot before, which may be the last one of the row above.
    let mut before: Option<Dot> = None;
    let mut used = 0;
    for &dot in sorted {
        let team = dot.role.team();
        let same = before.filter(|before| before.role.team() == team);
        // How it is tied when it is not stacked.
        let beside = if same.is_some() && team.is_some() {
            Link::Line
        } else {
            Link::Apart
        };
        let (mut link, mut cost) = if dot.stacks() && same.is_some_and(Dot::stacks) {
            (Link::Stack, STACK_COST)
        } else {
            (beside, SLOT_COST)
        };
        // The dot does not fit: it starts the next row, as the first dot of it (never stacked on the row before).
        if used + cost > room && !row.is_empty() {
            rows.push(std::mem::take(&mut row));
            used = 0;
            (link, cost) = (beside, SLOT_COST);
        }
        row.push(Placed { dot, link });
        used += cost;
        before = Some(dot);
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::{
        Dot, DotPlan, Level, Link, MAX_ROWS, Placed, Role, Unseen, dots, dots_per_row, plan,
        tallies,
    };
    use crate::commander::Commanders;
    use crate::testing as t;
    use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
    use dogr_shell::Pane;

    /// A row of eight dots (what a card of a middle width holds).
    const EIGHT: usize = 8;

    /// Agents at these levels that have nothing to do with a commander.
    fn agents(levels: &[Level]) -> Vec<Dot<'static>> {
        levels.iter().copied().map(Dot::agent).collect()
    }

    /// The commander of a space.
    fn leader(space: &str, level: Level) -> Dot<'_> {
        Dot {
            level,
            role: Role::Leads(space),
        }
    }

    /// Agents at these levels that the commander of a space directs.
    fn directed<'a>(space: &'a str, levels: &[Level]) -> Vec<Dot<'a>> {
        let role = Role::Directed(space);
        (levels.iter()).map(|&level| Dot { level, role }).collect()
    }

    /// The rows of a plan that has room for every dot.
    fn rows_of<'a>(dots: &[Dot<'a>], per_row: usize, max_rows: usize) -> Vec<Vec<Placed<'a>>> {
        match plan(dots, per_row, max_rows) {
            DotPlan::Dots(rows) => rows,
            DotPlan::Counts(counts) => panic!("no room for the dots: {counts:?}"),
        }
    }

    /// A row as a picture: `#` a commander, `o` an idle agent, `!` one that needs the person, `*` any other; `-` before a dot
    /// that a line joins to the one before it, `(` before one that lies over it, and a space before any other.
    fn drawn(row: &[Placed]) -> String {
        row.iter()
            .flat_map(|placed| {
                let link = match placed.link {
                    Link::Apart => ' ',
                    Link::Line => '-',
                    Link::Stack => '(',
                };
                let dot = match placed.dot.level {
                    _ if placed.dot.commander() => '#',
                    Level::Recent => 'o',
                    Level::Needs => '!',
                    Level::Working | Level::Ready => '*',
                };
                [link, dot]
            })
            .collect()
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
        let all = agents(&[Level::Recent, Level::Needs, Level::Working, Level::Ready]);
        let rows = rows_of(&all, EIGHT, MAX_ROWS);
        assert_eq!(rows.len(), 1);
        let levels: Vec<Level> = rows[0].iter().map(|placed| placed.dot.level).collect();
        assert_eq!(levels, Level::ALL);
        assert!(rows[0].iter().all(|placed| placed.link == Link::Apart));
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
        assert!(
            rows[0][..6]
                .iter()
                .all(|placed| placed.dot.level == Level::Working)
        );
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
    fn a_commander_stands_with_the_agents_it_directs() {
        // Two single agents, and a commander with three agents, listed in between.
        let mut all = agents(&[Level::Working, Level::Ready]);
        all.extend(directed("a", &[Level::Recent, Level::Working]));
        all.push(leader("a", Level::Recent));
        all.extend(directed("a", &[Level::Needs]));
        // The team stands where its agent that needs the person would, the commander first and then by urgency.
        assert_eq!(drawn(&rows_of(&all, EIGHT, 1)[0]), " #-!-*-o * *");
        // A single agent of the same level comes after the team, a more urgent one before it.
        let mut calm = directed("a", &[Level::Working]);
        calm.push(leader("a", Level::Recent));
        calm.extend(agents(&[Level::Working, Level::Needs]));
        assert_eq!(drawn(&rows_of(&calm, EIGHT, 1)[0]), " ! #-* *");
        // It is counted with the others.
        assert_eq!(
            plan(&calm, 1, 1),
            DotPlan::Counts(vec![
                (Level::Needs, 1),
                (Level::Working, 2),
                (Level::Recent, 1)
            ])
        );
    }

    #[test]
    fn two_commanders_have_a_team_each() {
        let mut all = vec![leader("a", Level::Working), leader("b", Level::Working)];
        all.extend(directed("b", &[Level::Working]));
        all.extend(directed("a", &[Level::Working, Level::Working]));
        assert_eq!(drawn(&rows_of(&all, EIGHT, 1)[0]), " #-*-* #-*");
    }

    #[test]
    fn agents_without_their_commander_are_single_dots() {
        // It does not run, or it has another card: nothing to join them to.
        let mut all = directed("a", &[Level::Recent, Level::Working]);
        all.extend(agents(&[Level::Recent]));
        all.push(leader("b", Level::Working));
        assert_eq!(drawn(&rows_of(&all, EIGHT, 1)[0]), " # * o(o");
    }

    #[test]
    fn an_idle_commander_is_not_stacked() {
        let mut all = agents(&[Level::Recent; 3]);
        all.push(leader("a", Level::Recent));
        // Two whole places for it and the first idle agent, and half of one for each of the other two.
        assert_eq!(drawn(&rows_of(&all, 3, 1)[0]), " # o(o(o");
        assert!(matches!(plan(&all, 2, 1), DotPlan::Counts(_)));
    }

    #[test]
    fn the_idle_agents_of_a_commander_are_a_stack_of_their_own() {
        let mut all = agents(&[Level::Recent; 2]);
        all.extend(directed("a", &[Level::Recent; 3]));
        all.push(leader("a", Level::Recent));
        // One line leads to the stack, and the person's own idle agents do not lie over it.
        assert_eq!(drawn(&rows_of(&all, EIGHT, 1)[0]), " #-o(o(o o(o");
        // The second stack begins with a whole place: 2 + 2 + 1 + 1 + 2 + 1 halves.
        assert!(matches!(plan(&all, 4, 1), DotPlan::Counts(_)));
        assert!(matches!(plan(&all, 5, 1), DotPlan::Dots(_)));
    }

    #[test]
    fn a_team_goes_on_in_the_next_row() {
        let drawn_rows = |dots: &[Dot], per_row| -> Vec<String> {
            (rows_of(dots, per_row, MAX_ROWS).iter())
                .map(|row| drawn(row))
                .collect()
        };
        let mut all = directed("a", &[Level::Working; 4]);
        all.push(leader("a", Level::Working));
        assert_eq!(drawn_rows(&all, 3), [" #-*-*", "-*-*"]);
        // A stack begins anew there, and is still joined.
        let mut idle = directed("a", &[Level::Recent; 5]);
        idle.push(leader("a", Level::Recent));
        assert_eq!(drawn_rows(&idle, 3), [" #-o(o(o", "-o(o"]);
        // A single dot is not joined to the team in the row above.
        let mut single = directed("a", &[Level::Working; 2]);
        single.push(leader("a", Level::Working));
        single.extend(agents(&[Level::Working]));
        assert_eq!(drawn_rows(&single, 3), [" #-*-*", " *"]);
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
    fn the_commander_and_its_agents_are_told_among_those_of_a_machine() {
        let working = |terminal, agent| t::pane("this", terminal, agent, AgentStatus::Working, "");
        // The last one works in a worktree, which is a space of its own.
        let mut agent = working("t3", "pi");
        (agent.labels).insert("dogr.commander".to_owned(), "s".to_owned());
        let tab = t::tab("1", vec![working("t1", "pi"), working("t2", "dgrm")]);
        let spaces = vec![
            t::space("s", "", vec![tab]),
            t::space("s.w", "", vec![t::tab("2", vec![agent])]),
        ];
        let machine = t::machine("this", spaces);
        let told = |commanders: &Commanders| -> Vec<Role> {
            (dots(&machine, &Unseen::new(), commanders).iter())
                .map(|dot| dot.role)
                .collect()
        };
        assert_eq!(
            told(&Commanders::claiming(&machine, "s", "t2")),
            [Role::Alone, Role::Leads("s"), Role::Directed("s")]
        );
        // One that nobody claimed is an agent like the others, as in its card.
        assert_eq!(
            told(&Commanders::default()),
            [Role::Alone, Role::Alone, Role::Directed("s")]
        );
    }
}
