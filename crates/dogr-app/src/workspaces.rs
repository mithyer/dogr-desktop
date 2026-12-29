//! The workspace area as plain data: what the cards, tab groups and pane rows say, in which order, before any drawing.
//!
//! This follows the iOS app's models (`SpaceLook.swift`, `SpaceChildren.swift`, `SpaceOrder.swift`, `Overview.swift`,
//! `AgentRowText.swift`, `AgentProgram.swift`) written as code without a window, so every rule can be tested: the
//! nesting of linked worktrees under their main checkout, the git line of a card, the title of a pane row, the age
//! text, the urgency list with its held order, the most urgent pane of a card and the dots of a folded card.
//! "Workspace" is the iOS word for a space.

use std::collections::{HashMap, HashSet};

use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
use dogr_hc::git::{GitFacts, askable};
use dogr_hc::programs::{self, Program};
use dogr_shell::{Machine, Pane, Tab, Workspace};

use crate::agent_dots::{Dot, Level, Role};
use crate::commander::{self, Commanders};
use crate::groups;
use crate::i18n::t;
use crate::model::machine_key;
use crate::store::{Store, WorktreeMemory};
use crate::unseen::Unseen;
use crate::world_view::{PaneView, TabView, WorkspaceView};

/// What stands where a pane's folder has no git branch.
pub const NO_BRANCH: &str = "~";

/// The key of a tab in the order of a card's children (tab groups and worktrees share one order).
///
/// # Parameters
/// - `id`: the tab id.
pub fn tab_key(id: &str) -> String {
    format!("tab:{id}")
}

/// The key of a worktree in the order of its main checkout's children.
///
/// # Parameters
/// - `id`: the space id of the worktree.
pub fn worktree_key(id: &str) -> String {
    format!("worktree:{id}")
}

/// One pane as a row of a card.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneRow {
    /// The pane's key (its machine and the core's address of the terminal, see [`crate::identity::pane_key`]).
    pub key: String,
    /// The agent that runs in it, or [`SHELL_AGENT`].
    pub agent: &'static str,
    /// The program whose picture the row shows (the agent's own, a known program a shell runs, or a generic one).
    pub program: &'static Program,
    /// The status the row is drawn with (a finished turn that was seen rests as idle).
    pub status: AgentStatus,
    /// How urgent it is; `None` for a plain shell.
    pub level: Option<Level>,
    /// The turn stopped on an error, not on a question.
    pub failed: bool,
    /// The first line: the person's name for it, else its title or its folder.
    pub title: String,
    /// The second line: the git branch of its folder, `detached`, or `~`.
    pub branch: String,
    /// How long ago it last changed, in herdr-app's short form (`<1m`, `4m`, `2h`, `3d`); `None` when the core did not say
    /// or when the pane runs no agent (a plain shell shows no time, as in herdr-app and the iOS app).
    pub age: Option<String>,
    /// When it last changed (ms since the epoch), 0 when unknown; the urgency list sorts resting agents by it.
    pub since_ms: u64,
    /// The folder it is in (as the core says), used for the git facts.
    pub folder: String,
    /// Whether it is the commander of its space, also while that is only starting ([`commander_pane`]).
    pub commander: bool,
    /// The space of the commander that directs it, when a commander started it. That is another space than the pane's own
    /// for an agent in a worktree.
    pub directed_by: Option<String>,
}

/// The panes of one tab, between two tab dividers.
#[derive(Clone, Debug, PartialEq)]
pub struct TabGroup {
    /// The tab id.
    pub id: String,
    /// The tab's name, or its place number.
    pub label: String,
    /// Whether `label` is a name somebody gave.
    pub named: bool,
    /// Its rows in the core's order.
    pub rows: Vec<PaneRow>,
}

/// One thing inside a card: a tab group or a linked worktree.
#[derive(Clone, Debug, PartialEq)]
pub enum Child {
    /// The panes of a tab.
    Tab(TabGroup),
    /// A linked worktree of the card's repository, drawn as a box inside the card.
    Worktree(Box<Card>),
}

impl Child {
    /// The key of this child in the saved order of its card.
    pub fn key(&self) -> String {
        match self {
            Child::Tab(tab) => tab_key(&tab.id),
            Child::Worktree(card) => worktree_key(&card.id),
        }
    }

    /// Every pane row of the child (a worktree's own rows included), in order.
    fn rows(&self) -> Vec<&PaneRow> {
        match self {
            Child::Tab(tab) => tab.rows.iter().collect(),
            Child::Worktree(card) => card.rows(),
        }
    }

    /// Whether the child is the tab group that holds a pane.
    ///
    /// # Parameters
    /// - `pane`: the pane's key.
    fn has_row(&self, pane: &str) -> bool {
        matches!(self, Child::Tab(tab) if tab.rows.iter().any(|row| row.key == pane))
    }
}

/// Whose lines a card shows. Without a commander its line leads to what is chosen. With one the lines say who directs whom
/// and stay as they are whatever is chosen; the choice is told by the ground of its row alone (owner, 2026-12-26). See
/// [`crate::card_lines`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Lead {
    /// No commander: the line leads to what is chosen.
    #[default]
    Nobody,
    /// The commander of the space, or its program on the way: the first row of the card.
    Here,
    /// The space's commander is not running: its empty box stands above the rows.
    Stopped,
    /// A worktree's card that the commander of the card around it works in.
    Around {
        /// The id of the commander's space.
        home: String,
        /// Whether that commander is not running.
        stopped: bool,
    },
    /// A worktree's card inside a card with a commander that has nothing to do with it.
    Beside,
}

/// One space as a card.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// The space id.
    pub id: String,
    /// The title: the person's name for it, else the core's.
    pub title: String,
    /// The letter in the colour square.
    pub initial: String,
    /// The colour slot (0 to 5) of the space, see `COLOUR_TOKENS`.
    pub slot: usize,
    /// The small line beside the title (repository and branch), only when it says something new.
    pub git_line: Option<String>,
    /// The branch the space's folder is on, in full and always (`main` too; `detached` for a detached head): what the
    /// chosen card of the first level shows under its title. `None` when git says nothing about the folder.
    pub git_branch: Option<String>,
    /// The folder the space lives in, or empty.
    pub folder: String,
    /// Whether this card is a linked worktree drawn inside the card of its main checkout.
    pub nested: bool,
    /// Whether the space's folder is a linked worktree (made by `git worktree add`), drawn inside its main checkout's card
    /// or, when that checkout is not open, as a first-level card. Such a card shows no subtitle (see `card_view`).
    // TEST:workspaces[a_worktree_hangs_inside_its_main_checkout, a_worktree_card_stays_a_worktree_card_without_its_main_checkout]
    pub is_worktree: bool,
    /// Whether this card is a linked worktree whose folder was deleted outside Dogr (git's answer is gone, the machine
    /// says the folder does not exist, and Dogr remembers it was a worktree). The card keeps its place, is drawn grey and
    /// a click on its header asks what to do instead of choosing it (see `ui/missing_area.rs`).
    // TEST:workspaces[a_deleted_worktree_keeps_its_place_and_is_marked_missing]
    pub missing: bool,
    /// The key of the pane that was chosen last among this card's panes (a worktree's panes included), as the store
    /// keeps it; it may name a pane that is gone, so read it through [`Card::remembered`].
    pub last_pane: Option<String>,
    /// Whose lines the card shows.
    pub lead: Lead,
    /// The tab groups and worktrees, in the saved order; the commander's tab group is always the first.
    pub children: Vec<Child>,
}

/// The name under which the pointer's presence on a card is kept (see `DogrApp::hovered`). Ids repeat between machines, so
/// the machine is part of it.
///
/// # Parameters
/// - `machine`: the machine's key.
/// - `card`: the card's space id.
// TEST:workspaces[hover_names_tell_cards_and_rows_apart]
pub fn card_hover_key(machine: &str, card: &str) -> String {
    format!("card:{machine}:{card}")
}

/// The name under which the pointer's presence on a pane row is kept (see `DogrApp::hovered`).
///
/// # Parameters
/// - `key`: the pane's key.
// TEST:workspaces[hover_names_tell_cards_and_rows_apart]
pub fn row_hover_key(key: &str) -> String {
    format!("row:{key}")
}

/// The rank of the bar of a pane row: the most exact thing the pointer can be on.
pub const BAR_ROW: u8 = 0;

/// The rank of the bar of a worktree's card.
pub const BAR_WORKTREE: u8 = 1;

/// The rank of the bar of a first-level card.
pub const BAR_CARD: u8 = 2;

/// What the branch bar says while the pointer is on a card or a pane row of the compact tree (owner, 2026-12-07): a bubble
/// at the right of the thing, over the terminal area, with the branch picture, the branch and, for a row, how long the
/// status has lasted. Nothing in the list grows under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bar {
    /// How exact the thing is (`BAR_ROW`, `BAR_WORKTREE`, `BAR_CARD`): when the pointer is on a row it is also on its card,
    /// and the lowest rank wins.
    pub rank: u8,
    /// The name of the place the bubble points at (see `DogrApp::track`).
    pub anchor: String,
    /// The branch, `None` when the folder has none.
    pub branch: Option<String>,
    /// How long the status has lasted (`5m`); `None` for a card and for a pane that is no agent.
    pub age: Option<String>,
}

impl Bar {
    /// Makes the bar of a thing under the pointer.
    ///
    /// # Parameters
    /// - `rank`: `BAR_ROW`, `BAR_WORKTREE` or `BAR_CARD`.
    /// - `anchor`: the name of the place the bubble points at.
    /// - `branch`: the branch as the thing has it (`NO_BRANCH` and a blank text mean none).
    /// - `age`: the age text of a row, if it has one.
    ///
    /// # Returns
    /// The bar; `None` when there is neither a branch nor an age to say.
    // TEST:workspaces[a_bar_needs_a_branch_or_an_age, the_most_exact_bar_wins]
    pub fn new(rank: u8, anchor: String, branch: &str, age: Option<String>) -> Option<Bar> {
        let branch = Some(branch.trim())
            .filter(|b| !b.is_empty() && *b != NO_BRANCH)
            .map(str::to_owned);
        if branch.is_none() && age.is_none() {
            return None;
        }
        Some(Bar {
            rank,
            anchor,
            branch,
            age,
        })
    }

    /// Whether this bar should replace the one that is already chosen.
    ///
    /// # Parameters
    /// - `chosen`: the bar chosen so far, if any.
    ///
    /// # Returns
    /// `true` when there is none yet or when this one is more exact (a lower rank); an equal rank keeps the first.
    // TEST:workspaces[the_most_exact_bar_wins]
    pub fn replaces(&self, chosen: Option<&Bar>) -> bool {
        chosen.is_none_or(|c| self.rank < c.rank)
    }
}

impl Card {
    /// Every pane row of the card, its worktrees' rows included, in the order they are drawn.
    pub fn rows(&self) -> Vec<&PaneRow> {
        self.children.iter().flat_map(Child::rows).collect()
    }

    /// The pane that was chosen last among the card's panes, when it is still among the rows shown.
    ///
    /// # Returns
    /// The row, or `None` when none was chosen yet, the pane is gone, or a filter hides it.
    // TEST:workspaces[a_card_goes_back_to_the_pane_chosen_last]
    pub fn remembered(&self) -> Option<&PaneRow> {
        let last = self.last_pane.as_deref()?;
        self.rows().into_iter().find(|r| r.key == last)
    }

    /// The pane to choose when the card is clicked: the one chosen last, else the most urgent one.
    ///
    /// # Returns
    /// The row, or `None` when the card has no pane.
    // TEST:workspaces[a_card_goes_back_to_the_pane_chosen_last]
    pub fn target(&self) -> Option<&PaneRow> {
        self.remembered().or_else(|| self.most_urgent())
    }

    /// Where the connector line of the open card ends: the child that holds the chosen pane, or the worktree card that is
    /// the chosen space. See `ui/tree_area.rs`.
    ///
    /// # Parameters
    /// - `pane`: the key of the chosen pane.
    /// - `space`: the id of the chosen space, `None` when it belongs to another machine than the card's.
    ///
    /// # Returns
    /// `(child, row)`: the index among the card's children and, for a tab group, the number of the chosen row in it,
    /// counted **from 1** (1 for a worktree card). Row 0 of a child stands for what is drawn above it (the divider, and
    /// for the first child the branch line), so that comparing positions as tuples tells which items the line passes:
    /// those before the returned one. `None` when nothing inside the card is chosen: no line is drawn.
    // TEST:workspaces[the_line_of_a_card_ends_at_what_is_chosen_in_it]
    pub fn line_end(&self, pane: Option<&str>, space: Option<&str>) -> Option<(usize, usize)> {
        self.children
            .iter()
            .enumerate()
            .find_map(|(i, child)| match child {
                Child::Tab(group) => group
                    .rows
                    .iter()
                    .position(|r| Some(r.key.as_str()) == pane)
                    .map(|j| (i, j + 1)),
                Child::Worktree(kid) => (Some(kid.id.as_str()) == space).then_some((i, 1)),
            })
    }

    /// The most urgent level among the card's agents, or `None` when it has none.
    // TEST:workspaces[a_card_takes_the_worst_level_of_its_panes]
    pub fn level(&self) -> Option<Level> {
        self.rows().iter().filter_map(|r| r.level).max()
    }

