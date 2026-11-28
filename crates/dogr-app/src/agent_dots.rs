//! The agent dots of a machine card: how all the agents of a machine are shown at once.
//!
//! While there are few agents each gets a dot; once there are too many for two tidy rows the card shows one dot with a
//! count for each level ("dot x10, dot x5"). This is the same arrangement as `AgentDotPlan` of the iOS app
//! (`app-ios/CollieKit/Sources/CollieKit/Models/AgentDotPlan.swift`), written as plain code without a window so it can
//! be tested. The view maps a level to a theme colour; shells are not agents and never count.

use dogr_hc::world::{AgentStatus, MachineWorld, SHELL_AGENT};

/// The most dots in one row. Eight dots with their gaps are about as wide as a short label, so a row never pushes the
/// rest of the card around.
pub const DOTS_PER_ROW: usize = 8;

/// The most rows of dots on a card.
pub const MAX_ROWS: usize = 2;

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
    /// The level of a program's status.
    ///
    /// # Parameters
    /// - `status`: what the program says it is doing.
    ///
    /// # Returns
    /// The level the dot of that program has.
    pub fn of(status: AgentStatus) -> Level {
        match status {
            AgentStatus::Blocked => Level::Needs,
            AgentStatus::Done => Level::Ready,
            AgentStatus::Working => Level::Working,
            AgentStatus::Idle | AgentStatus::Unknown => Level::Recent,
        }
    }

    /// Every level, most urgent first (the order of the counts).
    pub const ALL: [Level; 4] = [Level::Needs, Level::Ready, Level::Working, Level::Recent];
}

/// What a card draws for its agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DotPlan {
    /// One dot per agent, in rows from the top: most urgent first, then row by row.
    Dots(Vec<Vec<Level>>),
    /// One entry per level that has agents, most urgent first: the level and how many agents are at it.
    Counts(Vec<(Level, usize)>),
}

/// The level of every agent of a machine. Terminals that run a plain shell are not agents.
///
/// # Parameters
/// - `machine`: the machine.
///
/// # Returns
/// One level per agent, in the order the panes are listed.
///
/// TEST:agent_dots[shells_are_not_agents]
pub fn levels(machine: &MachineWorld) -> Vec<Level> {
    machine
        .spaces
        .iter()
        .flat_map(|s| s.panes())
        .filter(|p| p.agent != SHELL_AGENT)
        .map(|p| Level::of(p.status))
        .collect()
}

/// Plans the dots for these levels.
///
/// # Parameters
/// - `levels`: the level of every agent, in any order.
/// - `per_row`: the most dots in one row (at least one).
/// - `max_rows`: the most rows (at least one). With more agents than `per_row * max_rows` the plan is one count per
///   level.
///
/// # Returns
/// The dots, or the counts when there are too many agents.
///
/// TEST:agent_dots[nine_dots_are_five_and_four, a_full_plan_turns_into_counts]
pub fn plan(levels: &[Level], per_row: usize, max_rows: usize) -> DotPlan {
    let per_row = per_row.max(1);
    // Most urgent first, so the dots that matter come first when reading from the top left.
    let mut sorted = levels.to_vec();
    sorted.sort_by(|a, b| b.cmp(a));
    if sorted.len() > per_row * max_rows.max(1) {
        return DotPlan::Counts(tallies(&sorted));
    }
    DotPlan::Dots(rows(&sorted, per_row))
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

/// Splits dots into the fewest rows that fit, with the rows as even as possible (nine dots are 5 and 4, not 8 and 1).
///
/// # Parameters
/// - `sorted`: the levels, most urgent first. At most as many as fit the rows.
/// - `per_row`: the most dots in one row.
///
/// # Returns
/// The rows from the top; empty when there is nothing to show.
fn rows(sorted: &[Level], per_row: usize) -> Vec<Vec<Level>> {
    if sorted.is_empty() {
        return Vec::new();
    }
    let row_count = sorted.len().div_ceil(per_row);
    let even = sorted.len().div_ceil(row_count);
    sorted.chunks(even).map(<[Level]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use super::{DOTS_PER_ROW, DotPlan, Level, MAX_ROWS, levels, plan, tallies};
    use dogr_hc::world::{AgentStatus, MachineWorld, Pane, SHELL_AGENT, Space, Tab};

    /// A pane that runs `agent` with this status.
    fn pane(agent: &'static str, status: AgentStatus) -> Pane {
        Pane {
            address: "t1".into(),
            agent,
            status,
            failed: false,
            cwd: String::new(),
            name: String::new(),
            title: String::new(),
            command: String::new(),
        }
    }

    #[test]
    fn nothing_to_show_is_no_rows() {
        assert_eq!(plan(&[], DOTS_PER_ROW, MAX_ROWS), DotPlan::Dots(Vec::new()));
    }

    #[test]
    fn dots_are_sorted_most_urgent_first() {
        let got = plan(
            &[Level::Recent, Level::Needs, Level::Working, Level::Ready],
            DOTS_PER_ROW,
            MAX_ROWS,
        );
        assert_eq!(
            got,
            DotPlan::Dots(vec![vec![
                Level::Needs,
                Level::Ready,
                Level::Working,
                Level::Recent
            ]])
        );
    }

    #[test]
    fn nine_dots_are_five_and_four() {
        let DotPlan::Dots(rows) = plan(&[Level::Working; 9], DOTS_PER_ROW, MAX_ROWS) else {
            panic!("nine agents still get a dot each");
        };
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), vec![5, 4]);
    }

    #[test]
    fn sixteen_dots_fill_two_rows_of_eight() {
        let DotPlan::Dots(rows) = plan(&[Level::Ready; 16], DOTS_PER_ROW, MAX_ROWS) else {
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
            plan(&all, DOTS_PER_ROW, MAX_ROWS),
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
        assert!(matches!(plan(&[Level::Working; 8], 8, 1), DotPlan::Dots(_)));
        assert!(matches!(
            plan(&[Level::Working; 9], 8, 1),
            DotPlan::Counts(_)
        ));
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
    fn every_status_has_a_level() {
        assert_eq!(Level::of(AgentStatus::Blocked), Level::Needs);
        assert_eq!(Level::of(AgentStatus::Done), Level::Ready);
        assert_eq!(Level::of(AgentStatus::Working), Level::Working);
        assert_eq!(Level::of(AgentStatus::Idle), Level::Recent);
        assert_eq!(Level::of(AgentStatus::Unknown), Level::Recent);
    }

    #[test]
    fn shells_are_not_agents() {
        let machine = MachineWorld {
            name: None,
            display: "here".into(),
            info: None,
            spaces: vec![Space {
                id: "s".into(),
                label: "s".into(),
                named: false,
                folder: String::new(),
                tabs: vec![Tab {
                    id: "1".into(),
                    label: "1".into(),
                    named: false,
                    panes: vec![
                        pane(SHELL_AGENT, AgentStatus::Unknown),
                        pane("pi", AgentStatus::Blocked),
                        pane("claude", AgentStatus::Working),
                    ],
                }],
            }],
        };
        assert_eq!(levels(&machine), vec![Level::Needs, Level::Working]);
    }
}
