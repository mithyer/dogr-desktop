//! The workspace area as plain data: what the cards, tab groups and pane rows say, in which order, before any drawing.
//!
//! This follows the iOS app's models (`SpaceLook.swift`, `SpaceChildren.swift`, `SpaceOrder.swift`, `Overview.swift`,
//! `AgentRowText.swift`, `AgentProgram.swift`) written as code without a window, so every rule can be tested: the
//! nesting of linked worktrees under their main checkout, the git line of a card, the title of a pane row, the age
//! text, the urgency list with its held order, the most urgent pane of a card and the dots of a folded card.
//! "Workspace" is the iOS word for a space.

use std::collections::{HashMap, HashSet};

use dogr_hc::git::{GitFacts, askable};
use dogr_hc::programs::{self, Program};
use dogr_hc::world::{AgentStatus, MachineWorld, Pane, SHELL_AGENT, Space, Tab};

use crate::agent_dots::Level;
use crate::model::machine_key;
use crate::store::Store;
use crate::unseen::Unseen;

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
    /// The pane's address (`t7`, `box/t7`).
    pub address: String,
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
    /// The git line without its branch (the repository only, when it is news): what an open card keeps when its only pane
    /// row already shows the branch, see [`Card::echo`].
    pub repo_line: Option<String>,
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
    /// The address of the pane that was chosen last among this card's panes (a worktree's panes included), as the store
    /// keeps it; it may name a pane that is gone, so read it through [`Card::remembered`].
    pub last_pane: Option<String>,
    /// The tab groups and worktrees, in the saved order.
    pub children: Vec<Child>,
}

/// What an open card leaves out because its only pane row already says it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Echo {
    /// The card shows no branch (neither the chosen card's branch line nor the branch part of the git line).
    pub branch: bool,
    /// The card shows no name (its mark and its plus stay).
    pub name: bool,
}