    /// The card's agents (worktrees included): the dots of a folded card.
    // TEST:workspaces[the_commander_is_the_first_of_its_card, a_worktree_knows_the_commander_around_it]
    pub fn fold_dots(&self) -> Vec<Dot<'_>> {
        let mut dots = Vec::new();
        for child in &self.children {
            match child {
                Child::Tab(group) => dots.extend(group.rows.iter().filter_map(|row| {
                    let role = if row.commander {
                        // The commander's row is in the card of its own space.
                        Role::Leads(&self.id)
                    } else {
                        (row.directed_by.as_deref()).map_or(Role::Alone, Role::Directed)
                    };
                    row.level.map(|level| Dot { level, role })
                })),
                Child::Worktree(kid) => dots.extend(kid.fold_dots()),
            }
        }
        dots
    }

    /// The pane to choose when the card is chosen: the most urgent child decides, the first of equals wins, and inside the
    /// child the first pane with the highest rank. A plain shell ranks below every agent.
    ///
    /// # Returns
    /// The row, or `None` when the card has no pane.
    // TEST:workspaces[a_chosen_card_takes_its_most_urgent_child]
    pub fn most_urgent(&self) -> Option<&PaneRow> {
        let mut best: Option<(i32, Vec<&PaneRow>)> = None;
        for child in &self.children {
            let rows = child.rows();
            let Some(rank) = rows.iter().map(|r| rank(r)).max() else {
                continue;
            };
            // Strictly greater: the first of equally urgent children stays the winner.
            if best.as_ref().is_none_or(|(top, _)| rank > *top) {
                best = Some((rank, rows));
            }
        }
        let (top, rows) = best?;
        rows.into_iter().find(|r| rank(r) == top)
    }
}

/// The ids of the cards that hold a pane: its own card, and the card a worktree hangs in when the pane is a worktree's
/// (a worktree's panes count for both).
///
/// # Parameters
/// - `cards`: the first-level cards of a machine (see [`build`]).
/// - `key`: the pane's key.
///
/// # Returns
/// The ids, the first-level card first; empty when no card holds the pane.
// TEST:workspaces[a_pane_belongs_to_its_card_and_to_the_card_its_worktree_hangs_in]
pub fn cards_holding(cards: &[Card], key: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for card in cards {
        if card.rows().iter().any(|r| r.key == key) {
            ids.push(card.id.clone());
            for child in &card.children {
                if let Child::Worktree(kid) = child {
                    ids.extend(cards_holding(std::slice::from_ref(&**kid), key));
                }
            }
        }
    }
    ids
}

/// The rank of a row for choosing: a plain shell is below every agent.
fn rank(row: &PaneRow) -> i32 {
    row.level.map_or(-1, |l| l as i32)
}

/// What the builder needs to know besides the machine.
pub struct Inputs<'a> {
    /// The machine whose spaces are listed.
    pub machine: &'a Machine,
    /// Dogr's own names, colours and order.
    pub store: &'a Store,
    /// Which finished turns nobody has seen.
    pub unseen: &'a Unseen,
    /// Which pane is the commander of which space.
    pub commanders: &'a Commanders,
    /// What git says about a folder (the answer is cloned; `None` when unknown or not a repository).
    pub git: &'a dyn Fn(&str) -> Option<GitFacts>,
    /// Whether the machine said, for a space id, that the folder of the worktree it was last seen in does not exist (see
    /// `DogrApp::gone`). Only a space with no answer from git and a remembered worktree ([`Store::worktree_memory`])
    /// is drawn as a missing worktree; a failed call or an unknown answer is `false`.
    pub gone: &'a dyn Fn(&str) -> bool,
    /// The current time, milliseconds since the epoch (for the age text).
    pub now_ms: u64,
    /// Show only the panes that need a person (the filter switch).
    pub only_needs: bool,
}

/// What Dogr keeps of a git answer about a linked worktree.
///
/// # Parameters
/// - `facts`: git's answer for a space's folder.
///
/// # Returns
/// The memory to keep when the folder is a linked worktree; `None` for a main checkout.
// TEST:workspaces[a_worktree_memory_gives_back_the_facts_it_was_made_from]
pub fn worktree_memory_of(facts: &GitFacts) -> Option<WorktreeMemory> {
    facts.is_worktree().then(|| WorktreeMemory {
        top: facts.top.clone(),
        git_dir: facts.git_dir.clone(),
        common_dir: facts.common_dir.clone(),
        branch: facts.branch.clone(),
        detached: facts.detached,
    })
}

/// The facts a worktree had when it was last seen, to draw its card where it hung while its folder is gone.
///
/// # Parameters
/// - `memory`: what was kept ([`Store::worktree_memory`]).
// TEST:workspaces[a_worktree_memory_gives_back_the_facts_it_was_made_from]
pub fn remembered_facts(memory: &WorktreeMemory) -> GitFacts {
    GitFacts {
        folder: memory.top.clone(),
        top: memory.top.clone(),
        branch: memory.branch.clone(),
        detached: memory.detached,
        git_dir: memory.git_dir.clone(),
        common_dir: memory.common_dir.clone(),
    }
}

/// The folder a space lives in, for git: the folder it was made in, else the folder of its first pane.
///
/// # Parameters
/// - `space`: the space.
///
/// # Returns
/// The folder; empty when there is none that git could be asked about.
pub fn space_folder(space: &Workspace) -> String {
    folder_or_pane(space.folder_text(), space)
}

/// The folder a space lives in when its own folder is `own`: `own` if git may be asked about it, else the folder of the
/// space's first pane. The page that changes a folder uses it to show the folder the core's own value gives.
///
/// # Parameters
/// - `own`: the folder the space was made in (the core's, or the person's).
/// - `space`: the space (its panes give the fallback).
///
/// # Returns
/// The folder; empty when there is none that git could be asked about.
// TEST:workspaces::tests[a_folder_that_git_cannot_be_asked_about_falls_back_to_the_first_pane]
pub fn folder_or_pane(own: &str, space: &Workspace) -> String {
    if askable(own) {
        return own.to_owned();
    }
    space
        .panes()
        .map(|p| p.facts().cwd)
        .find(|c| askable(c))
        .unwrap_or_default()
        .to_owned()
}

/// Every folder git may be asked about on a machine: the spaces' folders and the panes' folders, once each.
///
/// # Parameters
/// - `machine`: the machine.
pub fn folders_on_screen(machine: &Machine) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for space in &machine.workspaces {
        let folders = std::iter::once(space_folder(space))
            .chain(space.panes().map(|p| p.facts().cwd.to_owned()))
            .filter(|f| askable(f));
        for folder in folders {
            if seen.insert(folder.clone()) {
                out.push(folder);
            }
        }
    }
    out
}

/// How long ago, in herdr-app's short form (its agents list, `duration` in `defaults/mods/agents/main.js`; the iOS app
/// writes the same, `AgentTitle.duration`): whole minutes, `<1m` under a minute, then hours, then days.
///
/// # Parameters
/// - `now_ms`: the current time, ms since the epoch.
/// - `since_ms`: when it happened; a time in the future counts as just now.
///
/// # Returns
/// `<1m`, `4m`, `2h` or `3d`; `None` when there is no time (`since_ms` is 0).
// TEST:workspaces[ages_use_the_short_form]
pub fn age_text(now_ms: u64, since_ms: u64) -> Option<String> {
    if since_ms == 0 {
        return None;
    }
    let minutes = now_ms.saturating_sub(since_ms) / 60_000;
    Some(match minutes {
        0 => "<1m".to_owned(),
        1..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    })
}

/// How long ago, with seconds: the pane details page keeps them (the rows use [`age_text`]).
///
/// # Parameters
/// - `now_ms`: the current time, ms since the epoch.
/// - `since_ms`: when it happened; a time in the future counts as just now.
///
/// # Returns
/// `12s`, `4m`, `2h` or `3d`; `None` when there is no time (`since_ms` is 0).
// TEST:workspaces[exact_ages_keep_the_seconds]
pub fn exact_age_text(now_ms: u64, since_ms: u64) -> Option<String> {
    if since_ms == 0 {
        return None;
    }
    let seconds = now_ms.saturating_sub(since_ms) / 1000;
    Some(match seconds {
        0..=59 => format!("{seconds}s"),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86399 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    })
}