impl Card {
    /// What this card leaves out when it is open, because its one and only pane row says the same (owner, 2026-12-07).
    ///
    /// It applies when the card has exactly one child, a tab with exactly one pane row. A first-level card then drops its
    /// branch when the row shows the same branch, and drops its name too when it equals the row's name (ignoring case). A
    /// card whose folder git knows nothing about keeps both: there is no branch to compare, and a card with neither a name
    /// nor a branch would say nothing. A worktree's card never showed a branch, so only the name rule is left for it: it
    /// drops its name when the row has the same one.
    ///
    /// # Returns
    /// What to leave out; nothing when the card has more than that one row (another tab, a worktree, a second pane).
    // TEST:workspaces[a_card_with_one_row_leaves_out_what_the_row_says, a_worktree_card_with_one_row_leaves_out_only_the_name]
    pub fn echo(&self) -> Echo {
        let [Child::Tab(group)] = self.children.as_slice() else {
            return Echo::default();
        };
        let [row] = group.rows.as_slice() else {
            return Echo::default();
        };
        let same_name = self.title.trim().to_lowercase() == row.title.trim().to_lowercase();
        if self.is_worktree {
            return Echo {
                branch: false,
                name: same_name,
            };
        }
        let same_branch = self.git_branch.as_deref() == Some(row.branch.as_str());
        Echo {
            branch: same_branch,
            name: same_branch && same_name,
        }
    }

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
        self.rows().into_iter().find(|r| r.address == last)
    }

    /// The pane to choose when the card is clicked: the one chosen last, else the most urgent one.
    ///
    /// # Returns
    /// The row, or `None` when the card has no pane.
    // TEST:workspaces[a_card_goes_back_to_the_pane_chosen_last]
    pub fn target(&self) -> Option<&PaneRow> {
        self.remembered().or_else(|| self.most_urgent())
    }

    /// The most urgent level among the card's agents, or `None` when it has none.
    // TEST:workspaces[a_card_takes_the_worst_level_of_its_panes]
    pub fn level(&self) -> Option<Level> {
        self.rows().iter().filter_map(|r| r.level).max()
    }

    /// The levels of the card's agents (worktrees included): the dots of a folded card.
    pub fn fold_levels(&self) -> Vec<Level> {
        self.rows().iter().filter_map(|r| r.level).collect()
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
/// - `address`: the pane's address.
///
/// # Returns
/// The ids, the first-level card first; empty when no card holds the pane.
// TEST:workspaces[a_pane_belongs_to_its_card_and_to_the_card_its_worktree_hangs_in]
pub fn cards_holding(cards: &[Card], address: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for card in cards {
        if card.rows().iter().any(|r| r.address == address) {
            ids.push(card.id.clone());
            for child in &card.children {
                if let Child::Worktree(kid) = child {
                    ids.extend(cards_holding(std::slice::from_ref(&**kid), address));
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
    pub machine: &'a MachineWorld,
    /// Dogr's own names, colours and order.
    pub store: &'a Store,
    /// Which finished turns nobody has seen.
    pub unseen: &'a Unseen,
    /// What git says about a folder (the answer is cloned; `None` when unknown or not a repository).
    pub git: &'a dyn Fn(&str) -> Option<GitFacts>,
    /// The current time, milliseconds since the epoch (for the age text).
    pub now_ms: u64,
    /// Show only the panes that need a person (the filter switch).
    pub only_needs: bool,
}

/// The folder a space lives in, for git: the folder it was made in, else the folder of its first pane.
///
/// # Parameters
/// - `space`: the space.
///
/// # Returns
/// The folder; empty when there is none that git could be asked about.
pub fn space_folder(space: &Space) -> String {
    folder_or_pane(&space.folder, space)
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
pub fn folder_or_pane(own: &str, space: &Space) -> String {
    if askable(own) {
        return own.to_owned();
    }
    space
        .panes()
        .map(|p| p.cwd.as_str())
        .find(|c| askable(c))
        .unwrap_or_default()
        .to_owned()
}

/// Every folder git may be asked about on a machine: the spaces' folders and the panes' folders, once each.
///
/// # Parameters
/// - `machine`: the machine.
pub fn folders_on_screen(machine: &MachineWorld) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for space in &machine.spaces {
        let folders = std::iter::once(space_folder(space))
            .chain(space.panes().map(|p| p.cwd.clone()))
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
/// - `path`: the folder, such as `/Users/ray/code/herdr`.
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
    let label = pane.name.trim();
    if !label.is_empty() {
        return Some(label.to_owned());
    }
    let program = program_name(pane.agent);
    let live = without_program_mark(&clean_title(&pane.title), program, pane.agent);
    let raw = pane.title.trim();
    // The path test looks at the title as the terminal wrote it: cleaning strips a leading `~` or `/` first.
    let telling = !live.is_empty()
        && !is_program_word(&live, program, pane.agent)
        && !looks_like_path_or_prompt(raw)
        && !looks_like_path_or_prompt(&live);
    let tab_name = if tab.named { tab.label.trim() } else { "" };
    let unnamed = is_unnamed_tab(tab_name);
    if telling && (unnamed || is_program_word(tab_name, program, pane.agent)) {
        return Some(live);
    }
    // A tab called after the program adds nothing to the picture either.
    if unnamed || is_program_word(tab_name, program, pane.agent) {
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
    let tail = folder_tail(&pane.cwd);
    if pane.agent != SHELL_AGENT {
        if let Some(title) = agent_title(pane, tab) {
            return title;
        }
        return if tail.is_empty() {
            program_name(pane.agent).to_owned()
        } else {
            tail
        };
    }
    let name = pane.name.trim();
    if !name.is_empty() {
        return name.to_owned();
    }
    if tail.is_empty() {
        "shell".to_owned()
    } else {
        tail
    }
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
    let (repo, branch) = git_parts(title, facts, nested)?;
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

/// The git line without its branch: only the repository, when it tells something the title does not. A card that leaves its
/// branch out because its only pane row says it (see [`Card::echo`]) keeps this much.
///
/// # Parameters
/// - `title`: the card's title; a repository that equals it (ignoring case) is left out.
/// - `facts`: what git says about the space's folder.
/// - `nested`: the card hangs inside its main checkout's card, which already names the repository.
///
/// # Returns
/// The repository name, or `None` when there is nothing unusual to say.
// TEST:workspaces[the_git_line_says_only_what_is_new]
pub fn repo_line(title: &str, facts: Option<&GitFacts>, nested: bool) -> Option<String> {
    let (repo, _) = git_parts(title, facts, nested)?;
    (!repo.is_empty()).then_some(repo)
}

/// The two parts of the git line, each empty when it is left out: the repository and the branch.
///
/// # Parameters
/// - `title`: the card's title.
/// - `facts`: what git says about the space's folder; `None` gives `None`.
/// - `nested`: the card hangs inside its main checkout's card.
fn git_parts(title: &str, facts: Option<&GitFacts>, nested: bool) -> Option<(String, String)> {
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
    Some((repo, branch))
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

/// One pane as a row.
fn make_row(pane: &Pane, tab: &Tab, inputs: &Inputs) -> PaneRow {
    let facts = askable(&pane.cwd)
        .then(|| (inputs.git)(&pane.cwd))
        .flatten();
    let level = inputs.unseen.level(pane);
    PaneRow {
        address: pane.address.clone(),
        agent: pane.agent,
        program: programs::program_of(pane.agent, &pane.command),
        status: inputs.unseen.shown_status(pane),
        level,
        failed: pane.failed,
        title: row_title(pane, tab, inputs.store.pane_alias(&pane.address)),
        branch: branch_line(facts.as_ref()),
        // Only an agent (a row with a status dot) shows a time; a plain shell's right end stays empty, as in herdr-app's
        // agents list and in the iOS app.
        age: level.and_then(|_| age_text(inputs.now_ms, pane.since_ms)),
        since_ms: pane.since_ms,
        folder: pane.cwd.clone(),
    }
}

/// The tab groups of one space (those that still hold a row after the filter).
fn tab_groups(space: &Space, inputs: &Inputs) -> Vec<TabGroup> {
    space
        .tabs
        .iter()
        .filter_map(|tab| {
            let rows: Vec<PaneRow> = tab
                .panes
                .iter()
                .map(|p| make_row(p, tab, inputs))
                .filter(|r| !inputs.only_needs || needs_you(r))
                .collect();
            // Under the filter an empty tab is noise; a tab always has a pane otherwise (the world leaves empty ones out).
            (!rows.is_empty()).then(|| TabGroup {
                id: tab.id.clone(),
                label: tab.label.clone(),
                named: tab.named,
                rows,
            })
        })
        .collect()
}

/// The first pane of a workspace as its card lists it: the first row of the first tab group in the person's order. A
/// worktree is another workspace, so its panes do not count for the card it hangs in.
///
/// # Parameters
/// - `space`: the workspace.
/// - `store`: holds the order of the tab groups the person made.
/// - `key`: the machine's key in the store (see [`machine_key`]).
///
/// # Returns
/// The pane's address; `None` when the workspace holds no pane.
// TEST:workspaces[the_first_pane_of_a_workspace_follows_the_saved_tab_order]
pub fn first_pane(space: &Space, store: &Store, key: &str) -> Option<String> {
    let present: Vec<String> = space
        .tabs
        .iter()
        .filter(|t| !t.panes.is_empty())
        .map(|t| tab_key(&t.id))
        .collect();
    // `tab_order` keeps only the ids that are present, so the worktree keys of a card's order do not get in the way.
    store
        .tab_order(key, &space.id, &present)
        .iter()
        .find_map(|k| space.tabs.iter().find(|t| tab_key(&t.id) == *k))
        .and_then(|t| t.panes.first())
        .map(|p| p.address.clone())
}

/// The pane that is chosen after the chosen pane was closed.
///
/// A pane that shared its tab group with others hands over to its neighbour in the group: the one before it, or the
/// one after it when it was the first (a child pane goes to its siblings).
/// A pane that was alone in its tab group hands over to the first pane of its workspace. When the workspace went with
/// the pane (it was the last one, a worktree's too) there is none, and nothing is chosen.
///
/// # Parameters
/// - `order`: the addresses of the closed pane's tab group before it closed, in the core's order.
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
    space: Option<&Space>,
    store: &Store,
    key: &str,
) -> Option<String> {
    crate::split::near_sibling(order, gone, alive)
        .or_else(|| space.and_then(|space| first_pane(space, store, key)))
}

/// One space as a card, without its worktrees.
fn make_card(space: &Space, facts: Option<&GitFacts>, nested: bool, inputs: &Inputs) -> Card {
    let key = machine_key(inputs.machine);
    // The person's name, else the name the space was first seen with (it does not follow the first pane).
    let title = inputs.store.space_title(key, space);
    Card {
        id: space.id.clone(),
        initial: initial(&title),
        slot: inputs.store.colour_slot(key, &space.id),
        git_line: git_line(&title, facts, nested),
        repo_line: repo_line(&title, facts, nested),
        git_branch: git_branch(facts),
        folder: space_folder(space),
        title,
        nested,
        is_worktree: facts.is_some_and(GitFacts::is_worktree),
        last_pane: inputs.store.last_pane(key, &space.id).map(str::to_owned),
        children: tab_groups(space, inputs)
            .into_iter()
            .map(Child::Tab)
            .collect(),
    }
}

/// Puts the tab groups and worktrees of a card in the person's saved order (the ones it has not seen before go last, in
/// the order they were found).
///
/// # Parameters
/// - `card`: the card whose children are sorted.
/// - `key`: the machine's key in the store.
/// - `inputs`: the store is read from here.
// TEST:workspaces[children_follow_the_saved_order, a_worktrees_tabs_follow_the_saved_order]
fn sort_children(card: &mut Card, key: &str, inputs: &Inputs) {
    let present: Vec<String> = card.children.iter().map(Child::key).collect();
    let saved = inputs.store.tab_order(key, &card.id, &present);
    card.children.sort_by_key(|c| {
        let k = c.key();
        saved.iter().position(|s| *s == k).unwrap_or(usize::MAX)
    });
}

/// The cards of a machine, as the tree mode draws them.
///
/// A linked worktree whose main checkout is also a space of the machine hangs inside the card of that checkout; a
/// worktree whose main checkout is not here stays a card of its own. First-level cards follow the saved order (spaces
/// that were not seen before go last, in the core's order); inside a card the tab groups and worktrees follow their saved
/// order the same way. Under the filter, cards and tabs with no row are left out.
///
/// # Parameters
/// - `inputs`: the machine and everything the rows need.
///
/// # Returns
/// The first-level cards.
// TEST:workspaces[a_worktree_hangs_inside_its_main_checkout, a_worktree_without_its_main_checkout_stays_alone, children_follow_the_saved_order, the_filter_keeps_only_what_needs_you]
pub fn build(inputs: &Inputs) -> Vec<Card> {
    let machine = inputs.machine;
    let key = machine_key(machine);
    let facts: HashMap<&str, Option<GitFacts>> = machine
        .spaces
        .iter()
        .map(|s| {
            let folder = space_folder(s);
            let found = if folder.is_empty() {
                None
            } else {
                (inputs.git)(&folder)
            };
            (s.id.as_str(), found)
        })
        .collect();
    // The repositories that have a main checkout among the spaces.
    let mains: HashSet<&str> = machine
        .spaces
        .iter()
        .filter_map(|s| facts[s.id.as_str()].as_ref())
        .filter(|f| !f.is_worktree())
        .map(|f| f.common_dir.as_str())
        .collect();
    let nested = |space: &Space| {
        facts[space.id.as_str()]
            .as_ref()
            .is_some_and(|f| f.is_worktree() && mains.contains(f.common_dir.as_str()))
    };
    let top: Vec<&Space> = machine.spaces.iter().filter(|s| !nested(s)).collect();
    let present: Vec<String> = top.iter().map(|s| s.id.clone()).collect();
    let order = inputs.store.space_order(key, &present);

    // The first first-level space of each repository takes the worktrees that were not made or opened from a card.
    let mut owner: HashMap<&str, &str> = HashMap::new();
    for space in &top {
        if let Some(f) = facts[space.id.as_str()]
            .as_ref()
            .filter(|f| !f.is_worktree())
        {
            owner
                .entry(f.common_dir.as_str())
                .or_insert(space.id.as_str());
        }
    }

    // The card a worktree hangs in: the card it was made or opened from (Dogr keeps that), when the card is still a main
    // checkout of the same repository; else the first card of the repository. Two cards may hold one repository (for
    // example two workspaces in one folder), and a worktree belongs to the one whose menu made it.
    let owner_of = |worktree: &Space, f: &GitFacts| -> Option<&str> {
        let mut at = worktree.id.as_str();
        // A worktree made from a worktree's menu follows that one's parent: a few steps are enough, and a loop ends.
        for _ in 0..4 {
            let Some(parent) = inputs.store.parent(key, at) else {
                break;
            };
            if let Some(card) = top.iter().find(|s| s.id == parent)
                && facts[card.id.as_str()]
                    .as_ref()
                    .is_some_and(|c| !c.is_worktree() && c.common_dir == f.common_dir)
            {
                return Some(card.id.as_str());
            }
            at = parent;
        }
        owner.get(f.common_dir.as_str()).copied()
    };

    let mut cards = Vec::new();
    for id in order {
        let Some(space) = top.iter().find(|s| s.id == id) else {
            continue;
        };
        let mut card = make_card(space, facts[space.id.as_str()].as_ref(), false, inputs);
        for other in machine.spaces.iter().filter(|s| nested(s)) {
            let Some(f) = facts[other.id.as_str()].as_ref() else {
                continue;
            };
            if owner_of(other, f) == Some(space.id.as_str()) {
                let mut kid = make_card(other, Some(f), true, inputs);
                sort_children(&mut kid, key, inputs);
                if !kid.children.is_empty() || !inputs.only_needs {
                    card.children.push(Child::Worktree(Box::new(kid)));
                }
            }
        }
        // Tab groups and worktrees share one saved order.
        sort_children(&mut card, key, inputs);
        if !card.children.is_empty() {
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
    /// The title of its space (the row says where the pane lives, since no card is drawn).
    pub space_title: String,
    /// The letter of the space's colour square.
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
/// - `held`: the addresses in the order the list had a moment ago. While it is given the list keeps that order (a pane it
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
                .partition(|r| place.contains_key(r.row.address.as_str()));
            known.sort_by_key(|r| place[r.row.address.as_str()]);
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
                        space_title: card.title.clone(),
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

/// The addresses of the rows in the order given, for the held order.
///
/// # Parameters
/// - `rows`: the urgency list.
pub fn addresses(rows: &[UrgentRow]) -> Vec<String> {
    rows.iter().map(|r| r.row.address.clone()).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use dogr_hc::git::GitFacts;
    use dogr_hc::world::{AgentStatus, MachineWorld, Pane, SHELL_AGENT, Space, Tab};

    use super::{
        Card, Child, Echo, Inputs, PaneRow, addresses, after_close, age_text, agent_title,
        branch_line, build, cards_holding, exact_age_text, first_pane, folder_tail, git_branch,
        git_line, initial, program_name, row_title, space_count, tab_key, urgent, worktree_key,
    };
    use crate::agent_dots::Level;
    use crate::store::Store;
    use crate::unseen::Unseen;

    /// A pane with an agent and a status; `cwd` is where it is.
    fn pane(address: &str, agent: &'static str, status: AgentStatus, cwd: &str) -> Pane {
        Pane {
            address: address.into(),
            agent,
            status,
            failed: false,
            cwd: cwd.into(),
            name: String::new(),
            title: String::new(),
            command: String::new(),
            since_ms: 0,
            cols: 0,
            rows: 0,
        }
    }

    /// A tab that holds these panes.
    fn tab(id: &str, panes: Vec<Pane>) -> Tab {
        Tab {
            id: id.into(),
            label: id.into(),
            named: false,
            panes,
        }
    }

    /// A space of one tab with these panes, made in `folder`.
    fn space(id: &str, folder: &str, panes: Vec<Pane>) -> Space {
        Space {
            id: id.into(),
            label: id.into(),
            named: true,
            folder: folder.into(),
            tabs: vec![tab(&format!("{id}-t1"), panes)],
        }
    }

    /// A machine (this computer) with these spaces.
    fn machine(spaces: Vec<Space>) -> MachineWorld {
        MachineWorld {
            name: None,
            display: "here".into(),
            info: None,
            spaces,
        }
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
        m: &MachineWorld,
        git: &dyn Fn(&str) -> Option<GitFacts>,
        only_needs: bool,
    ) -> Vec<Card> {
        let store = Store::empty(None);
        let unseen = Unseen::new();
        build(&Inputs {
            machine: m,
            store: &store,
            unseen: &unseen,
            git,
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
        assert_eq!(folder_tail("/Users/ray/code/herdr"), "herdr");
        assert_eq!(folder_tail("/Users/ray/code/herdr/"), "herdr");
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
        p.title = "✳ Fix the login bug".into();
        assert_eq!(agent_title(&p, &t).as_deref(), Some("Fix the login bug"));
        // A mark and the program's name in front are dropped.
        p.title = "claude - Fix the login bug".into();
        assert_eq!(agent_title(&p, &t).as_deref(), Some("Fix the login bug"));
        // A named tab wins over the live title.
        let named = Tab {
            id: "2".into(),
            label: "build".into(),
            named: true,
            panes: Vec::new(),
        };
        assert_eq!(agent_title(&p, &named).as_deref(), Some("build"));
        // A name given to the pane wins over everything.
        p.name = "review".into();
        assert_eq!(agent_title(&p, &named).as_deref(), Some("review"));
    }

    #[test]
    fn a_title_that_tells_nothing_is_not_used() {
        let t = tab("1", Vec::new());
        let mut p = pane("t1", "claude", AgentStatus::Idle, "/w/repo");
        // Only the program's name.
        p.title = "claude".into();
        assert_eq!(agent_title(&p, &t), None);
        // A folder or a prompt is not a title.
        p.title = "~/code/herdr".into();
        assert_eq!(agent_title(&p, &t), None);
        p.title = "ray@mac".into();
        assert_eq!(agent_title(&p, &t), None);
        // A tab named after the program says nothing either.
        let same = Tab {
            id: "3".into(),
            label: "Claude".into(),
            named: true,
            panes: Vec::new(),
        };
        assert_eq!(agent_title(&p, &same), None);
    }

    #[test]
    fn a_program_name_in_a_title_tells_nothing() {
        let t = tab("1", Vec::new());
        let mut p = pane("t1", "claude", AgentStatus::Idle, "/w/repo");
        // The table's name for the program, as the program often writes it in its title.
        p.title = "Claude Code".into();
        assert_eq!(agent_title(&p, &t), None);
        p.title = "Claude Code - Fix the login bug".into();
        assert_eq!(agent_title(&p, &t).as_deref(), Some("Fix the login bug"));
        // A tab called after the program (its name or its key) adds nothing either.
        for label in ["Claude Code", "claude"] {
            let named = Tab {
                id: "2".into(),
                label: label.into(),
                named: true,
                panes: Vec::new(),
            };
            p.title = String::new();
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
        p.title = "Fix".into();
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
        let mut p = pane("t1", SHELL_AGENT, AgentStatus::Unknown, "/Users/ray");
        p.title = "ray@mac: ~".into();
        assert_eq!(row_title(&p, &t, None), "ray");
        p.name = "logs".into();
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

    /// Git answers for a main checkout `/w/repo` on `main`, a second checkout `/w/main` on `main` and the worktree `/w/fix`.
    fn echo_git(folder: &str) -> Option<GitFacts> {
        match folder {
            "/w/fix" => Some(facts(folder, "fix-1", Some("fix"))),
            "/w/dev" => Some(facts(folder, "dev", None)),
            _ => Some(facts(folder, "main", None)),
        }
    }

    #[test]
    fn a_card_with_one_row_leaves_out_what_the_row_says() {
        // One tab, one pane: the row shows the folder's name and the branch `main`, so the card drops its branch; its name
        // is the row's name too, so it drops that as well.
        let m = machine(vec![space(
            "repo",
            "/w/repo",
            vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
        )]);
        let cards = cards_of(&m, &echo_git, false);
        assert_eq!(
            cards[0].echo(),
            Echo {
                branch: true,
                name: true
            }
        );
        // A name of its own keeps the name but not the branch.
        let mut named = space(
            "mine",
            "/w/repo",
            vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
        );
        named.label = "My project".into();
        let cards = cards_of(&machine(vec![named]), &echo_git, false);
        assert_eq!(
            cards[0].echo(),
            Echo {
                branch: true,
                name: false
            }
        );
        // The repository is news under that name, and it is what is left of the git line without the branch.
        assert_eq!(cards[0].repo_line.as_deref(), Some("repo"));
        // The case of the name does not matter.
        let mut loud = space(
            "loud",
            "/w/repo",
            vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
        );
        loud.label = "REPO".into();
        let cards = cards_of(&machine(vec![loud]), &echo_git, false);
        assert!(cards[0].echo().name);
        // A second pane, a second tab or a worktree: the row does not stand for the card, everything stays.
        let two_panes = machine(vec![space(
            "repo",
            "/w/repo",
            vec![
                pane("t1", "pi", AgentStatus::Idle, "/w/repo"),
                pane("t2", "pi", AgentStatus::Idle, "/w/repo"),
            ],
        )]);
        assert_eq!(
            cards_of(&two_panes, &echo_git, false)[0].echo(),
            Echo::default()
        );
        let mut two_tabs = space(
            "repo",
            "/w/repo",
            vec![pane("t1", "pi", AgentStatus::Idle, "/w/repo")],
        );
        two_tabs.tabs.push(tab(
            "repo-t2",
            vec![pane("t2", "pi", AgentStatus::Idle, "/w/repo")],
        ));
        assert_eq!(
            cards_of(&machine(vec![two_tabs]), &echo_git, false)[0].echo(),
            Echo::default()
        );
        let with_worktree = machine(vec![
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
        assert_eq!(
            cards_of(&with_worktree, &repo_git, false)[0].echo(),
            Echo::default()
        );
        // A row on another branch than the card (the pane went somewhere else) is not an echo.
        let moved = machine(vec![space(
            "repo",
            "/w/repo",
            vec![pane("t1", "pi", AgentStatus::Idle, "/w/dev")],
        )]);
        assert_eq!(
            cards_of(&moved, &echo_git, false)[0].echo(),
            Echo::default()
        );
        // A folder git knows nothing about has no branch to compare: the card keeps both.
        let no_git = machine(vec![space(
            "notes",
            "/w/notes",
            vec![pane("t1", "pi", AgentStatus::Idle, "/w/notes")],
        )]);
        assert_eq!(
            cards_of(&no_git, &|_| None, false)[0].echo(),
            Echo::default()
        );
        // The repository part of the git line is kept apart for a card that drops its branch; here the repository is the
        // card's own name, so there is nothing to say.
        let cards = cards_of(&m, &echo_git, false);
        assert_eq!(cards[0].repo_line, None);
    }

    #[test]
    fn a_worktree_card_with_one_row_leaves_out_only_the_name() {
        // The worktree card `fix` with one pane in its folder `/w/fix`: the row is named `fix` too, so the name goes; the
        // card never showed a branch, so nothing else changes.
        let m = machine(vec![
            space(
                "repo",
                "/w/repo",
                vec![
                    pane("t1", "pi", AgentStatus::Idle, "/w/repo"),
                    pane("t2", "pi", AgentStatus::Idle, "/w/repo"),
                ],
            ),
            space(
                "fix",
                "/w/fix",
                vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
            ),
        ]);
        let cards = cards_of(&m, &repo_git, false);
        let Child::Worktree(wt) = &cards[0].children[1] else {
            panic!("the worktree is a child");
        };
        assert_eq!(
            wt.echo(),
            Echo {
                branch: false,
                name: true
            }
        );
        // The main card has two panes in one tab: no echo for it.
        assert_eq!(cards[0].echo(), Echo::default());
        // A worktree whose row has another name keeps the name.
        let other = machine(vec![
            space(
                "repo",
                "/w/repo",
                vec![
                    pane("t1", "pi", AgentStatus::Idle, "/w/repo"),
                    pane("t2", "pi", AgentStatus::Idle, "/w/repo"),
                ],
            ),
            space(
                "feature login",
                "/w/fix",
                vec![pane("t3", "pi", AgentStatus::Idle, "/w/fix")],
            ),
        ]);
        let cards = cards_of(&other, &repo_git, false);
        let Child::Worktree(wt) = &cards[0].children[1] else {
            panic!("the worktree is a child");
        };
        assert_eq!(wt.echo(), Echo::default());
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
        // Without any worktree an empty main card is not drawn at all.
        let alone = machine(vec![{
            let mut main = space("repo", "/w/repo", Vec::new());
            main.tabs.clear();
            main
        }]);
        assert!(cards_of(&alone, &repo_git, false).is_empty());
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
        store.set_parent("", "fix", "second", 1);
        let unseen = Unseen::new();
        let build_with = |store: &Store| {
            build(&Inputs {
                machine: &m,
                store,
                unseen: &unseen,
                git: &repo_git,
                now_ms: 100_000,
                only_needs: false,
            })
        };
        let cards = build_with(&store);
        assert_eq!(cards[0].children.len(), 1);
        assert!(matches!(&cards[1].children[1], Child::Worktree(w) if w.id == "fix" && w.nested));
        // A parent that is gone, or is no main checkout of this repository, falls back to the first card.
        store.set_parent("", "fix", "nowhere", 2);
        let cards = build_with(&store);
        assert!(matches!(&cards[0].children[1], Child::Worktree(w) if w.id == "fix"));
        // A worktree made from another worktree's menu follows that one's parent.
        store.set_parent("", "fix", "fix2", 3);
        store.set_parent("", "fix2", "second", 3);
        let cards = build_with(&store);
        assert!(matches!(&cards[1].children[1], Child::Worktree(w) if w.id == "fix"));
        // A loop of parents ends at the first card.
        store.set_parent("", "fix2", "fix", 4);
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
        store.set_tab_order("", "fix", vec![tab_key("fix-t2"), tab_key("fix-t1")], 1);
        let unseen = Unseen::new();
        let cards = build(&Inputs {
            machine: &m,
            store: &store,
            unseen: &unseen,
            git: &repo_git,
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
        assert_eq!(first_pane(&two, &store, ""), Some("t1".to_owned()));
        // The person moved the second tab group to the top (a worktree key in the same order is not a tab).
        store.set_tab_order(
            "",
            "w",
            vec![tab_key("w-t2"), worktree_key("fix"), tab_key("w-t1")],
            1,
        );
        assert_eq!(first_pane(&two, &store, ""), Some("t3".to_owned()));
        // A workspace with no pane has no first pane.
        assert_eq!(
            first_pane(&space("e", "/w/e", Vec::new()), &store, ""),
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
        let order = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        // A child pane (t3 of three in its tab group) hands over to the sibling before it, t2, not to the first, t1.
        let alive: HashSet<&str> = ["t1", "t2", "t4"].into_iter().collect();
        assert_eq!(
            after_close(
                &order(&["t1", "t2", "t3"]),
                "t3",
                &alive,
                Some(&two),
                &store,
                ""
            ),
            Some("t2".to_owned())
        );
        // The first child pane has none before it: the one after it.
        let alive: HashSet<&str> = ["t2", "t3", "t4"].into_iter().collect();
        assert_eq!(
            after_close(
                &order(&["t1", "t2", "t3"]),
                "t1",
                &alive,
                Some(&two),
                &store,
                ""
            ),
            Some("t2".to_owned())
        );
        // The pane that was alone in its tab group (t4) hands over to the first pane of the workspace.
        let alive: HashSet<&str> = ["t1", "t2", "t3"].into_iter().collect();
        assert_eq!(
            after_close(&order(&["t4"]), "t4", &alive, Some(&two), &store, ""),
            Some("t1".to_owned())
        );
        // The last pane of a workspace (a worktree's too) leaves nothing to choose.
        let none: HashSet<&str> = HashSet::new();
        assert_eq!(
            after_close(&order(&["t4"]), "t4", &none, None, &store, ""),
            None
        );
        // A workspace that is still there but holds no pane leaves nothing to choose either.
        let empty = space("e", "/w/e", Vec::new());
        assert_eq!(
            after_close(&order(&["t9"]), "t9", &none, Some(&empty), &store, ""),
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
                git: &repo_git,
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
        store.set_tab_order("", "repo", vec![worktree_key("fix"), tab_key("repo-t1")], 1);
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
        store.set_space_order("", vec!["b".into(), "a".into()]);
        let cards = build(&Inputs {
            machine: &two,
            store: &store,
            unseen: &unseen,
            git: &|_| None,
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
        let rows: Vec<&str> = cards[0].rows().iter().map(|r| r.address.as_str()).collect();
        assert_eq!(rows, vec!["t1"]);
        // Without the filter everything is there.
        assert_eq!(cards_of(&m, &|_| None, false).len(), 2);
    }

    /// A row for the tests of ranking.
    fn row(address: &str, level: Option<Level>, since_ms: u64) -> PaneRow {
        PaneRow {
            address: address.into(),
            agent: if level.is_some() { "pi" } else { SHELL_AGENT },
            program: super::programs::program_of(
                if level.is_some() { "pi" } else { SHELL_AGENT },
                "",
            ),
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

    /// A card whose children are tab groups with these rows.
    fn card(id: &str, tabs: Vec<Vec<PaneRow>>) -> Card {
        Card {
            id: id.into(),
            title: id.into(),
            initial: initial(id),
            slot: 0,
            git_line: None,
            repo_line: None,
            git_branch: None,
            folder: String::new(),
            nested: false,
            is_worktree: false,
            last_pane: None,
            children: tabs
                .into_iter()
                .enumerate()
                .map(|(n, rows)| {
                    Child::Tab(super::TabGroup {
                        id: format!("{id}{n}"),
                        label: n.to_string(),
                        named: false,
                        rows,
                    })
                })
                .collect(),
        }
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
        assert_eq!(c.fold_levels(), vec![Level::Working, Level::Needs]);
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
        assert_eq!(c.most_urgent().map(|r| r.address.as_str()), Some("t4"));
        // Equal children: the first one wins, and agents beat shells inside it.
        let tie = card(
            "b",
            vec![
                vec![row("t1", None, 0), row("t2", Some(Level::Working), 0)],
                vec![row("t3", Some(Level::Working), 0)],
            ],
        );
        assert_eq!(tie.most_urgent().map(|r| r.address.as_str()), Some("t2"));
        // Only shells: the first one.
        let shells = card("c", vec![vec![row("t6", None, 0), row("t7", None, 0)]]);
        assert_eq!(shells.most_urgent().map(|r| r.address.as_str()), Some("t6"));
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
        assert_eq!(c.target().map(|r| r.address.as_str()), Some("t3"));
        // A pane chosen before wins over the most urgent one.
        c.last_pane = Some("t1".into());
        assert_eq!(c.remembered().map(|r| r.address.as_str()), Some("t1"));
        assert_eq!(c.target().map(|r| r.address.as_str()), Some("t1"));
        // A pane that is gone (or hidden by a filter) is not found: the most urgent one again.
        c.last_pane = Some("t9".into());
        assert_eq!(c.remembered(), None);
        assert_eq!(c.target().map(|r| r.address.as_str()), Some("t3"));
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
        assert_eq!(first.remembered().map(|r| r.address.as_str()), Some("t2"));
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
        let order = addresses(&urgent(&cards, None));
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
        assert_eq!(addresses(&urgent(&cards, None)), vec!["new", "old", "none"]);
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
        assert_eq!(
            addresses(&urgent(&cards, Some(&held))),
            vec!["t3", "t2", "t1"]
        );
        // A pane the held order does not know goes to the end; one that is gone is skipped.
        let held = vec!["gone".to_owned(), "t2".to_owned()];
        assert_eq!(
            addresses(&urgent(&cards, Some(&held))),
            vec!["t2", "t1", "t3"]
        );
    }
}