/// The last part of a folder path.
///
/// # Parameters
/// - `path`: the folder, such as `/Users/user/code/herdr`.
///
/// # Returns
/// `herdr`; `/` for the root; `~` for home; empty for an empty path.
// TEST:workspaces[folder_tails]
pub fn folder_tail(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().all(|c| c == '/') {
        return "/".into();
    }
    trimmed
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// Whether a tab's name is only its place (empty, all digits, or `Tab #N`).
fn is_unnamed_tab(label: &str) -> bool {
    let text = label.trim();
    if text.is_empty() || text.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    text.strip_prefix("Tab #")
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// A title without the marks a program puts in front (spinners, bullets): everything before the first letter or digit.
fn clean_title(title: &str) -> String {
    title
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim()
        .to_owned()
}

/// A title without a leading program mark: `X - rest` where `X` is one character, the program's name or its key.
///
/// # Parameters
/// - `title`: the cleaned title.
/// - `name`: the program's name from [`program_name`].
/// - `key`: the pane's agent key.
fn without_program_mark(title: &str, name: &str, key: &str) -> String {
    // A dash that stands alone between spaces, or at the end.
    let bytes: Vec<(usize, char)> = title.char_indices().collect();
    for (n, (at, c)) in bytes.iter().enumerate() {
        if !matches!(c, '-' | '–' | '—') || n == 0 {
            continue;
        }
        let before = bytes[n - 1].1;
        let after = bytes.get(n + 1).map(|(_, c)| *c);
        if before.is_whitespace() && after.is_none_or(char::is_whitespace) {
            let head = title[..*at].trim();
            let mark = head.chars().count() == 1 || is_program_word(head, name, key);
            if !mark {
                return title.to_owned();
            }
            return title[at + c.len_utf8()..].trim().to_owned();
        }
    }
    title.to_owned()
}

/// Whether a title is a folder or a shell prompt (starts with `~` or `/`, a Windows path, or contains `@`).
fn looks_like_path_or_prompt(title: &str) -> bool {
    if title.starts_with('~') || title.starts_with('/') {
        return true;
    }
    let letters: Vec<char> = title.chars().collect();
    if letters.len() >= 3 && letters[0].is_alphabetic() && letters[1] == ':' && letters[2] == '\\' {
        return true;
    }
    title.contains('@')
}

/// The name a program goes by on screen: its name in the program table (`Claude Code`), or the agent's own key for
/// an agent the table does not know.
///
/// # Parameters
/// - `agent`: the agent key of a pane.
// TEST:workspaces[a_program_name_in_a_title_tells_nothing]
fn program_name(agent: &str) -> &str {
    programs::program_for(agent).map_or(agent, |program| program.name)
}

/// Whether a word is the program's name or its key, in any case (a title or a tab called that tells nothing new).
///
/// # Parameters
/// - `word`: the text to look at.
/// - `name`: the program's name from [`program_name`].
/// - `key`: the pane's agent key.
fn is_program_word(word: &str, name: &str, key: &str) -> bool {
    word.eq_ignore_ascii_case(name) || word.eq_ignore_ascii_case(key)
}

/// The title of an agent's row by herdr-app's rule: a name given to the pane; else the title the program wrote when it
/// says something and the tab has no name of its own; else the tab's name; and nothing when only the program's own name
/// is left (the row's picture says that).
///
/// # Parameters
/// - `pane`: the agent's pane.
/// - `tab`: the tab it is in.
///
/// # Returns
/// The title, or `None` when nothing but the program's name is left.
// TEST:workspaces[agent_titles_follow_herdr_app, a_title_that_tells_nothing_is_not_used]
pub fn agent_title(pane: &Pane, tab: &Tab) -> Option<String> {
    let facts = pane.facts();
    let label = facts.name.trim();
    if !label.is_empty() {
        return Some(label.to_owned());
    }
    let program = program_name(facts.agent);
    let live = without_program_mark(&clean_title(facts.title), program, facts.agent);
    let raw = facts.title.trim();
    // The path test looks at the title as the terminal wrote it: cleaning strips a leading `~` or `/` first.
    let telling = !live.is_empty()
        && !is_program_word(&live, program, facts.agent)
        && !looks_like_path_or_prompt(raw)
        && !looks_like_path_or_prompt(&live);
    let tab_name = if tab.named() { tab.label.trim() } else { "" };
    let unnamed = is_unnamed_tab(tab_name);
    if telling && (unnamed || is_program_word(tab_name, program, facts.agent)) {
        return Some(live);
    }
    // A tab called after the program adds nothing to the picture either.
    if unnamed || is_program_word(tab_name, program, facts.agent) {
        return None;
    }
    Some(tab_name.to_owned())
}

/// The first line of a pane's row.
///
/// # Parameters
/// - `pane`: the pane.
/// - `tab`: the tab it is in.
/// - `alias`: the name the person gave the pane in Dogr, if any.
///
/// # Returns
/// The person's name; else for an agent its title, then the end of its folder, then the program's name; for a plain
/// shell the name it was started with, else the end of its folder.
// TEST:workspaces[a_pane_name_beats_everything, an_agent_without_a_title_shows_its_folder, a_shell_shows_its_folder]
pub fn row_title(pane: &Pane, tab: &Tab, alias: Option<&str>) -> String {
    if let Some(alias) = alias.map(str::trim).filter(|a| !a.is_empty()) {
        return alias.to_owned();
    }
    let facts = pane.facts();
    let tail = folder_tail(facts.cwd);
    if facts.agent != SHELL_AGENT {
        if let Some(title) = agent_title(pane, tab) {
            return title;
        }
        return if tail.is_empty() {
            program_name(facts.agent).to_owned()
        } else {
            tail
        };
    }
    let name = facts.name.trim();
    if !name.is_empty() {
        return name.to_owned();
    }
    if tail.is_empty() {
        "shell".to_owned()
    } else {
        tail
    }
}

/// The name of a pane as the window shows it: that of [`row_title`], but a commander without a name of its own is called
/// "Commander" and not after its folder.
///
/// # Parameters
/// - `pane`: the pane.
/// - `tab`: the tab it is in.
/// - `alias`: the name the person gave the pane in Dogr, if any. It always wins, also when it is the folder's.
/// - `commander`: whether the pane is the commander of its space ([`commander_pane`]).
// TEST:workspaces[a_commander_without_a_name_is_called_commander]
pub fn pane_name(pane: &Pane, tab: &Tab, alias: Option<&str>, commander: bool) -> String {
    let title = row_title(pane, tab, alias);
    let named = alias.is_some_and(|alias| !alias.trim().is_empty());
    if commander && !named && commander::given_title(&title, pane.facts().cwd).is_none() {
        return t("desktop.commander.switch").to_string();
    }
    title
}

/// The second line of a pane's row: the branch of its folder.
///
/// # Parameters
/// - `facts`: what git says about the pane's folder, `None` when it is not a repository or is not known.
///
/// # Returns
/// The branch, `detached` for a detached head, or `~`.
// TEST:workspaces[the_branch_line_keeps_main_and_names_a_detached_head]
pub fn branch_line(facts: Option<&GitFacts>) -> String {
    match facts {
        Some(f) if f.detached => "detached".into(),
        Some(f) if !f.branch.is_empty() => f.branch.clone(),
        _ => NO_BRANCH.into(),
    }
}

/// The small line beside a card's title: the repository and the branch, only when they tell something the title does not.
///
/// # Parameters
/// - `title`: the card's title; a repository or branch that equals it (ignoring case) is left out.
/// - `facts`: what git says about the space's folder.
/// - `nested`: the card hangs inside its main checkout's card, which already names the repository.
///
/// # Returns
/// `repo · branch`, or one of them, or `None` when there is nothing unusual to say.
// TEST:workspaces[the_git_line_says_only_what_is_new]
pub fn git_line(title: &str, facts: Option<&GitFacts>, nested: bool) -> Option<String> {
    let facts = facts?;
    let same = |other: &str| other.to_lowercase() == title.to_lowercase();
    let mut branch = if facts.detached {
        "detached".to_owned()
    } else {
        facts.branch.clone()
    };
    // A worktree is usually named after its branch and nearly every space sits on main or master: neither is news.
    if same(&branch) || branch == "main" || branch == "master" {
        branch.clear();
    }
    let mut repo = facts.repository_name();
    if nested || same(&repo) {
        repo.clear();
    }
    let line: Vec<&str> = [repo.as_str(), branch.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    if line.is_empty() {
        None
    } else {
        Some(line.join(" · "))
    }
}

/// The full branch of a card's folder, for the chosen card: unlike [`git_line`] nothing is left out because it is usual
/// (`main`) or says what the title says.
///
/// # Parameters
/// - `facts`: what git says about the space's folder.
///
/// # Returns
/// The branch name, `detached` for a detached head; `None` when git says nothing or the head has no name.
// TEST:workspaces[the_full_branch_is_never_left_out]
pub fn git_branch(facts: Option<&GitFacts>) -> Option<String> {
    let facts = facts?;
    if facts.detached {
        return Some("detached".into());
    }
    (!facts.branch.is_empty()).then(|| facts.branch.clone())
}

/// The letter in a card's colour square: the first character, capitalised; `?` for an empty name.
///
/// # Parameters
/// - `name`: the card's title.
// TEST:workspaces[the_initial_is_the_first_character]
pub fn initial(name: &str) -> String {
    name.chars()
        .next()
        .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

/// The theme tokens of the six colour slots, in herdr-app's order (`ansi6 ansi3 ansi4 ansi5 ansi2 ansi1`).
pub const COLOUR_TOKENS: [&str; 6] = ["ansi6", "ansi3", "ansi4", "ansi5", "ansi2", "ansi1"];

/// Whether a row passes the "needs you" filter: a question, an error or a finished turn nobody has seen.
fn needs_you(row: &PaneRow) -> bool {
    matches!(row.level, Some(Level::Needs | Level::Ready))
}

/// One pane as a row. `commander` is the key of the pane that is the commander of the space, if there is one.
fn make_row(pane: &Pane, tab: &Tab, commander: Option<&str>, inputs: &Inputs) -> PaneRow {
    let pane_facts = pane.facts();
    let key = pane.key();
    let facts = askable(pane_facts.cwd)
        .then(|| (inputs.git)(pane_facts.cwd))
        .flatten();
    let level = inputs.unseen.level(pane);
    let commander = commander == Some(key.as_str());
    PaneRow {
        agent: pane_facts.agent,
        program: programs::program_of(pane_facts.agent, pane_facts.command),
        status: inputs.unseen.shown_status(pane),
        level,
        failed: pane_facts.failed,
        title: pane_name(pane, tab, inputs.store.pane_alias(&key), commander),
        key,
        branch: branch_line(facts.as_ref()),
        // Only an agent (a row with a status dot) shows a time; a plain shell's right end stays empty, as in herdr-app's
        // agents list and in the iOS app.
        age: level.and_then(|_| age_text(inputs.now_ms, pane_facts.since_ms)),
        since_ms: pane_facts.since_ms,
        folder: pane_facts.cwd.to_owned(),
        commander,
        directed_by: commander::home_of(pane).map(str::to_owned),
    }
}

/// The tab groups of one space (those that still hold a row after the filter).
fn tab_groups(space: &Workspace, inputs: &Inputs) -> Vec<TabGroup> {
    let commander = commander_of(space.space_id(), inputs);
    space
        .tabs
        .iter()
        .filter_map(|tab| {
            let rows: Vec<PaneRow> = tab
                .panes
                .iter()
                .map(|p| make_row(p, tab, commander.as_deref(), inputs))
                .filter(|r| !inputs.only_needs || needs_you(r))
                .collect();
            // Under the filter an empty tab is noise; a tab always has a pane otherwise (the world leaves empty ones out).
            (!rows.is_empty()).then(|| TabGroup {
                id: tab.tab_id().to_owned(),
                label: tab.label.clone(),
                named: tab.named(),
                rows,
            })
        })
        .collect()
}

/// The first pane of a workspace as its card lists it: the first row of the first tab group in the person's order. A
/// worktree is another workspace, so its panes do not count for the card it hangs in. The place of a commander, which a card
/// lists first whatever the order says, is not looked at here.
///
/// # Parameters
/// - `space`: the workspace.
/// - `store`: holds the order of the tab groups the person made.
/// - `key`: the machine's key in the store (see [`machine_key`]).
///
/// # Returns
/// The pane's key; `None` when the workspace holds no pane.
// TEST:workspaces[the_first_pane_of_a_workspace_follows_the_saved_tab_order]
pub fn first_pane(space: &Workspace, store: &Store, key: &str) -> Option<String> {
    let present: Vec<String> = space
        .tabs
        .iter()
        .filter(|t| !t.panes.is_empty())
        .map(|t| tab_key(t.tab_id()))
        .collect();
    // `tab_order` keeps only the ids that are present, so the worktree keys of a card's order do not get in the way.
    store
        .tab_order(key, space.space_id(), &present)
        .iter()
        .find_map(|k| space.tabs.iter().find(|t| tab_key(t.tab_id()) == *k))
        .and_then(|t| t.panes.first())
        .map(PaneView::key)
}

/// The pane that is chosen after the chosen pane was closed.
///
/// A pane that shared its tab group with others hands over to its neighbour in the group: the one before it, or the
/// one after it when it was the first (a child pane goes to its siblings).
/// A pane that was alone in its tab group hands over to the first pane of its workspace. When the workspace went with
/// the pane (it was the last one, a worktree's too) there is none, and nothing is chosen.
///
/// # Parameters
/// - `order`: the keys of the closed pane's tab group before it closed, in the core's order.
/// - `gone`: the closed pane.
/// - `alive`: the panes that still exist.
/// - `space`: the closed pane's workspace as it is now; `None` when it is gone.
/// - `store`: holds the order of the tab groups the person made.
/// - `key`: the machine's key in the store (see [`machine_key`]).
///
/// # Returns
/// The pane to choose; `None` when nothing is to be chosen.
// TEST:workspaces[a_closed_pane_hands_over_to_its_siblings_then_its_workspace_then_nobody]
pub fn after_close(
    order: &[String],
    gone: &str,
    alive: &HashSet<&str>,
    space: Option<&Workspace>,
    store: &Store,
    key: &str,
) -> Option<String> {
    crate::split::near_sibling(order, gone, alive)
        .or_else(|| space.and_then(|space| first_pane(space, store, key)))
}

/// The pane that is shown as the commander of a space: the commander, or its program or setup while it is on its way, so that
/// its box, its name and the lines of the card do not come and go when it starts.
///
/// # Parameters
/// - `machine`: the machine as the world shows it now.
/// - `space`: the space's id.
/// - `commanders`: the claims.
/// - `store`: says whether the person gave the space a commander.
///
/// # Returns
/// The key of the pane; `None` when no commander runs there.
// TEST:workspaces[a_commander_on_its_way_has_its_place_already]
pub fn commander_pane(
    machine: &Machine,
    space: &str,
    commanders: &Commanders,
    store: &Store,
) -> Option<String> {
    commanders.pane_of(machine, space).or_else(|| {
        // `dgrm` in front of a space that was never given a commander may be anything, for example an editor with its file.
        store
            .has_commander(&machine_key(machine), space)
            .then(|| commander::on_its_way(machine, space))
            .flatten()
    })
}

/// [`commander_pane`] of a space of the machine whose cards are made.
fn commander_of(space: &str, inputs: &Inputs) -> Option<String> {
    commander_pane(inputs.machine, space, inputs.commanders, inputs.store)
}

/// One space as a card, without its worktrees.
fn make_card(
    space: &Workspace,
    facts: Option<&GitFacts>,
    nested: bool,
    missing: bool,
    inputs: &Inputs,
) -> Card {
    let key = machine_key(inputs.machine);
    // The person's name, else the name the space was first seen with (it does not follow the first pane).
    let title = inputs.store.space_title(&key, space);
    let children: Vec<Child> = tab_groups(space, inputs)
        .into_iter()
        .map(Child::Tab)
        .collect();
    let lead = match commander_of(space.space_id(), inputs) {
        // The filter may have left its row out: there is nothing the lines could start at then.
        Some(pane) if children.iter().any(|child| child.has_row(&pane)) => Lead::Here,
        Some(_) => Lead::Nobody,
        // Nothing can be started on a machine that cannot be reached, or in a folder that is gone.
        None if inputs.store.has_commander(&key, space.space_id())
            && !missing
            && !groups::is_away(inputs.machine) =>
        {
            Lead::Stopped
        }
        None => Lead::Nobody,
    };
    Card {
        id: space.space_id().to_owned(),
        initial: initial(&title),
        slot: inputs.store.colour_slot(&key, space.space_id()),
        git_line: git_line(&title, facts, nested),
        git_branch: git_branch(facts),
        folder: space_folder(space),
        title,
        nested,
        is_worktree: facts.is_some_and(GitFacts::is_worktree)
            || commander::is_worktree_space(space.space_id()),
        missing,
        last_pane: inputs
            .store
            .last_pane(&key, space.space_id())
            .map(str::to_owned),
        lead,
        children,
    }
}

/// Puts the tab groups and worktrees of a card in the person's saved order (the ones it has not seen before go last, in
/// the order they were found). The commander's tab group goes first whatever that order says, and its row is the first of
/// the group: the lines of the card run down from it.
///
/// # Parameters
/// - `card`: the card whose children are sorted.
/// - `key`: the machine's key in the store.
/// - `inputs`: the store is read from here.
// TEST:workspaces[children_follow_the_saved_order, a_worktrees_tabs_follow_the_saved_order, the_commander_is_the_first_of_its_card]
fn sort_children(card: &mut Card, key: &str, inputs: &Inputs) {
    let present: Vec<String> = card.children.iter().map(Child::key).collect();
    let saved = inputs.store.tab_order(key, &card.id, &present);
    card.children.sort_by_key(|c| {
        let k = c.key();
        saved.iter().position(|s| *s == k).unwrap_or(usize::MAX)
    });
    if card.lead == Lead::Here
        && let Some(pane) = commander_of(&card.id, inputs)
    {
        // Both sorts are stable, so everything else keeps its order.
        card.children.sort_by_key(|child| !child.has_row(&pane));
        if let Some(Child::Tab(group)) = card.children.first_mut() {
            group.rows.sort_by_key(|row| row.key != pane);
        }
    }
}

/// Tells a worktree's card what the commander of the card around it has to do with it.
///
/// # Parameters
/// - `kid`: the worktree's card. One with a commander of its own keeps that one's lines.
/// - `around`: the card it hangs in.
// TEST:workspaces[a_worktree_knows_the_commander_around_it]
fn lead_worktree(kid: &mut Card, around: &Card) {
    if kid.lead != Lead::Nobody || !matches!(around.lead, Lead::Here | Lead::Stopped) {
        return;
    }
    // The id tells a worktree the commander made, also while none of its agents is there.
    let joined = commander::worktree_home(&kid.id) == Some(around.id.as_str())
        || (kid.rows().iter()).any(|row| row.directed_by.as_deref() == Some(around.id.as_str()));
    kid.lead = if joined {
        Lead::Around {
            home: around.id.clone(),
            stopped: around.lead == Lead::Stopped,
        }
    } else {
        Lead::Beside
    };
}

/// The cards of a machine, as the tree mode draws them.
///
/// A linked worktree whose main checkout is also a space of the machine hangs inside the card of that checkout; a
/// worktree space created by a commander (`<home>.w<N>`) hangs inside its commander's home card whenever that space is
/// open (even when it is a worktree of a submodule whose git repository differs, or while git has not answered yet); a
/// worktree whose main checkout and commander home are not here stays a card of its own. First-level cards follow the
/// saved order (spaces that were not seen before go last, in the core's order); inside a card the tab groups and
/// worktrees follow their saved order the same way. Under the filter, cards and tabs with no row are left out.
///
/// # Parameters
/// - `inputs`: the machine and everything the rows need.
///
/// # Returns
/// The first-level cards.
// TEST:workspaces[a_worktree_hangs_inside_its_main_checkout, a_worktree_without_its_main_checkout_stays_alone, a_commander_worktree_hangs_inside_its_home_card, children_follow_the_saved_order, the_filter_keeps_only_what_needs_you]
pub fn build(inputs: &Inputs) -> Vec<Card> {
    let machine = inputs.machine;
    let key = machine_key(machine);
    let mut missing: HashSet<&str> = HashSet::new();
    let facts: HashMap<&str, Option<GitFacts>> = machine
        .workspaces
        .iter()
        .map(|s| {
            let folder = space_folder(s);
            let found = if folder.is_empty() {
                None
            } else {
                (inputs.git)(&folder)
            };
            // A worktree whose folder was deleted outside Dogr gets no answer from git. When the machine has said the
            // folder is gone and Dogr remembers the space was a worktree, the card keeps its place from what was last
            // seen (hanging in its main checkout's card) and is marked missing, instead of turning into a first-level card.
            let found = found.or_else(|| {
                if !(inputs.gone)(s.space_id()) {
                    return None;
                }
                let memory = inputs.store.worktree_memory(&key, s.space_id())?;
                missing.insert(s.space_id());
                Some(remembered_facts(memory))
            });
            (s.space_id(), found)
        })
        .collect();
    // Every space on this machine, so a commander worktree (`<home>.w<N>`) knows whether its home space is open.
    let by_id: HashMap<&str, &Workspace> = machine
        .workspaces
        .iter()
        .map(|s| (s.space_id(), s))
        .collect();
    // Follows `.w<N>` suffixes while the home space exists on this machine, so submodule worktrees (different git
    // common_dir) and worktrees made by the second card on one folder stay inside their commander's own card.
    let commander_root = |space: &Workspace| -> Option<&str> {
        let mut found = None;
        let mut at = space.space_id();
        for _ in 0..4 {
            let Some(home) = commander::worktree_home(at) else {
                break;
            };
            // Take the stored key so the returned `&str` borrows from `machine`, not from the closure parameter.
            let Some((key_ref, _)) = by_id.get_key_value(home) else {
                break;
            };
            if *key_ref == at {
                break;
            }
            found = Some(*key_ref);
            at = *key_ref;
        }
        found
    };
    // The repositories that have a main checkout among the non-commander-worktree spaces.
    let mains: HashSet<&str> = machine
        .workspaces
        .iter()
        .filter(|s| commander_root(s).is_none())
        .filter_map(|s| facts[s.space_id()].as_ref())
        .filter(|f| !f.is_worktree())
        .map(|f| f.common_dir.as_str())
        .collect();
    let git_nested = |space: &Workspace| {
        commander_root(space).is_none()
            && facts[space.space_id()]
                .as_ref()
                .is_some_and(|f| f.is_worktree() && mains.contains(f.common_dir.as_str()))
    };
    let nested = |space: &Workspace| commander_root(space).is_some() || git_nested(space);
    let top: Vec<&Workspace> = machine.workspaces.iter().filter(|s| !nested(s)).collect();
    let present: Vec<String> = top.iter().map(|s| s.space_id().to_owned()).collect();
    let order = inputs.store.space_order(&key, &present);

    // The first first-level space of each repository takes the worktrees that were not made or opened from a card.
    let mut owner: HashMap<&str, &str> = HashMap::new();
    for space in &top {
        if let Some(f) = facts[space.space_id()]
            .as_ref()
            .filter(|f| !f.is_worktree())
        {
            owner
                .entry(f.common_dir.as_str())
                .or_insert(space.space_id());
        }
    }

    // The card a git-matched worktree hangs in: the card it was made or opened from (Dogr keeps that), when the card is
    // still a main checkout of the same repository; else the first card of the repository. Two cards may hold one
    // repository (for example two workspaces in one folder), and a worktree belongs to the one whose menu made it.
    let git_owner = |worktree: &Workspace, f: &GitFacts| -> Option<&str> {
        let mut at = worktree.space_id();
        // A worktree made from a worktree's menu follows that one's parent: a few steps are enough, and a loop ends.
        for _ in 0..4 {
            let Some(parent) = inputs.store.parent(&key, at) else {
                break;
            };
            if let Some(card) = top.iter().find(|s| s.space_id() == parent)
                && facts[card.space_id()]
                    .as_ref()
                    .is_some_and(|c| !c.is_worktree() && c.common_dir == f.common_dir)
            {
                return Some(card.space_id());
            }
            at = parent;
        }
        owner.get(f.common_dir.as_str()).copied()
    };

    // The card any nested worktree hangs in: a commander worktree hangs in its commander's home card (or that card's
    // main checkout when the home card is itself a nested worktree); every other worktree follows git.
    let owner_of = |worktree: &Workspace| -> Option<&str> {
        if let Some(root) = commander_root(worktree) {
            if top.iter().any(|s| s.space_id() == root) {
                return Some(root);
            }
            if let Some(host) = by_id.get(root)
                && let Some(host_facts) = facts[host.space_id()].as_ref()
                && let Some(parent) = git_owner(host, host_facts)
            {
                return Some(parent);
            }
        }
        let f = facts[worktree.space_id()].as_ref()?;
        git_owner(worktree, f)
    };

    let mut cards = Vec::new();
    for id in order {
        let Some(space) = top.iter().find(|s| s.space_id() == id) else {
            continue;
        };
        let mut card = make_card(
            space,
            facts[space.space_id()].as_ref(),
            false,
            missing.contains(space.space_id()),
            inputs,
        );
        for other in machine.workspaces.iter().filter(|s| nested(s)) {
            if owner_of(other) == Some(space.space_id()) {
                let mut kid = make_card(
                    other,
                    facts[other.space_id()].as_ref(),
                    true,
                    missing.contains(other.space_id()),
                    inputs,
                );
                sort_children(&mut kid, &key, inputs);
                lead_worktree(&mut kid, &card);
                if !kid.children.is_empty() || !inputs.only_needs {
                    card.children.push(Child::Worktree(Box::new(kid)));
                }
            }
        }
        // Tab groups and worktrees share one saved order.
        sort_children(&mut card, &key, inputs);
        // A card with nothing in it is drawn only when it is kept on purpose (its last terminal was closed, see
        // `hollow.rs`), and not under the filter that shows only what needs a person.
        let kept_empty = !inputs.only_needs && inputs.store.is_hollow(&key, space.space_id());
        if !card.children.is_empty() || kept_empty {
            cards.push(card);
        }
    }
    cards
}

/// How many spaces the cards show (worktrees inside a card count too).
///
/// # Parameters
/// - `cards`: the first-level cards.
pub fn space_count(cards: &[Card]) -> usize {
    cards
        .iter()
        .map(|c| {
            1 + c
                .children
                .iter()
                .filter(|k| matches!(k, Child::Worktree(_)))
                .count()
        })
        .sum()
}

/// One pane of the flat urgency list, with the space it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct UrgentRow {
    /// The pane row.
    pub row: PaneRow,
    /// The id of its space.
    pub space: String,
    /// The letter of the space's colour square (the row's mark tells where the pane lives, since no card is drawn; the
    /// space's name is no longer written on the row, owner 2026-12-19).
    pub initial: String,
    /// The colour slot of the space.
    pub slot: usize,
}

/// The flat list of the urgency mode: panes that need a person first, then finished turns nobody saw, then working
/// agents, then resting ones (newest first when the time is known), then plain shells. Rows that tie keep their tree
/// order.
///
/// # Parameters
/// - `cards`: the first-level cards in the order they are drawn.
/// - `held`: the pane keys in the order the list had a moment ago. While it is given the list keeps that order (a pane it
///   does not know goes to the end, sorted), so a list does not move under the pointer.
///
/// # Returns
/// The rows, each with its space.
// TEST:workspaces[the_urgency_list_puts_what_needs_you_first, resting_agents_go_newest_first, a_held_order_keeps_the_list_still]
pub fn urgent(cards: &[Card], held: Option<&[String]>) -> Vec<UrgentRow> {
    let all = tree_rows(cards);
    match held {
        Some(held) => {
            let place: HashMap<&str, usize> = held
                .iter()
                .enumerate()
                .map(|(i, a)| (a.as_str(), i))
                .rev()
                .collect();
            let (mut known, unknown): (Vec<_>, Vec<_>) = all
                .into_iter()
                .partition(|r| place.contains_key(r.row.key.as_str()));
            known.sort_by_key(|r| place[r.row.key.as_str()]);
            known.extend(sorted_by_urgency(unknown));
            known
        }
        None => sorted_by_urgency(all),
    }
}

/// Every pane row of the cards in the order the tree draws them, each with its space (nothing sorted).
///
/// A card's own tabs come before its worktrees, whatever the saved order of the children says.
///
/// # Parameters
/// - `cards`: the first-level cards in the order they are drawn.
///
/// # Returns
/// The rows.
// TEST:workspaces[the_urgency_list_puts_what_needs_you_first]
pub fn tree_rows(cards: &[Card]) -> Vec<UrgentRow> {
    fn walk(card: &Card, out: &mut Vec<UrgentRow>) {
        for child in &card.children {
            if let Child::Tab(tab) = child {
                for row in &tab.rows {
                    out.push(UrgentRow {
                        row: row.clone(),
                        space: card.id.clone(),
                        initial: card.initial.clone(),
                        slot: card.slot,
                    });
                }
            }
        }
        for child in &card.children {
            if let Child::Worktree(kid) = child {
                walk(kid, out);
            }
        }
    }
    let mut all = Vec::new();
    for card in cards {
        walk(card, &mut all);
    }
    all
}

/// The urgency rule between two rows: what needs a person first, then finished turns nobody saw, then working agents, then
/// resting ones (the one that changed last first), then plain shells. Rows that tie compare equal, so a stable sort keeps
/// their order.
///
/// # Parameters
/// - `a`, `b`: the rows to compare.
// TEST:workspaces[the_urgency_list_puts_what_needs_you_first, resting_agents_go_newest_first]
pub fn urgency_cmp(a: &UrgentRow, b: &UrgentRow) -> std::cmp::Ordering {
    let (ra, rb) = (rank(&a.row), rank(&b.row));
    if ra != rb {
        return rb.cmp(&ra);
    }
    // Resting agents: the one that changed last first; a row with no time goes after the ones that have one.
    if ra == Level::Recent as i32 {
        return b.row.since_ms.cmp(&a.row.since_ms);
    }
    std::cmp::Ordering::Equal
}

/// Sorts rows by urgency; the sort is stable, so ties keep the tree order.
fn sorted_by_urgency(mut rows: Vec<UrgentRow>) -> Vec<UrgentRow> {
    rows.sort_by(urgency_cmp);
    rows
}

/// The pane keys of the rows in the order given, for the held order.
///
/// # Parameters
/// - `rows`: the urgency list.
pub fn keys(rows: &[UrgentRow]) -> Vec<String> {
    rows.iter().map(|r| r.row.key.clone()).collect()
}

/// Rows and cards for the tests of this module and of the ones that read cards.
#[cfg(test)]
pub mod testing {
    use super::*;

    /// A row for the tests of ranking.
    pub fn row(address: &str, level: Option<Level>, since_ms: u64) -> PaneRow {
        PaneRow {
            key: address.into(),
            agent: if level.is_some() { "pi" } else { SHELL_AGENT },
            program: programs::program_of(if level.is_some() { "pi" } else { SHELL_AGENT }, ""),
            status: AgentStatus::Idle,
            level,
            failed: false,
            title: address.into(),
            branch: "~".into(),
            age: None,
            since_ms,
            folder: String::new(),
            commander: false,
            directed_by: None,
        }
    }

    /// A card whose children are tab groups with these rows.
    pub fn card(id: &str, tabs: Vec<Vec<PaneRow>>) -> Card {
        Card {
            id: id.into(),
            title: id.into(),
            initial: initial(id),
            slot: 0,
            git_line: None,
            git_branch: None,
            folder: String::new(),
            nested: false,
            is_worktree: false,
            missing: false,
            last_pane: None,
            lead: Lead::Nobody,
            children: tabs
                .into_iter()
                .enumerate()
                .map(|(n, rows)| {
                    Child::Tab(TabGroup {
                        id: format!("{id}{n}"),
                        label: n.to_string(),
                        named: false,
                        rows,
                    })
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use dogr_hc::facts::{AgentStatus, SHELL_AGENT};
    use dogr_hc::git::GitFacts;
    use dogr_shell::{Machine, Pane, Tab, Workspace};

    use super::testing::{card, row};
    use super::{
        BAR_CARD, BAR_ROW, BAR_WORKTREE, Bar, Card, Child, Inputs, Lead, NO_BRANCH, after_close,
        age_text, agent_title, branch_line, build, card_hover_key, cards_holding, exact_age_text,
        first_pane, folder_tail, git_branch, git_line, initial, keys, pane_name, program_name,
        remembered_facts, row_hover_key, row_title, space_count, tab_key, urgent, worktree_key,
        worktree_memory_of,
    };
    use crate::agent_dots::{Dot, Level, Role};
    use crate::commander::Commanders;
    use crate::store::Store;
    use crate::testing as t;
    use crate::unseen::Unseen;

    /// The name the tests give the machine they build.
    const HERE: &str = "here";

    /// The key of the machine of these tests (the store keeps its names and order under it).
    fn mk() -> String {
        t::machine_key(HERE)
    }

    /// The key of a pane of these tests by the core's address of its terminal.
    fn k(address: &str) -> String {
        t::pane_key(HERE, address)
    }

    /// A pane with an agent and a status; `cwd` is where it is.
    fn pane(address: &str, agent: &'static str, status: AgentStatus, cwd: &str) -> Pane {
        t::pane(HERE, address, agent, status, cwd)
    }

    /// A tab that holds these panes.
    fn tab(id: &str, panes: Vec<Pane>) -> Tab {
        t::tab(id, panes)
    }

    /// A tab a person named, without panes.
    fn named_tab(id: &str, label: &str) -> Tab {
        let mut tab = t::tab(id, Vec::new());
        tab.name = Some(label.to_owned());
        tab.label = label.to_owned();
        tab
    }

    /// A space of one tab with these panes, made in `folder`.
    fn space(id: &str, folder: &str, panes: Vec<Pane>) -> Workspace {
        let mut space = t::space(id, folder, vec![tab(&format!("{id}-t1"), panes)]);
        space.name = Some(id.to_owned());
        space
    }

    /// A machine (this computer) with these spaces.
    fn machine(spaces: Vec<Workspace>) -> Machine {
        t::machine(HERE, spaces)
    }

    /// Git facts for a folder in the main checkout `/w/repo` (or in its worktree `/w/<wt>` when `worktree` is given).
    fn facts(folder: &str, branch: &str, worktree: Option<&str>) -> GitFacts {
        let top = worktree.map_or("/w/repo".to_owned(), |w| format!("/w/{w}"));
        let git_dir = if worktree.is_some() {
            format!("/w/repo/.git/worktrees/{}", worktree.unwrap_or_default())
        } else {
            "/w/repo/.git".to_owned()
        };
        GitFacts {
            folder: folder.into(),
            top,
            branch: branch.into(),
            detached: false,
            git_dir,
            common_dir: "/w/repo/.git".into(),
        }
    }

    /// Builds the cards of one machine with the given git answers, nothing seen, nothing renamed.
    fn cards_of(
        m: &Machine,
        git: &dyn Fn(&str) -> Option<GitFacts>,
        only_needs: bool,
    ) -> Vec<Card> {
        let store = Store::empty(None);
        let unseen = Unseen::new();
        build(&Inputs {
            machine: m,
            store: &store,
            unseen: &unseen,
            commanders: &Commanders::default(),
            git,
            gone: &|_| false,
            now_ms: 100_000,
            only_needs,
        })
    }

    #[test]
    fn ages_use_the_short_form() {
        assert_eq!(age_text(100_000, 0), None);
        // Under a minute there is no second count, only `<1m` (herdr-app's `duration`).
        assert_eq!(age_text(100_000, 88_000).as_deref(), Some("<1m"));
        assert_eq!(age_text(100_000, 40_001).as_deref(), Some("<1m"));
        assert_eq!(age_text(100_000, 40_000).as_deref(), Some("1m"));
        assert_eq!(age_text(1_000_000, 760_000).as_deref(), Some("4m"));
        // 59 minutes is still minutes, 60 are an hour; 23 hours are hours, 24 are a day.
        assert_eq!(age_text(3_599_001, 1).as_deref(), Some("59m"));
        assert_eq!(age_text(3_601_000, 1_000).as_deref(), Some("1h"));
        assert_eq!(age_text(10_000_000, 2_800_000).as_deref(), Some("2h"));
        assert_eq!(age_text(86_401_000, 1_000).as_deref(), Some("1d"));
        assert_eq!(age_text(300_000_000, 40_000_000).as_deref(), Some("3d"));
        // A time in the future counts as just now.
        assert_eq!(age_text(1_000, 5_000).as_deref(), Some("<1m"));
    }

    #[test]
    fn exact_ages_keep_the_seconds() {
        assert_eq!(exact_age_text(100_000, 0), None);
        assert_eq!(exact_age_text(100_000, 88_000).as_deref(), Some("12s"));
        assert_eq!(exact_age_text(1_000_000, 760_000).as_deref(), Some("4m"));
        assert_eq!(exact_age_text(10_000_000, 2_800_000).as_deref(), Some("2h"));
        assert_eq!(
            exact_age_text(300_000_000, 40_000_000).as_deref(),
            Some("3d")
        );
        assert_eq!(exact_age_text(1_000, 5_000).as_deref(), Some("0s"));
    }

    #[test]
    fn folder_tails() {
        assert_eq!(folder_tail("/Users/user/code/herdr"), "herdr");
        assert_eq!(folder_tail("/Users/user/code/herdr/"), "herdr");
        assert_eq!(folder_tail("/"), "/");
        assert_eq!(folder_tail("~"), "~");
        assert_eq!(folder_tail("  "), "");
    }

    #[test]
    fn the_initial_is_the_first_character() {
        assert_eq!(initial("herdr"), "H");
        assert_eq!(initial("éclair"), "É");
        assert_eq!(initial(""), "?");
    }

    #[test]
    fn the_branch_line_keeps_main_and_names_a_detached_head() {
        let mut f = facts("/w/repo", "main", None);
        assert_eq!(branch_line(Some(&f)), "main");
        f.detached = true;
        assert_eq!(branch_line(Some(&f)), "detached");
        assert_eq!(branch_line(None), "~");
    }

    #[test]
    fn the_full_branch_is_never_left_out() {
        // `main` is usual, so the one-line summary leaves it out; the chosen card still shows it.
        let mut f = facts("/w/repo", "main", None);
        assert_eq!(git_branch(Some(&f)).as_deref(), Some("main"));
        f.branch = "feature/a-very-long-branch-name".into();
        assert_eq!(
            git_branch(Some(&f)).as_deref(),
            Some("feature/a-very-long-branch-name")
        );
        f.detached = true;
        assert_eq!(git_branch(Some(&f)).as_deref(), Some("detached"));
        f.detached = false;
        f.branch.clear();
        assert_eq!(git_branch(Some(&f)), None);
        assert_eq!(git_branch(None), None);
    }

    #[test]
    fn the_git_line_says_only_what_is_new() {
        let on = |b: &str| facts("/w/repo", b, None);
        // The title is the repository's name and the branch is main: nothing new.
        assert_eq!(git_line("repo", Some(&on("main")), false), None);
        // A branch that is not main is news; the repository is left out when the title is it.
        assert_eq!(
            git_line("repo", Some(&on("fix-1")), false).as_deref(),
            Some("fix-1")
        );
        // A title that is not the repository gets the repository's name too.
        assert_eq!(
            git_line("notes", Some(&on("fix-1")), false).as_deref(),
            Some("repo · fix-1")
        );
        assert_eq!(
            git_line("notes", Some(&on("main")), false).as_deref(),
            Some("repo")
        );
        // A worktree named after its branch, inside its main checkout.
        assert_eq!(git_line("fix-1", Some(&on("fix-1")), true), None);
        assert_eq!(
            git_line("x", Some(&on("fix-1")), true).as_deref(),
            Some("fix-1")
        );
        // Not a repository.
        assert_eq!(git_line("x", None, false), None);
        // Detached heads are said so.
        let mut d = on("abc123");
        d.detached = true;
        assert_eq!(git_line("x", Some(&d), true).as_deref(), Some("detached"));
    }

    #[test]
    fn agent_titles_follow_herdr_app() {
        let t = tab("1", Vec::new());
        let mut p = pane("t1", "claude", AgentStatus::Working, "/w/repo");
        // A title the program wrote, in an unnamed tab.
        p.title = Some("✳ Fix the login bug".into());
        assert_eq!(agent_title(&p, &t).as_deref(), Some("Fix the login bug"));
        // A mark and the program's name in front are dropped.
        p.title = Some("claude - Fix the login bug".into());
        assert_eq!(agent_title(&p, &t).as_deref(), Some("Fix the login bug"));
        // A named tab wins over the live title.
        let named = named_tab("2", "build");
        assert_eq!(agent_title(&p, &named).as_deref(), Some("build"));
        // A name given to the pane wins over everything.
        p.name = Some("review".into());
        assert_eq!(agent_title(&p, &named).as_deref(), Some("review"));
    }

    #[test]
    fn a_title_that_tells_nothing_is_not_used() {
        let t = tab("1", Vec::new());
        let mut p = pane("t1", "claude", AgentStatus::Idle, "/w/repo");
        // Only the program's name.
        p.title = Some("claude".into());
        assert_eq!(agent_title(&p, &t), None);
        // A folder or a prompt is not a title.
        p.title = Some("~/code/herdr".into());
        assert_eq!(agent_title(&p, &t), None);
        p.title = Some("user@host".into());
        assert_eq!(agent_title(&p, &t), None);
        // A tab named after the program says nothing either.
        let same = named_tab("3", "Claude");
        assert_eq!(agent_title(&p, &same), None);
    }

    #[test]
    fn a_program_name_in_a_title_tells_nothing() {
        let t = tab("1", Vec::new());
        let mut p = pane("t1", "claude", AgentStatus::Idle, "/w/repo");
        // The table's name for the program, as the program often writes it in its title.
        p.title = Some("Claude Code".into());
        assert_eq!(agent_title(&p, &t), None);
        p.title = Some("Claude Code - Fix the login bug".into());
        assert_eq!(agent_title(&p, &t).as_deref(), Some("Fix the login bug"));
        // A tab called after the program (its name or its key) adds nothing either.
        for label in ["Claude Code", "claude"] {
            let named = named_tab("2", label);
            p.title = None;
            assert_eq!(agent_title(&p, &named), None, "{label}");
        }
        // The name on screen is the table's, an unknown agent keeps its key.
        assert_eq!(program_name("claude"), "Claude Code");
        assert_eq!(program_name("mcode"), "mcode");
    }

    #[test]
    fn a_pane_name_beats_everything() {
        let t = tab("1", Vec::new());
        let mut p = pane("t1", "claude", AgentStatus::Idle, "/w/repo");
        p.title = Some("Fix".into());
        assert_eq!(row_title(&p, &t, Some("  mine  ")), "mine");
        // An empty alias is no alias.
        assert_eq!(row_title(&p, &t, Some(" ")), "Fix");
    }

    #[test]
    fn an_agent_without_a_title_shows_its_folder() {
        let t = tab("1", Vec::new());
        let p = pane("t1", "pi", AgentStatus::Idle, "/w/repo");
        assert_eq!(row_title(&p, &t, None), "repo");
        let nowhere = pane("t2", "pi", AgentStatus::Idle, "");
        // With no folder the program's name from the table is what stands there.
        assert_eq!(row_title(&nowhere, &t, None), "Pi");
    }

    #[test]
    fn a_shell_shows_its_folder() {
        let t = tab("1", Vec::new());
        let mut p = pane("t1", SHELL_AGENT, AgentStatus::Unknown, "/Users/user");
        p.title = Some("user@host: ~".into());
        assert_eq!(row_title(&p, &t, None), "user");
        p.name = Some("logs".into());
        assert_eq!(row_title(&p, &t, None), "logs");
        let home = pane("t2", SHELL_AGENT, AgentStatus::Unknown, "~");
        assert_eq!(row_title(&home, &t, None), "~");
        let lost = pane("t3", SHELL_AGENT, AgentStatus::Unknown, "");
        assert_eq!(row_title(&lost, &t, None), "shell");
    }

    /// The git answers of a repository with a main checkout `/w/repo` and a worktree `/w/fix`.
    fn repo_git(folder: &str) -> Option<GitFacts> {
        match folder {
            "/w/repo" => Some(facts(folder, "main", None)),
            "/w/fix" => Some(facts(folder, "fix-1", Some("fix"))),
            _ => None,
        }
    }

    #[test]
    fn a_worktree_hangs_inside_its_main_checkout() {
        let m = machine(vec![
            space(
                "repo",
                "/w/repo",
                vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
            ),
            space(
                "other",
                "/w/other",
                vec![pane("t2", "pi", AgentStatus::Idle, "/w/other")],
            ),
            space(
                "fix",
                "/w/fix",
                vec![pane("t3", "pi", AgentStatus::Working, "/w/fix")],
            ),
        ]);
        let cards = cards_of(&m, &repo_git, false);
        assert_eq!(
            cards.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["repo", "other"]
        );
        assert_eq!(space_count(&cards), 3);
        let main = &cards[0];
        assert!(matches!(&main.children[1], Child::Worktree(w) if w.id == "fix" && w.nested));
        // The nested card's git line leaves out the repository; its branch is news.
        let Child::Worktree(wt) = &main.children[1] else {
            panic!("the worktree is a child");
        };
        assert_eq!(wt.git_line.as_deref(), Some("fix-1"));
        // Only the worktree's card is told as a worktree card (the card view draws it without a subtitle).
        assert!(wt.is_worktree && !main.is_worktree);
        // The card of the main checkout counts the worktree's panes too.
        assert_eq!(main.rows().len(), 2);
        assert_eq!(main.level(), Some(Level::Working));
    }

    #[test]
    fn a_folder_that_git_cannot_be_asked_about_falls_back_to_the_first_pane() {
        let s = space(
            "a",
            "~/x",
            vec![
                pane("t1", SHELL_AGENT, AgentStatus::Unknown, "relative"),
                pane("t2", SHELL_AGENT, AgentStatus::Unknown, "/w/second"),
            ],
        );
        // The own folder wins when it can be used, whatever the panes say.
        assert_eq!(super::folder_or_pane("/own", &s), "/own");
        assert_eq!(super::folder_or_pane("~/x", &s), "/w/second");
        assert_eq!(super::folder_or_pane("", &s), "/w/second");
        // A space's folder is the same rule with the space's own value.
        assert_eq!(super::space_folder(&s), "/w/second");
        assert_eq!(super::folder_or_pane("", &space("b", "", Vec::new())), "");
    }

    #[test]
    fn hover_names_tell_cards_and_rows_apart() {
        // Another machine's card of the same id, and a row with the same text, are other things.
        assert_ne!(
            card_hover_key("here", "repo"),
            card_hover_key("there", "repo")
        );
        assert_ne!(row_hover_key("t1"), card_hover_key("here", "t1"));
    }

    #[test]
    fn a_bar_needs_a_branch_or_an_age() {
        let key = || "anchor".to_owned();
        // A branch alone (a card), an age alone (an agent in a folder without git), both (a row).
        let card = Bar::new(BAR_CARD, key(), "main", None).unwrap();
        assert_eq!(
            (card.branch.as_deref(), card.age.as_deref()),
            (Some("main"), None)
        );
        let agent = Bar::new(BAR_ROW, key(), NO_BRANCH, Some("5m".into())).unwrap();
        assert_eq!(
            (agent.branch.as_deref(), agent.age.as_deref()),
            (None, Some("5m"))
        );
        let row = Bar::new(BAR_ROW, key(), " feat/x ", Some("<1m".into())).unwrap();
        assert_eq!(
            (row.branch.as_deref(), row.age.as_deref()),
            (Some("feat/x"), Some("<1m"))
        );
        // Nothing to say: no bar (a plain shell in a folder without git).
        assert_eq!(Bar::new(BAR_ROW, key(), NO_BRANCH, None), None);
        assert_eq!(Bar::new(BAR_CARD, key(), "  ", None), None);
    }

    #[test]
    fn the_most_exact_bar_wins() {
        let bar = |rank| Bar::new(rank, format!("a{rank}"), "main", None).unwrap();
        // The first one drawn is chosen when nothing is chosen yet.
        assert!(bar(BAR_CARD).replaces(None));
        // A row beats the worktree card and the card it is in, a worktree card beats its main card.
        assert!(bar(BAR_ROW).replaces(Some(&bar(BAR_WORKTREE))));
        assert!(bar(BAR_ROW).replaces(Some(&bar(BAR_CARD))));
        assert!(bar(BAR_WORKTREE).replaces(Some(&bar(BAR_CARD))));
        // The other way round, and an equal rank, keep what is chosen.
        assert!(!bar(BAR_CARD).replaces(Some(&bar(BAR_ROW))));
        assert!(!bar(BAR_ROW).replaces(Some(&bar(BAR_ROW))));
    }

    #[test]
    fn a_worktree_card_stays_a_worktree_card_without_its_main_checkout() {
        // Only the worktree is open, its main checkout is not: the card is first-level, but it is still a worktree card.
        let m = machine(vec![space(
            "fix",
            "/w/fix",
            vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
        )]);
        let cards = cards_of(&m, &repo_git, false);
        assert_eq!(cards.len(), 1);
        assert!(!cards[0].nested && cards[0].is_worktree);
    }

    #[test]
    fn a_main_card_may_hold_only_worktrees() {
        // The main checkout's space has no terminal (a space the app keeps for its worktrees, see `hollow.rs`): it has
        // no tab, yet its card stays and the worktree hangs inside it instead of standing as a first-level card.
        let mut main = space("repo", "/w/repo", Vec::new());
        main.tabs.clear();
        let m = machine(vec![
            main,
            space(
                "fix",
                "/w/fix",
                vec![pane("t3", "pi", AgentStatus::Working, "/w/fix")],
            ),
        ]);
        let cards = cards_of(&m, &repo_git, false);
        assert_eq!(cards.len(), 1);
        let main = &cards[0];
        assert!(!main.nested && !main.is_worktree);
        assert!(
            matches!(main.children.as_slice(), [Child::Worktree(w)] if w.id == "fix" && w.nested)
        );
        // Without any worktree an empty main card is not drawn at all...
        let alone = machine(vec![{
            let mut main = space("repo", "/w/repo", Vec::new());
            main.tabs.clear();
            main
        }]);
        assert!(cards_of(&alone, &repo_git, false).is_empty());
    }

    // TEST:hollow::tests (the rules of what is kept)
    #[test]
    fn a_card_kept_without_a_terminal_is_drawn_empty() {
        // ...unless it is kept on purpose (its last terminal was closed): then it stands there with nothing in it.
        let alone = machine(vec![{
            let mut main = space("repo", "/w/repo", Vec::new());
            main.tabs.clear();
            main
        }]);
        let mut store = Store::empty(None);
        store.set_hollow(&mk(), "repo", Some("/w/repo"), 1);
        let unseen = Unseen::new();
        let build_with = |only_needs| {
            build(&Inputs {
                machine: &alone,
                store: &store,
                unseen: &unseen,
                commanders: &Commanders::default(),
                git: &repo_git,
                gone: &|_| false,
                now_ms: 100_000,
                only_needs,
            })
        };
        let cards = build_with(false);
        assert_eq!(cards.len(), 1);
        assert!(cards[0].children.is_empty() && cards[0].id == "repo");
        // The filter that shows only what needs a person has nothing to show for it.
        assert!(build_with(true).is_empty());
    }

    #[test]
    fn a_worktree_hangs_in_the_card_it_was_made_from() {
        // Two cards hold the same repository (two workspaces in one folder), and one worktree of it.
        let m = machine(vec![
            space(
                "first",
                "/w/repo",
                vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
            ),
            space(
                "second",
                "/w/repo",
                vec![pane("t2", "pi", AgentStatus::Idle, "/w/repo")],
            ),
            space(
                "fix",
                "/w/fix",
                vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
            ),
        ]);
        // With nothing kept, the first card of the repository takes it.
        let cards = cards_of(&m, &repo_git, false);
        assert!(matches!(&cards[0].children[1], Child::Worktree(w) if w.id == "fix"));
        assert_eq!(cards[1].children.len(), 1);
        // Made from the second card's menu: it hangs there, and the first card has only its own tab.
        let mut store = Store::empty(None);
        store.set_parent(&mk(), "fix", "second", 1);
        let unseen = Unseen::new();
        let build_with = |store: &Store| {
            build(&Inputs {
                machine: &m,
                store,
                unseen: &unseen,
                commanders: &Commanders::default(),
                git: &repo_git,
                gone: &|_| false,
                now_ms: 100_000,
                only_needs: false,
            })
        };
        let cards = build_with(&store);
        assert_eq!(cards[0].children.len(), 1);
        assert!(matches!(&cards[1].children[1], Child::Worktree(w) if w.id == "fix" && w.nested));
        // A parent that is gone, or is no main checkout of this repository, falls back to the first card.
        store.set_parent(&mk(), "fix", "nowhere", 2);
        let cards = build_with(&store);
        assert!(matches!(&cards[0].children[1], Child::Worktree(w) if w.id == "fix"));
        // A worktree made from another worktree's menu follows that one's parent.
        store.set_parent(&mk(), "fix", "fix2", 3);
        store.set_parent(&mk(), "fix2", "second", 3);
        let cards = build_with(&store);
        assert!(matches!(&cards[1].children[1], Child::Worktree(w) if w.id == "fix"));
        // A loop of parents ends at the first card.
        store.set_parent(&mk(), "fix2", "fix", 4);
        let cards = build_with(&store);
        assert!(matches!(&cards[0].children[1], Child::Worktree(w) if w.id == "fix"));
    }

    #[test]
    fn a_worktree_without_its_main_checkout_stays_alone() {
        let m = machine(vec![space(
            "fix",
            "/w/fix",
            vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
        )]);
        let cards = cards_of(&m, &repo_git, false);
        assert_eq!(cards.len(), 1);
        assert!(!cards[0].nested);
        // Alone, it names its repository.
        assert_eq!(cards[0].git_line.as_deref(), Some("repo · fix-1"));
    }

    /// Builds the cards of one machine with a store, the machine's own answer about which spaces are gone, and git's
    /// answers (only the main checkout answers: the worktree folder was deleted).
    fn cards_with_gone(m: &Machine, store: &Store, gone: &[&str]) -> Vec<Card> {
        let unseen = Unseen::new();
        let only_main = |folder: &str| (folder == "/w/repo").then(|| facts(folder, "main", None));
        let gone = |id: &str| gone.contains(&id);
        build(&Inputs {
            machine: m,
            store,
            unseen: &unseen,
            commanders: &Commanders::default(),
            git: &only_main,
            gone: &gone,
            now_ms: 100_000,
            only_needs: false,
        })
    }

    #[test]
    fn a_deleted_worktree_keeps_its_place_and_is_marked_missing() {
        let m = machine(vec![
            space(
                "repo",
                "/w/repo",
                vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
            ),
            space(
                "fix",
                "/w/fix",
                vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
            ),
        ]);
        let mut store = Store::empty(None);
        store.set_worktree_memory(
            &mk(),
            "fix",
            worktree_memory_of(&facts("/w/fix", "fix-1", Some("fix"))),
            1,
        );
        // The machine said the folder is gone: the card stays inside its main checkout's card, marked missing.
        let cards = cards_with_gone(&m, &store, &["fix"]);
        assert_eq!(cards.len(), 1, "it is not a first-level card");
        let [Child::Tab(_), Child::Worktree(w)] = cards[0].children.as_slice() else {
            panic!(
                "the worktree hangs in the main checkout: {:?}",
                cards[0].children
            )
        };
        assert!(w.id == "fix" && w.nested && w.is_worktree && w.missing);
        assert!(!cards[0].missing);
        // Nobody said so yet (the check has not answered, or it failed): the card is a plain one, as before.
        let unknown = cards_with_gone(&m, &store, &[]);
        assert_eq!(unknown.len(), 2);
        assert!(unknown.iter().all(|c| !c.missing && !c.nested));
        // A space that was never seen as a worktree is not turned into one by a "gone" answer.
        let plain = cards_with_gone(&m, &Store::empty(None), &["fix"]);
        assert_eq!(plain.len(), 2);
        assert!(plain.iter().all(|c| !c.missing && !c.nested));
    }

    #[test]
    fn a_deleted_worktree_without_its_main_checkout_stays_a_grey_card() {
        let m = machine(vec![space(
            "fix",
            "/w/fix",
            vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
        )]);
        let mut store = Store::empty(None);
        store.set_worktree_memory(
            &mk(),
            "fix",
            worktree_memory_of(&facts("/w/fix", "fix-1", Some("fix"))),
            1,
        );
        let cards = cards_with_gone(&m, &store, &["fix"]);
        assert_eq!(cards.len(), 1);
        assert!(cards[0].missing && cards[0].is_worktree && !cards[0].nested);
        // Like a living worktree, it names its repository and its branch from what was remembered.
        assert_eq!(cards[0].git_line.as_deref(), Some("repo · fix-1"));
    }

    #[test]
    fn a_worktree_memory_gives_back_the_facts_it_was_made_from() {
        let tree = facts("/w/fix/src", "fix-1", Some("fix"));
        let memory = worktree_memory_of(&tree).expect("a linked worktree is remembered");
        // The folder of the card is the worktree's own top, whatever pane folder git was asked about.
        let back = remembered_facts(&memory);
        assert_eq!(back.top, "/w/fix");
        assert!(back.is_worktree());
        assert_eq!((back.branch.as_str(), back.detached), ("fix-1", false));
        assert_eq!(back.main_checkout().as_deref(), Some("/w/repo"));
        // A main checkout is not remembered: only worktrees can go missing.
        assert_eq!(worktree_memory_of(&facts("/w/repo", "main", None)), None);
    }

    #[test]
    fn a_worktrees_tabs_follow_the_saved_order() {
        let mut fix = space("fix", "/w/fix", Vec::new());
        // Two tabs of the worktree, one pane each.
        fix.tabs = vec![
            tab(
                "fix-t1",
                vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
            ),
            tab(
                "fix-t2",
                vec![pane("t4", "pi", AgentStatus::Idle, "/w/fix")],
            ),
        ];
        let m = machine(vec![
            space(
                "repo",
                "/w/repo",
                vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
            ),
            fix,
        ]);
        let mut store = Store::empty(None);
        // The order of the worktree's own tabs is kept under the worktree's space id.
        store.set_tab_order(&mk(), "fix", vec![tab_key("fix-t2"), tab_key("fix-t1")], 1);
        let unseen = Unseen::new();
        let cards = build(&Inputs {
            machine: &m,
            store: &store,
            unseen: &unseen,
            commanders: &Commanders::default(),
            git: &repo_git,
            gone: &|_| false,
            now_ms: 0,
            only_needs: false,
        });
        let Child::Worktree(kid) = &cards[0].children[1] else {
            panic!("the worktree is the second child");
        };
        let keys: Vec<String> = kid.children.iter().map(Child::key).collect();
        assert_eq!(keys, vec![tab_key("fix-t2"), tab_key("fix-t1")]);
    }

    #[test]
    fn the_first_pane_of_a_workspace_follows_the_saved_tab_order() {
        let mut two = space("w", "/w/w", Vec::new());
        two.tabs = vec![
            tab(
                "w-t1",
                vec![
                    pane("t1", "pi", AgentStatus::Idle, "/w/w"),
                    pane("t2", "pi", AgentStatus::Idle, "/w/w"),
                ],
            ),
            tab("w-t2", vec![pane("t3", "pi", AgentStatus::Idle, "/w/w")]),
        ];
        let mut store = Store::empty(None);
        // No saved order: the core's, so the first row of the first tab group.
        assert_eq!(first_pane(&two, &store, &mk()), Some(k("t1")));
        // The person moved the second tab group to the top (a worktree key in the same order is not a tab).
        store.set_tab_order(
            &mk(),
            "w",
            vec![tab_key("w-t2"), worktree_key("fix"), tab_key("w-t1")],
            1,
        );
        assert_eq!(first_pane(&two, &store, &mk()), Some(k("t3")));
        // A workspace with no pane has no first pane.
        assert_eq!(
            first_pane(&space("e", "/w/e", Vec::new()), &store, &mk()),
            None
        );
    }

    #[test]
    fn a_closed_pane_hands_over_to_its_siblings_then_its_workspace_then_nobody() {
        let store = Store::empty(None);
        let mut two = space("w", "/w/w", Vec::new());
        two.tabs = vec![
            tab(
                "w-t1",
                vec![
                    pane("t1", "pi", AgentStatus::Idle, "/w/w"),
                    pane("t2", "pi", AgentStatus::Idle, "/w/w"),
                    pane("t3", "pi", AgentStatus::Idle, "/w/w"),
                ],
            ),
            tab("w-t2", vec![pane("t4", "pi", AgentStatus::Idle, "/w/w")]),
        ];
        // The keys of panes given by the core's addresses of their terminals.
        let order = |names: &[&str]| names.iter().map(|n| k(n)).collect::<Vec<_>>();
        // A child pane (t3 of three in its tab group) hands over to the sibling before it, t2, not to the first, t1.
        let owned = order(&["t1", "t2", "t4"]);
        let alive: HashSet<&str> = owned.iter().map(String::as_str).collect();
        assert_eq!(
            after_close(
                &order(&["t1", "t2", "t3"]),
                &k("t3"),
                &alive,
                Some(&two),
                &store,
                &mk()
            ),
            Some(k("t2"))
        );
        // The first child pane has none before it: the one after it.
        let owned = order(&["t2", "t3", "t4"]);
        let alive: HashSet<&str> = owned.iter().map(String::as_str).collect();
        assert_eq!(
            after_close(
                &order(&["t1", "t2", "t3"]),
                &k("t1"),
                &alive,
                Some(&two),
                &store,
                &mk()
            ),
            Some(k("t2"))
        );
        // The pane that was alone in its tab group (t4) hands over to the first pane of the workspace.
        let owned = order(&["t1", "t2", "t3"]);
        let alive: HashSet<&str> = owned.iter().map(String::as_str).collect();
        assert_eq!(
            after_close(&order(&["t4"]), &k("t4"), &alive, Some(&two), &store, &mk()),
            Some(k("t1"))
        );
        // The last pane of a workspace (a worktree's too) leaves nothing to choose.
        let none: HashSet<&str> = HashSet::new();
        assert_eq!(
            after_close(&order(&["t4"]), &k("t4"), &none, None, &store, &mk()),
            None
        );
        // A workspace that is still there but holds no pane leaves nothing to choose either.
        let empty = space("e", "/w/e", Vec::new());
        assert_eq!(
            after_close(
                &order(&["t9"]),
                &k("t9"),
                &none,
                Some(&empty),
                &store,
                &mk()
            ),
            None
        );
    }

    #[test]
    fn children_follow_the_saved_order() {
        let m = machine(vec![
            space(
                "repo",
                "/w/repo",
                vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
            ),
            space(
                "fix",
                "/w/fix",
                vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
            ),
        ]);
        let mut store = Store::empty(None);
        let unseen = Unseen::new();
        let build_now = |store: &Store| {
            build(&Inputs {
                machine: &m,
                store,
                unseen: &unseen,
                commanders: &Commanders::default(),
                git: &repo_git,
                gone: &|_| false,
                now_ms: 0,
                only_needs: false,
            })
        };
        let keys = |cards: &[Card]| cards[0].children.iter().map(Child::key).collect::<Vec<_>>();
        assert_eq!(
            keys(&build_now(&store)),
            vec![tab_key("repo-t1"), worktree_key("fix")]
        );
        // The worktree moved in front of the tab.
        store.set_tab_order(
            &mk(),
            "repo",
            vec![worktree_key("fix"), tab_key("repo-t1")],
            1,
        );
        assert_eq!(
            keys(&build_now(&store)),
            vec![worktree_key("fix"), tab_key("repo-t1")]
        );
        // First-level cards follow the saved order of spaces.
        let two = machine(vec![
            space("a", "", vec![pane("t1", "pi", AgentStatus::Idle, "")]),
            space("b", "", vec![pane("t2", "pi", AgentStatus::Idle, "")]),
        ]);
        let mut store = Store::empty(None);
        store.set_space_order(&mk(), vec!["b".into(), "a".into()]);
        let cards = build(&Inputs {
            machine: &two,
            store: &store,
            unseen: &unseen,
            commanders: &Commanders::default(),
            git: &|_| None,
            gone: &|_| false,
            now_ms: 0,
            only_needs: false,
        });
        assert_eq!(
            cards.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a"]
        );
    }

    #[test]
    fn the_filter_keeps_only_what_needs_you() {
        let m = machine(vec![
            space(
                "a",
                "",
                vec![
                    pane("t1", "pi", AgentStatus::Blocked, ""),
                    pane("t2", "pi", AgentStatus::Working, ""),
                    pane("t3", SHELL_AGENT, AgentStatus::Unknown, ""),
                ],
            ),
            space("b", "", vec![pane("t4", "pi", AgentStatus::Working, "")]),
        ]);
        let cards = cards_of(&m, &|_| None, true);
        assert_eq!(cards.len(), 1);
        let rows: Vec<&str> = cards[0].rows().iter().map(|r| r.key.as_str()).collect();
        assert_eq!(rows, vec![k("t1").as_str()]);
        // Without the filter everything is there.
        assert_eq!(cards_of(&m, &|_| None, false).len(), 2);
    }

    #[test]
    fn the_line_of_a_card_ends_at_what_is_chosen_in_it() {
        let mut c = card(
            "a",
            vec![
                vec![row("t1", None, 0), row("t2", None, 0)],
                vec![row("t3", None, 0)],
            ],
        );
        let mut kid = card("w", vec![vec![row("t4", None, 0)]]);
        kid.nested = true;
        c.children.push(Child::Worktree(Box::new(kid)));
        assert_eq!(c.line_end(Some("t2"), Some("a")), Some((0, 2)));
        assert_eq!(c.line_end(Some("t3"), Some("a")), Some((1, 1)));
        // The line passes what is above the chosen row, the branch line and the divider of its own tab included.
        let first = c.line_end(Some("t1"), Some("a")).unwrap();
        assert!((0, 0) < first);
        assert!((1, 0) < c.line_end(Some("t3"), Some("a")).unwrap());
        assert!((1, 0) >= first);
        // A pane inside a worktree: the parent's line runs to the worktree's card (its own line goes on from there).
        assert_eq!(c.line_end(Some("t4"), Some("w")), Some((2, 1)));
        // A worktree chosen with no pane of the card.
        assert_eq!(c.line_end(None, Some("w")), Some((2, 1)));
        // Nothing of this card is chosen.
        assert_eq!(c.line_end(Some("t9"), Some("b")), None);
        assert_eq!(c.line_end(None, None), None);
    }

    #[test]
    fn a_card_takes_the_worst_level_of_its_panes() {
        let c = card(
            "a",
            vec![
                vec![row("t1", Some(Level::Working), 0), row("t2", None, 0)],
                vec![row("t3", Some(Level::Needs), 0)],
            ],
        );
        assert_eq!(c.level(), Some(Level::Needs));
        assert_eq!(
            c.fold_dots(),
            [Level::Working, Level::Needs].map(Dot::agent)
        );
        assert_eq!(card("b", vec![vec![row("t4", None, 0)]]).level(), None);
    }

    #[test]
    fn a_chosen_card_takes_its_most_urgent_child() {
        let c = card(
            "a",
            vec![
                vec![row("t1", None, 0), row("t2", Some(Level::Working), 0)],
                vec![row("t3", Some(Level::Working), 0)],
                vec![
                    row("t4", Some(Level::Needs), 0),
                    row("t5", Some(Level::Needs), 0),
                ],
            ],
        );
        // The last child is the most urgent; inside it the first pane of the highest rank.
        assert_eq!(c.most_urgent().map(|r| r.key.as_str()), Some("t4"));
        // Equal children: the first one wins, and agents beat shells inside it.
        let tie = card(
            "b",
            vec![
                vec![row("t1", None, 0), row("t2", Some(Level::Working), 0)],
                vec![row("t3", Some(Level::Working), 0)],
            ],
        );
        assert_eq!(tie.most_urgent().map(|r| r.key.as_str()), Some("t2"));
        // Only shells: the first one.
        let shells = card("c", vec![vec![row("t6", None, 0), row("t7", None, 0)]]);
        assert_eq!(shells.most_urgent().map(|r| r.key.as_str()), Some("t6"));
        assert_eq!(card("d", Vec::new()).most_urgent(), None);
    }

    #[test]
    fn a_card_goes_back_to_the_pane_chosen_last() {
        let mut c = card(
            "a",
            vec![
                vec![row("t1", None, 0), row("t2", Some(Level::Working), 0)],
                vec![row("t3", Some(Level::Needs), 0)],
            ],
        );
        // Nothing chosen yet: the most urgent pane, and nothing to name under a folded card.
        assert_eq!(c.remembered(), None);
        assert_eq!(c.target().map(|r| r.key.as_str()), Some("t3"));
        // A pane chosen before wins over the most urgent one.
        c.last_pane = Some("t1".into());
        assert_eq!(c.remembered().map(|r| r.key.as_str()), Some("t1"));
        assert_eq!(c.target().map(|r| r.key.as_str()), Some("t1"));
        // A pane that is gone (or hidden by a filter) is not found: the most urgent one again.
        c.last_pane = Some("t9".into());
        assert_eq!(c.remembered(), None);
        assert_eq!(c.target().map(|r| r.key.as_str()), Some("t3"));
    }

    #[test]
    fn a_pane_belongs_to_its_card_and_to_the_card_its_worktree_hangs_in() {
        let mut main = card("main", vec![vec![row("t1", None, 0)]]);
        let mut tree = card("tree", vec![vec![row("t2", None, 0)]]);
        tree.nested = true;
        main.children.push(Child::Worktree(Box::new(tree)));
        let other = card("other", vec![vec![row("t3", None, 0)]]);
        let cards = vec![main, other];
        assert_eq!(cards_holding(&cards, "t1"), ["main"]);
        // A worktree's pane counts for the worktree and for the card it hangs in, outer card first.
        assert_eq!(cards_holding(&cards, "t2"), ["main", "tree"]);
        assert_eq!(cards_holding(&cards, "t3"), ["other"]);
        assert!(cards_holding(&cards, "t9").is_empty());
        // The card that hangs the worktree can name the worktree's pane as its own.
        let mut first = cards[0].clone();
        first.last_pane = Some("t2".into());
        assert_eq!(first.remembered().map(|r| r.key.as_str()), Some("t2"));
    }

    #[test]
    fn the_urgency_list_puts_what_needs_you_first() {
        let cards = vec![
            card(
                "a",
                vec![vec![
                    row("shell", None, 0),
                    row("rest", Some(Level::Recent), 10),
                    row("work", Some(Level::Working), 0),
                ]],
            ),
            card(
                "b",
                vec![vec![
                    row("ready", Some(Level::Ready), 0),
                    row("need", Some(Level::Needs), 0),
                ]],
            ),
        ];
        let order = keys(&urgent(&cards, None));
        assert_eq!(order, vec!["need", "ready", "work", "rest", "shell"]);
        // Each row carries its space.
        let rows = urgent(&cards, None);
        assert_eq!(
            (rows[0].space.as_str(), rows[0].initial.as_str()),
            ("b", "B")
        );
    }

    #[test]
    fn resting_agents_go_newest_first() {
        let cards = vec![card(
            "a",
            vec![vec![
                row("old", Some(Level::Recent), 5),
                row("none", Some(Level::Recent), 0),
                row("new", Some(Level::Recent), 50),
            ]],
        )];
        assert_eq!(keys(&urgent(&cards, None)), vec!["new", "old", "none"]);
    }

    #[test]
    fn a_held_order_keeps_the_list_still() {
        let cards = vec![card(
            "a",
            vec![vec![
                row("t1", Some(Level::Needs), 0),
                row("t2", Some(Level::Working), 0),
                row("t3", Some(Level::Recent), 0),
            ]],
        )];
        // The list was t3, t2, t1 a moment ago: it stays so even though t1 now needs a person.
        let held = vec!["t3".to_owned(), "t2".to_owned(), "t1".to_owned()];
        assert_eq!(keys(&urgent(&cards, Some(&held))), vec!["t3", "t2", "t1"]);
        // A pane the held order does not know goes to the end; one that is gone is skipped.
        let held = vec!["gone".to_owned(), "t2".to_owned()];
        assert_eq!(keys(&urgent(&cards, Some(&held))), vec!["t2", "t1", "t3"]);
    }

    /// The machine of the tests about commanders: the space `sp` in the main checkout with a pane of its own, an agent of the
    /// commander and the pane `t3`; a worktree the commander made, still empty but for a shell; one of the person's own; and one
    /// of the person's in which an agent of the commander works.
    fn led_machine() -> Machine {
        let directed = |id: &str, cwd: &str| {
            let mut pane = pane(id, "pi", AgentStatus::Working, cwd);
            (pane.labels).insert("dogr.commander".to_owned(), "sp".to_owned());
            pane
        };
        let shell = |id: &str, cwd: &str| pane(id, SHELL_AGENT, AgentStatus::Unknown, cwd);
        let mut home = space("sp", "/w/repo", vec![shell("t1", "/w/repo")]);
        home.tabs
            .push(tab("sp-t2", vec![directed("t2", "/w/repo")]));
        home.tabs.push(tab(
            "sp-t3",
            vec![
                shell("t9", "/w/repo"),
                pane("t3", "dgrm", AgentStatus::Idle, "/w/repo"),
            ],
        ));
        machine(vec![
            home,
            space("sp.w1", "/w/fix", vec![shell("t4", "/w/fix")]),
            space("own", "/w/own", vec![shell("t5", "/w/own")]),
            space("lent", "/w/lent", vec![directed("t6", "/w/lent")]),
        ])
    }

    /// Git's answers for [`led_machine`].
    fn led_git(folder: &str) -> Option<GitFacts> {
        let worktree = folder.strip_prefix("/w/").filter(|name| *name != "repo");
        Some(facts(folder, "b", worktree))
    }

    /// The card of `sp` in [`led_machine`].
    fn led_card(m: &Machine, store: &Store, commanders: &Commanders) -> Card {
        let cards = build(&Inputs {
            machine: m,
            store,
            unseen: &Unseen::new(),
            commanders,
            git: &led_git,
            gone: &|_| false,
            now_ms: 100_000,
            only_needs: false,
        });
        assert_eq!(cards.len(), 1);
        cards.into_iter().next().unwrap()
    }

    /// What the worktrees of a card have to do with its commander, by their ids.
    fn kids(card: &Card) -> Vec<(&str, &Lead)> {
        (card.children.iter())
            .filter_map(|child| match child {
                Child::Worktree(kid) => Some((kid.id.as_str(), &kid.lead)),
                Child::Tab(_) => None,
            })
            .collect()
    }

    #[test]
    fn the_commander_is_the_first_of_its_card() {
        let m = led_machine();
        let mut store = Store::empty(None);
        // Somebody carried a tab group and a worktree above it.
        let order = ["sp-t2", "sp-t3", "sp-t1"].map(tab_key);
        let order = [vec![worktree_key("own")], order.to_vec()].concat();
        store.set_tab_order(&mk(), "sp", order, 1);
        let rows = |card: &Card| -> Vec<String> {
            card.rows().iter().take(4).map(|r| r.key.clone()).collect()
        };
        let led = led_card(&m, &store, &Commanders::claiming(&m, "sp", "t3"));
        assert_eq!(led.lead, Lead::Here);
        // Its tab group goes first with it, and it is the first of that; the rest keeps its order.
        assert_eq!(rows(&led), ["t3", "t9", "t5", "t2"].map(k));
        assert!(led.rows()[0].commander && !led.rows()[1].commander);
        // Folded, it is told among the dots, too (the shells have none).
        let dots: Vec<bool> = led.fold_dots().iter().map(|dot| dot.commander()).collect();
        assert_eq!(dots, [true, false, false]);
        let without = led_card(&m, &store, &Commanders::default());
        assert_eq!(without.lead, Lead::Nobody);
        assert_eq!(rows(&without), ["t5", "t2", "t9", "t3"].map(k));
    }

    #[test]
    fn a_worktree_knows_the_commander_around_it() {
        let m = led_machine();
        let mut store = Store::empty(None);
        let around = |stopped| Lead::Around {
            home: "sp".to_owned(),
            stopped,
        };
        let led = led_card(&m, &store, &Commanders::claiming(&m, "sp", "t3"));
        // The one it made, by its id though no agent is there, and the one it was lent, by its agent.
        let expected = [
            ("sp.w1", &around(false)),
            ("own", &Lead::Beside),
            ("lent", &around(false)),
        ];
        assert_eq!(kids(&led), expected);
        // Folded, the agent in the lent worktree belongs to it like the one in its own space.
        let roles: Vec<Role> = led.fold_dots().iter().map(|dot| dot.role).collect();
        assert_eq!(
            roles,
            [
                Role::Leads("sp"),
                Role::Directed("sp"),
                Role::Directed("sp")
            ]
        );

        // A commander that is not running, in a space that has one.
        store.set_commander(&mk(), "sp", true, 1);
        let stopped = led_card(&m, &store, &Commanders::default());
        assert_eq!(stopped.lead, Lead::Stopped);
        assert_eq!(kids(&stopped)[0], ("sp.w1", &around(true)));
        // Nobody can start it on a machine that is away, so its lines are not drawn.
        let mut away = led_machine();
        away.link = dogr_shell::LinkState::Unreachable;
        let away = led_card(&away, &store, &Commanders::default());
        assert_eq!(away.lead, Lead::Nobody);
        assert_eq!(kids(&away)[0], ("sp.w1", &Lead::Nobody));
    }

    #[test]
    fn a_commander_on_its_way_has_its_place_already() {
        let mut m = led_machine();
        let words = ["node", "/usr/local/bin/dgrm"].map(str::to_owned);
        m.workspaces[0].tabs[2].panes[1].foreground = Some(dogr_shell::Foreground {
            name: None,
            argv: words.to_vec(),
            cwd: None,
            pid: None,
        });
        let mut store = Store::empty(None);
        // In a space without a commander it may be any program with such a name.
        let nobody = led_card(&m, &store, &Commanders::default());
        assert_eq!(nobody.lead, Lead::Nobody);
        store.set_commander(&mk(), "sp", true, 1);
        let starting = led_card(&m, &store, &Commanders::default());
        assert_eq!(starting.lead, Lead::Here);
        assert_eq!(starting.rows()[0].key, k("t3"));
        // It looks like the commander, too, and nothing else of the space does.
        let shown =
            |card: &Card| -> Vec<bool> { card.rows().iter().map(|row| row.commander).collect() };
        assert!(shown(&starting)[0] && shown(&starting)[1..].iter().all(|commander| !commander));
        assert_eq!(starting.rows()[0].title, "Commander");
        assert!(!shown(&nobody).contains(&true));
    }

    #[test]
    fn a_commander_worktree_hangs_inside_its_home_card() {
        // Two workspaces open the same repository; the second holds the commander and makes:
        // (1) a submodule worktree whose git common_dir differs from the home repository,
        // (2) a main-repo worktree, and
        // (3) a brand-new worktree before git has answered yet.
        let m = machine(vec![
            space(
                "first",
                "/w/repo",
                vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
            ),
            space(
                "second",
                "/w/repo",
                vec![pane("t2", "dgrm", AgentStatus::Working, "/w/repo")],
            ),
            space(
                "second.w1",
                "/w/sub-wt",
                vec![pane("t3", "pi", AgentStatus::Working, "/w/sub-wt")],
            ),
            space(
                "second.w2",
                "/w/fix",
                vec![pane("t4", "pi", AgentStatus::Working, "/w/fix")],
            ),
            space(
                "second.w3",
                "/w/pending",
                vec![pane("t5", "pi", AgentStatus::Working, "/w/pending")],
            ),
        ]);
        let git = |folder: &str| match folder {
            "/w/repo" => Some(GitFacts {
                folder: folder.into(),
                top: "/w/repo".into(),
                branch: "main".into(),
                detached: false,
                git_dir: "/w/repo/.git".into(),
                common_dir: "/w/repo/.git".into(),
            }),
            "/w/sub-wt" => Some(GitFacts {
                folder: folder.into(),
                top: "/w/sub-wt".into(),
                branch: "sub-branch".into(),
                detached: false,
                git_dir: "/w/repo/.git/modules/sub/worktrees/sub-wt".into(),
                common_dir: "/w/repo/.git/modules/sub".into(),
            }),
            "/w/fix" => Some(GitFacts {
                folder: folder.into(),
                top: "/w/fix".into(),
                branch: "fix".into(),
                detached: false,
                git_dir: "/w/repo/.git/worktrees/fix".into(),
                common_dir: "/w/repo/.git".into(),
            }),
            _ => None,
        };
        let store = Store::empty(None);
        let unseen = Unseen::new();
        let commanders = Commanders::claiming(&m, "second", "t2");
        let cards = build(&Inputs {
            machine: &m,
            store: &store,
            unseen: &unseen,
            commanders: &commanders,
            git: &git,
            gone: &|_| false,
            now_ms: 100_000,
            only_needs: false,
        });
        assert_eq!(cards.len(), 2, "no commander worktree escapes to top level");
        assert_eq!(cards[0].id, "first");
        assert_eq!(cards[0].children.len(), 1, "first card takes none of them");
        assert_eq!(cards[1].id, "second");
        let nested_kids: Vec<(&str, bool, &Lead)> = cards[1]
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Worktree(kid) => Some((kid.id.as_str(), kid.is_worktree, &kid.lead)),
                Child::Tab(_) => None,
            })
            .collect();
        let around = Lead::Around {
            home: "second".into(),
            stopped: false,
        };
        assert_eq!(
            nested_kids,
            vec![
                ("second.w1", true, &around),
                ("second.w2", true, &around),
                ("second.w3", true, &around),
            ]
        );

        // When the commander's home card is closed, a submodule worktree stays a standalone worktree card.
        let orphan = machine(vec![space(
            "second.w1",
            "/w/sub-wt",
            vec![pane("t3", "pi", AgentStatus::Working, "/w/sub-wt")],
        )]);
        let orphan_cards = cards_of(&orphan, &git, false);
        assert_eq!(orphan_cards.len(), 1);
        assert_eq!(
            (
                orphan_cards[0].id.as_str(),
                orphan_cards[0].nested,
                orphan_cards[0].is_worktree
            ),
            ("second.w1", false, true)
        );
    }

    #[test]
    fn a_commander_without_a_name_is_called_commander() {
        let tab = tab(
            "a",
            vec![pane("t1", SHELL_AGENT, AgentStatus::Unknown, "/w/repo")],
        );
        let name = |alias, commander| pane_name(&tab.panes[0], &tab, alias, commander);
        assert_eq!(name(None, false), "repo");
        assert_eq!(name(None, true), "Commander");
        assert_eq!(name(Some(" "), true), "Commander");
        assert_eq!(name(Some("Boss"), true), "Boss");
        // The person may want the name of the folder.
        assert_eq!(name(Some("repo"), true), "repo");
    }
}
