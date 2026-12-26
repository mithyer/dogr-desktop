//! The "go to" page of the search panel as plain data: which things a person can jump to, and in which order a typed
//! text puts them.
//!
//! The things are the machines, the workspaces (worktrees too), the named tabs, every pane (an agent when a coding
//! agent runs in it), and the quick commands of the terminal bar (`lazygit`, `yazi`, the ones a person added). They are read from the cards that the workspace column already builds
//! ([`crate::workspaces::Card`]), so a jump goes where the card's own row would go. Nothing here knows about a window,
//! so every rule can be tested.
//!
//! Matching is fuzzy: the letters of a word must appear in order, and the closer the match (the whole text, the start of
//! the text, the start of a word, a plain piece, scattered letters) the higher it ranks. Every word must match
//! something. A word that names a kind of thing (`agent`, `pane`, `tab`, `space`...) is not searched for: it puts that
//! kind in front instead, so `agent fix` lists the agents that match `fix` first and the other things after them.

use crate::agent_dots::Level;
use crate::quick::QuickCommand;
use crate::workspaces::{Card, Child, NO_BRANCH, PaneRow, TabGroup};
use dogr_hc::facts::AgentStatus;
use dogr_hc::programs::{self, Program};

/// How many hits the list keeps; more would only be scrolled past.
pub const HIT_LIMIT: usize = 60;

/// The best score a match of letters that are only in order can have. A plain piece of the text scores at least 70 (a
/// hundred, less at most 30 for a long text), so even a long word spread over a text never beats a piece that is there
/// whole.
const SCATTERED_MAX: f32 = 69.0;

/// How many folders at the end of a path the second line of a workspace shows.
const PATH_TAIL: usize = 3;

/// The sort of thing a row of the list is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A machine (only listed when there is more than one).
    Machine,
    /// A workspace that is not a linked worktree.
    Space,
    /// A workspace that is a linked worktree of another one.
    Worktree,
    /// A tab that somebody gave a name.
    Tab,
    /// A pane in which a coding agent runs.
    Agent,
    /// A pane in which no coding agent runs (a shell, a program).
    Pane,
    /// A quick command of the terminal bar: choosing it starts it in a floating terminal, as its button does.
    Quick,
}

impl Kind {
    /// Every kind, in the order ties are settled.
    pub const ALL: [Kind; 7] = [
        Kind::Space,
        Kind::Worktree,
        Kind::Agent,
        Kind::Tab,
        Kind::Pane,
        Kind::Machine,
        Kind::Quick,
    ];

    /// The English words that name this kind in the typed text (the words of the person's language come from the
    /// texts of the table and are added by the caller).
    ///
    /// # Returns
    /// The words, in lower case.
    pub fn words(self) -> &'static [&'static str] {
        match self {
            Kind::Machine => &["machine"],
            Kind::Space => &["space", "workspace"],
            Kind::Worktree => &["worktree"],
            Kind::Tab => &["tab"],
            Kind::Agent => &["agent"],
            Kind::Pane => &["pane", "terminal"],
            Kind::Quick => &["quick", "command"],
        }
    }

    /// The key of the text that names this kind in the person's language (the tag at the start of a row).
    ///
    /// # Returns
    /// A key of the table of texts.
    pub fn label_key(self) -> &'static str {
        match self {
            Kind::Machine => "desktop.search.kind.machine",
            Kind::Space => "desktop.search.kind.space",
            Kind::Worktree => "desktop.search.kind.worktree",
            Kind::Tab => "desktop.search.kind.tab",
            Kind::Agent => "desktop.search.kind.agent",
            Kind::Pane => "desktop.search.kind.pane",
            Kind::Quick => "desktop.search.kind.quick",
        }
    }

    /// The place of this kind when two things are equally good.
    fn order(self) -> usize {
        Kind::ALL
            .iter()
            .position(|k| *k == self)
            .unwrap_or(usize::MAX)
    }
}

/// A part of a thing that a typed word can match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The name the row shows.
    Name,
    /// The name of the program that runs in a pane (`claude`, `pi`).
    Program,
    /// The git branch of the folder.
    Branch,
    /// The folder.
    Path,
    /// The command line of a quick command (its name may say something else).
    Command,
}

impl Field {
    /// How much a match in this part counts, against a match in the name (1.0).
    fn weight(self) -> f32 {
        match self {
            Field::Name => 1.0,
            Field::Program => 0.9,
            Field::Branch => 0.8,
            Field::Path => 0.5,
            Field::Command => 0.7,
        }
    }

    /// The key of the small tag that tells the person why a row matched, when the reason is not the name.
    ///
    /// # Returns
    /// A key of the table of texts, or `None` for the parts that need no tag (the row shows them anyway).
    pub fn tag_key(self) -> Option<&'static str> {
        match self {
            Field::Branch => Some("desktop.search.field.branch"),
            Field::Path => Some("desktop.search.field.path"),
            Field::Name | Field::Program | Field::Command => None,
        }
    }
}

/// Where a jump goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The machine's key.
    pub machine: String,
    /// The space to choose when there is no pane to choose.
    pub space: Option<String>,
    /// The pane to choose, if the thing has one.
    pub pane: Option<String>,
}

/// One thing of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The sort of thing.
    pub kind: Kind,
    /// Where choosing it goes.
    pub place: Place,
    /// A key that no other entry has (for the ids of the row's elements).
    pub key: String,
    /// The text of the first line.
    pub name: String,
    /// The text of the second line: where the thing is.
    pub context: String,
    /// What a typed word can match, with the part each text belongs to.
    pub texts: Vec<(Field, String)>,
    /// How urgent an agent is; `None` for everything that is not an agent.
    pub level: Option<Level>,
    /// The status and whether the turn failed, for the dot of an agent.
    pub status: Option<(AgentStatus, bool)>,
    /// Whether it is the commander of its space, whose dot has another shape.
    // TEST:goto[the_commander_is_told_from_the_agents]
    pub commander: bool,
    /// The program whose picture the row shows (panes only).
    pub program: Option<&'static Program>,
    /// How long ago an agent last changed, in the short form of the cards.
    pub age: Option<String>,
    /// The colour slot of the card the thing belongs to (the colour square of workspaces and tabs).
    pub slot: usize,
    /// The letter in that colour square.
    pub initial: String,
    /// For a quick command: its place in the list of the settings (what the terminal bar's button of the same number
    /// starts); `None` for everything else.
    pub quick: Option<usize>,
}

/// A machine and its cards: what the list is made from.
#[derive(Clone, Debug)]
pub struct Machine {
    /// The machine's key.
    pub key: String,
    /// The name to show.
    pub title: String,
    /// Its cards, as the workspace column builds them.
    pub cards: Vec<Card>,
}

/// One thing that matched, with what the row needs to show why.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The place of the entry in the list that was ranked.
    pub index: usize,
    /// How good the match is (higher is better).
    pub score: f32,
    /// Whether the thing is of a kind that the typed text names. Those come first whatever their score, and the score
    /// decides the order inside each of the two groups.
    pub named: bool,
    /// The part of the thing that matched, when the row has to say it (the branch, the path).
    pub tag: Option<Field>,
    /// The places (counted in characters) of the name that matched, to draw them in another colour.
    pub marks: Vec<usize>,
}

/// The things a person can go to, from the cards of every machine.
///
/// # Parameters
/// - `machines`: the machines that are connected, each with its cards.
///
/// # Returns
/// The entries: per machine its own entry (only when there is more than one machine), then each card with its tabs and
/// panes, and each worktree after its main card.
// TEST:goto[the_list_holds_every_thing_with_its_place]
pub fn entries(machines: &[Machine]) -> Vec<Entry> {
    let several = machines.len() > 1;
    let mut out = Vec::new();
    for machine in machines {
        if several {
            out.push(Entry {
                kind: Kind::Machine,
                place: Place {
                    machine: machine.key.clone(),
                    space: None,
                    pane: None,
                },
                key: format!("machine:{}", machine.key),
                name: machine.title.clone(),
                context: String::new(),
                texts: vec![(Field::Name, machine.title.clone())],
                level: None,
                status: None,
                commander: false,
                program: None,
                age: None,
                slot: 0,
                initial: String::new(),
                quick: None,
            });
        }
        for card in &machine.cards {
            add_card(&mut out, machine, card, several);
        }
    }
    out
}

/// Adds a card, its tabs and panes, and then its worktrees.
///
/// # Parameters
/// - `out`: the list being made.
/// - `machine`: the machine the card is on.
/// - `card`: the card.
/// - `several`: whether there is more than one machine (the second lines then say which one).
fn add_card(out: &mut Vec<Entry>, machine: &Machine, card: &Card, several: bool) {
    let where_ = if several {
        Some(machine.title.as_str())
    } else {
        None
    };
    let mut texts = vec![(Field::Name, card.title.clone())];
    if !card.folder.is_empty() {
        texts.push((Field::Path, card.folder.clone()));
    }
    if let Some(branch) = &card.git_branch {
        texts.push((Field::Branch, branch.clone()));
    }
    out.push(Entry {
        kind: if card.is_worktree {
            Kind::Worktree
        } else {
            Kind::Space
        },
        place: Place {
            machine: machine.key.clone(),
            space: Some(card.id.clone()),
            pane: card.target().map(|row| row.key.clone()),
        },
        key: format!("space:{}:{}", machine.key, card.id),
        name: card.title.clone(),
        context: join(&[
            card.git_branch.as_deref().unwrap_or(""),
            &tail_path(&card.folder, PATH_TAIL),
            where_.unwrap_or(""),
        ]),
        texts,
        level: card.level(),
        status: None,
        commander: false,
        program: None,
        age: None,
        slot: card.slot,
        initial: card.initial.clone(),
        quick: None,
    });
    for child in &card.children {
        match child {
            Child::Tab(tab) => add_tab(out, machine, card, tab, where_),
            Child::Worktree(worktree) => add_card(out, machine, worktree, several),
        }
    }
}

/// Adds a tab (when it has a name) and its panes.
///
/// # Parameters
/// - `out`: the list being made.
/// - `machine`: the machine.
/// - `card`: the card the tab is in.
/// - `tab`: the tab.
/// - `where_`: the machine's name when the second lines have to say it.
fn add_tab(
    out: &mut Vec<Entry>,
    machine: &Machine,
    card: &Card,
    tab: &TabGroup,
    where_: Option<&str>,
) {
    // A tab nobody named is only a number: it would match nothing worth finding, and clutter the list.
    if tab.named {
        let first = tab
            .rows
            .iter()
            .max_by_key(|row| (row.level, std::cmp::Reverse(row.key.as_str())))
            .or(tab.rows.first());
        out.push(Entry {
            kind: Kind::Tab,
            place: Place {
                machine: machine.key.clone(),
                space: Some(card.id.clone()),
                pane: first.map(|row| row.key.clone()),
            },
            key: format!("tab:{}:{}:{}", machine.key, card.id, tab.id),
            name: tab.label.clone(),
            context: join(&[&card.title, where_.unwrap_or("")]),
            texts: vec![(Field::Name, tab.label.clone())],
            level: None,
            status: None,
            commander: false,
            program: None,
            age: None,
            slot: card.slot,
            initial: card.initial.clone(),
            quick: None,
        });
    }
    for row in &tab.rows {
        out.push(pane_entry(machine, card, tab, row, where_));
    }
}

/// The quick commands a person can start from the list: one entry each, in the order of the settings.
///
/// # Parameters
/// - `commands`: the quick commands that can be started now, each with its place in the list of the settings (a button
///   that cannot work, for want of a pane to start in, is left out).
///
/// # Returns
/// The entries: the name (or the program's name when there is none) on the first line, the command line on the second.
// TEST:goto[a_quick_command_is_listed_by_its_name_and_its_command_line]
pub fn quick_entries(commands: &[(usize, &QuickCommand)]) -> Vec<Entry> {
    commands
        .iter()
        .map(|(index, command)| {
            let name = command.label();
            let mut texts = vec![(Field::Name, name.clone())];
            if !command.program().is_empty() {
                texts.push((Field::Program, command.program().to_owned()));
            }
            texts.push((Field::Command, command.command.clone()));
            Entry {
                kind: Kind::Quick,
                // A quick command starts over the shown pane: no place of its own to go to.
                place: Place {
                    machine: String::new(),
                    space: None,
                    pane: None,
                },
                key: format!("quick:{index}"),
                name,
                context: command.command.clone(),
                texts,
                level: None,
                status: None,
                commander: false,
                program: programs::program_for(command.program()),
                age: None,
                slot: 0,
                initial: String::new(),
                quick: Some(*index),
            }
        })
        .collect()
}

/// The entry of one pane.
///
/// # Parameters
/// - `machine`: the machine.
/// - `card`: the card.
/// - `tab`: the tab group the pane is in.
/// - `row`: the pane's row.
/// - `where_`: the machine's name when the second line has to say it.
fn pane_entry(
    machine: &Machine,
    card: &Card,
    tab: &TabGroup,
    row: &PaneRow,
    where_: Option<&str>,
) -> Entry {
    let agent = row.level.is_some();
    let mut texts = vec![(Field::Name, row.title.clone())];
    if agent {
        texts.push((Field::Program, row.program.name.to_owned()));
    }
    let branch = (row.branch != NO_BRANCH).then_some(row.branch.as_str());
    if let Some(branch) = branch {
        texts.push((Field::Branch, branch.to_owned()));
    }
    if !row.folder.is_empty() {
        texts.push((Field::Path, row.folder.clone()));
    }
    Entry {
        kind: if agent { Kind::Agent } else { Kind::Pane },
        place: Place {
            machine: machine.key.clone(),
            space: Some(card.id.clone()),
            pane: Some(row.key.clone()),
        },
        key: format!("pane:{}:{}", machine.key, row.key),
        name: row.title.clone(),
        context: join(&[
            if agent { row.program.name } else { "" },
            &card.title,
            if tab.named { &tab.label } else { "" },
            branch.unwrap_or(""),
            where_.unwrap_or(""),
        ]),
        texts,
        level: row.level,
        status: agent.then_some((row.status, row.failed)),
        commander: row.commander,
        program: Some(row.program),
        age: row.age.clone(),
        slot: card.slot,
        initial: card.initial.clone(),
        quick: None,
    }
}

/// Joins the parts that say something with a dot between them.
///
/// # Parameters
/// - `parts`: the parts; empty ones are left out.
///
/// # Returns
/// The text.
fn join(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// The last folders of a path, with `...` in front when something was cut: the end of a path is the part that tells
/// folders apart.
///
/// # Parameters
/// - `path`: the path.
/// - `keep`: how many folders to keep.
///
/// # Returns
/// The shortened path (empty for an empty path).
// TEST:goto[a_path_keeps_its_last_folders]
pub fn tail_path(path: &str, keep: usize) -> String {
    let parts: Vec<&str> = path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() <= keep {
        return path.to_owned();
    }
    format!(".../{}", parts[parts.len() - keep..].join("/"))
}

/// How many rows of a list fit under the top of the panel in the window that is open now, so that the list is never
/// cut off by the bottom edge (a short window gets a short list and the cursor still stays in sight).
///
/// # Parameters
/// - `room`: the height that is left for the rows, in pixels (the window's height less what is above and around them).
/// - `row`: the height of one row in pixels.
/// - `most`: how many rows the list shows in a tall window.
///
/// # Returns
/// The number of rows, at least one and at most `most`.
// TEST:goto::tests[a_short_window_shows_fewer_rows]
pub fn rows_that_fit(room: f32, row: f32, most: usize) -> usize {
    if row <= 0.0 || room.is_nan() {
        return most.max(1);
    }
    ((room / row).floor().max(1.0) as usize).min(most.max(1))
}

/// What a jump chooses once the place has been looked at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A pane (its key).
    Pane(String),
    /// A workspace (its id), with no pane of its own to go to.
    Space(String),
    /// The machine itself and its first pane.
    Machine,
}

/// Looks at a place against what exists now and says what a jump can choose: the pane when it is still there, else (for
/// a workspace, a worktree or a tab, which only preferred that pane) the workspace when it is still there. A pane or an
/// agent row is that very pane, so it has no stand-in; a machine row needs nothing but the machine, which the caller
/// has found already.
///
/// # Parameters
/// - `kind`: what the row was.
/// - `place`: where it pointed when the list was made.
/// - `spaces`: the ids of the machine's workspaces now.
/// - `panes`: the keys of the machine's panes now.
///
/// # Returns
/// What to choose, or `None` when the thing is gone.
// TEST:goto::tests[a_place_is_found_while_its_parts_are_still_there]
pub fn resolve(kind: Kind, place: &Place, spaces: &[&str], panes: &[&str]) -> Option<Target> {
    if let Some(pane) = place.pane.as_deref()
        && panes.contains(&pane)
    {
        return Some(Target::Pane(pane.to_owned()));
    }
    match kind {
        Kind::Pane | Kind::Agent => None,
        Kind::Machine => Some(Target::Machine),
        _ => place
            .space
            .as_deref()
            .filter(|space| spaces.contains(space))
            .map(|space| Target::Space(space.to_owned())),
    }
}

/// How well a typed word matches a text.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// The score: a whole-text match is the best, then the start of the text, the start of a word, a plain piece, and
    /// letters that are only in order.
    pub score: f32,
    /// The places of the matched characters (counted in characters, not bytes).
    pub positions: Vec<usize>,
}

/// Whether a character starts a word: it is the first, follows something that is not a letter or digit, or is a capital
/// that follows a small letter (`camelCase`).
fn starts_word(text: &[char], at: usize) -> bool {
    at == 0
        || !text[at - 1].is_alphanumeric()
        || (text[at - 1].is_lowercase() && text[at].is_uppercase())
}

/// The lower case of one character (always one character, so places do not move).
fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Matches a typed word against a text, ignoring case.
///
/// # Parameters
/// - `needle`: the typed word.
/// - `text`: the text to look in.
///
/// # Returns
/// How well it matches and where, or `None` when its letters are not in the text in order.
// TEST:goto[a_closer_match_scores_higher, a_word_matches_letters_in_order, matching_ignores_case_and_counts_characters]
pub fn fuzzy(needle: &str, text: &str) -> Option<Match> {
    let wanted: Vec<char> = needle.chars().map(lower).collect();
    let original: Vec<char> = text.chars().collect();
    let low: Vec<char> = original.iter().copied().map(lower).collect();
    if wanted.is_empty() || wanted.len() > low.len() {
        return None;
    }
    // A plain piece of the text is better than letters that are only in order; among pieces the one at the start of the
    // text or of a word, and the one that is the whole text, are better.
    let mut best: Option<Match> = None;
    for start in 0..=low.len() - wanted.len() {
        if low[start..start + wanted.len()] != wanted[..] {
            continue;
        }
        let mut score = 100.0;
        if start == 0 {
            score += 40.0;
        } else if starts_word(&original, start) {
            score += 25.0;
        }
        if wanted.len() == low.len() {
            score += 60.0;
        }
        // A shorter text that holds the word is closer to it.
        score -= ((low.len() - wanted.len()) as f32 * 0.25).min(30.0);
        if best.as_ref().is_none_or(|b| score > b.score) {
            best = Some(Match {
                score,
                positions: (start..start + wanted.len()).collect(),
            });
        }
    }
    if best.is_some() {
        return best;
    }
    // Letters in order, each at its first place after the one before.
    let mut positions = Vec::with_capacity(wanted.len());
    let mut from = 0;
    for letter in &wanted {
        let found = (from..low.len()).find(|&i| low[i] == *letter)?;
        positions.push(found);
        from = found + 1;
    }
    let mut score = 30.0;
    for (n, &at) in positions.iter().enumerate() {
        if starts_word(&original, at) {
            score += 8.0;
        }
        if n > 0 && at == positions[n - 1] + 1 {
            score += 6.0;
        }
    }
    let spread = positions[positions.len() - 1] - positions[0] + 1 - wanted.len();
    score -= (spread as f32 * 0.5).min(20.0);
    Some(Match {
        score: score.clamp(1.0, SCATTERED_MAX),
        positions,
    })
}

/// Whether a typed word names a kind: it is one of the kind's words, or that word in the plural.
fn names_kind(word: &str, alias: &str) -> bool {
    word == alias || word.strip_suffix('s') == Some(alias)
}

/// How urgent a thing is when its match is no better than another's: what needs the person, what is done and what works
/// come first, then the workspaces and machines, then the quiet agents, then the rest.
fn urgency(entry: &Entry) -> u8 {
    match (entry.level, entry.kind) {
        (Some(Level::Needs), Kind::Agent) => 0,
        (Some(Level::Ready), Kind::Agent) => 1,
        (Some(Level::Working), Kind::Agent) => 2,
        (_, Kind::Space | Kind::Worktree | Kind::Machine) => 3,
        (Some(Level::Recent), Kind::Agent) => 4,
        _ => 5,
    }
}

/// Puts the things that match the typed text in order.
///
/// # Parameters
/// - `entries`: the things ([`entries`]).
/// - `query`: what was typed; words are split at spaces.
/// - `kind_words`: the words that name each kind in the person's language, in lower case; the English ones
///   ([`Kind::words`]) always work too.
///
/// # Returns
/// The hits, best first, at most [`HIT_LIMIT`]. An empty text lists everything in the order of urgency.
// TEST:goto[a_kind_word_puts_that_kind_first, every_word_must_match, an_empty_text_lists_what_needs_you_first, a_match_in_the_path_is_tagged]
pub fn rank(entries: &[Entry], query: &str, kind_words: &[(Kind, String)]) -> Vec<Hit> {
    let mut needles: Vec<String> = Vec::new();
    let mut kinds: Vec<Kind> = Vec::new();
    for word in query
        .split_whitespace()
        .map(|w| w.chars().map(lower).collect::<String>())
    {
        let named = Kind::ALL.iter().copied().find(|kind| {
            kind.words().iter().any(|alias| names_kind(&word, alias))
                || kind_words.iter().any(|(k, alias)| {
                    // A label of several words ("quick command", "comando rápido") is named by each of its words.
                    k == kind && alias.split_whitespace().any(|part| names_kind(&word, part))
                })
        });
        match named {
            Some(kind) => kinds.push(kind),
            None => needles.push(word),
        }
    }
    let mut hits: Vec<Hit> = Vec::new();
    'entries: for (index, entry) in entries.iter().enumerate() {
        let mut score = 0.0;
        let mut tag = None;
        let mut marks = Vec::new();
        for needle in &needles {
            let mut best: Option<(f32, Field, Match)> = None;
            for (field, text) in &entry.texts {
                let Some(found) = fuzzy(needle, text) else {
                    continue;
                };
                let weighted = found.score * field.weight();
                if best.as_ref().is_none_or(|(top, _, _)| weighted > *top) {
                    best = Some((weighted, *field, found));
                }
            }
            // Every word has to match something, or the thing is not in the list.
            let Some((weighted, field, found)) = best else {
                continue 'entries;
            };
            score += weighted;
            match field {
                Field::Name => marks.extend(found.positions),
                Field::Branch | Field::Path => tag = tag.or(Some(field)),
                // The row already shows the command line, and the program's name is no reason to tag.
                Field::Program | Field::Command => {}
            }
        }
        // A worktree is a workspace too: "space" brings both to the front.
        let named = kinds.contains(&entry.kind)
            || (entry.kind == Kind::Worktree && kinds.contains(&Kind::Space));
        // The marks are drawn as runs from the left to the right: in text order, each place once (the words are matched
        // one by one and may stand in another order than in the text, or twice in the same place).
        marks.sort_unstable();
        marks.dedup();
        hits.push(Hit {
            index,
            score,
            named,
            tag,
            marks,
        });
    }
    hits.sort_by(|a, b| {
        let (ea, eb) = (&entries[a.index], &entries[b.index]);
        b.named
            .cmp(&a.named)
            .then(b.score.total_cmp(&a.score))
            .then(urgency(ea).cmp(&urgency(eb)))
            .then(ea.kind.order().cmp(&eb.kind.order()))
            .then(a.index.cmp(&b.index))
    });
    hits.truncate(HIT_LIMIT);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_hc::facts::SHELL_AGENT;
    use dogr_hc::programs::program_of;

    /// A pane row of a card, as the workspace column builds it.
    fn row(
        address: &str,
        agent: &'static str,
        title: &str,
        level: Option<Level>,
        branch: &str,
        folder: &str,
    ) -> PaneRow {
        PaneRow {
            key: address.to_owned(),
            agent,
            program: program_of(agent, ""),
            status: AgentStatus::Idle,
            level,
            failed: false,
            title: title.to_owned(),
            branch: branch.to_owned(),
            age: level.map(|_| "5m".to_owned()),
            since_ms: 0,
            folder: folder.to_owned(),
            commander: false,
            directed_by: None,
        }
    }

    /// A card with one tab that holds the given rows.
    fn card(
        id: &str,
        title: &str,
        folder: &str,
        branch: Option<&str>,
        tab_named: bool,
        rows: Vec<PaneRow>,
    ) -> Card {
        Card {
            id: id.to_owned(),
            title: title.to_owned(),
            initial: title.chars().next().unwrap_or('?').to_string(),
            slot: 0,
            git_line: None,
            git_branch: branch.map(str::to_owned),
            folder: folder.to_owned(),
            nested: false,
            is_worktree: false,
            missing: false,
            last_pane: None,
            lead: Default::default(),
            children: vec![Child::Tab(TabGroup {
                id: format!("{id}-tab"),
                label: "build".to_owned(),
                named: tab_named,
                rows,
            })],
        }
    }

    /// One machine with the given cards.
    fn machine(key: &str, cards: Vec<Card>) -> Machine {
        Machine {
            key: key.to_owned(),
            title: key.to_owned(),
            cards,
        }
    }

    /// The names of the entries that a query lists, best first.
    fn names(entries: &[Entry], query: &str) -> Vec<String> {
        rank(entries, query, &[])
            .into_iter()
            .map(|hit| entries[hit.index].name.clone())
            .collect()
    }

    /// A small world: a workspace with an agent that waits for the person, an idle agent and a shell, and a worktree.
    fn sample() -> Vec<Entry> {
        let mut main = card(
            "s1",
            "billing-api",
            "/Users/x/projects/billing-api",
            Some("main"),
            true,
            vec![
                row(
                    "t1",
                    "pi",
                    "fix invoice rounding",
                    Some(Level::Needs),
                    "main",
                    "/Users/x/projects/billing-api",
                ),
                row(
                    "t2",
                    "claude",
                    "write the docs",
                    Some(Level::Recent),
                    "main",
                    "/Users/x/projects/billing-api",
                ),
                row(
                    "t3",
                    SHELL_AGENT,
                    "zsh",
                    None,
                    "main",
                    "/Users/x/projects/billing-api",
                ),
            ],
        );
        let mut tree = card(
            "s2",
            "feat-webhooks",
            "/Users/x/.dogr/worktrees/billing-api/feat-webhooks",
            Some("feat/webhooks"),
            false,
            vec![row(
                "t4",
                "codex",
                "retry queue",
                Some(Level::Working),
                "feat/webhooks",
                "/Users/x/.dogr/worktrees/billing-api/feat-webhooks",
            )],
        );
        tree.is_worktree = true;
        tree.nested = true;
        main.children.push(Child::Worktree(Box::new(tree)));
        entries(&[machine("local", vec![main])])
    }

    #[test]
    fn the_list_holds_every_thing_with_its_place() {
        let list = sample();
        let kinds: Vec<Kind> = list.iter().map(|e| e.kind).collect();
        // The space, its named tab, three panes, then the worktree and its agent (its tab has no name: no tab entry).
        assert_eq!(
            kinds,
            [
                Kind::Space,
                Kind::Tab,
                Kind::Agent,
                Kind::Agent,
                Kind::Pane,
                Kind::Worktree,
                Kind::Agent
            ]
        );
        // One machine: no entry for it.
        assert!(list.iter().all(|e| e.kind != Kind::Machine));
        let space = &list[0];
        assert_eq!(space.place.space.as_deref(), Some("s1"));
        // A card goes to the pane it would choose when clicked: the most urgent one.
        assert_eq!(space.place.pane.as_deref(), Some("t1"));
        let shell = list.iter().find(|e| e.kind == Kind::Pane).unwrap();
        assert_eq!(shell.place.pane.as_deref(), Some("t3"));
        assert_eq!(shell.status, None);
        let agent = &list[2];
        assert_eq!(agent.status, Some((AgentStatus::Idle, false)));
        assert!(agent.context.starts_with("Pi") || agent.context.contains("billing-api"));
        // Two machines: each has its own entry, and the second lines name the machine.
        let two = entries(&[
            machine("local", vec![]),
            machine(
                "box",
                vec![card("s9", "site", "/srv/site", None, false, vec![])],
            ),
        ]);
        assert_eq!(two.iter().filter(|e| e.kind == Kind::Machine).count(), 2);
        assert!(
            two.iter()
                .any(|e| e.kind == Kind::Space && e.context.contains("box"))
        );
    }

    #[test]
    fn the_commander_is_told_from_the_agents() {
        let mut boss = row(
            "t1",
            "dgrm",
            "shop",
            Some(Level::Working),
            "main",
            "/srv/shop",
        );
        boss.commander = true;
        let agent = row("t2", "pi", "fix", Some(Level::Working), "main", "/srv/shop");
        let shop = card("s1", "shop", "/srv/shop", None, false, vec![boss, agent]);
        let list = entries(&[machine("local", vec![shop])]);
        // The space itself, the commander, its agent.
        let told: Vec<bool> = list.iter().map(|entry| entry.commander).collect();
        assert_eq!(told, [false, true, false]);
    }

    #[test]
    fn a_path_keeps_its_last_folders() {
        assert_eq!(tail_path("/a/b/c/d/e", 3), ".../c/d/e");
        assert_eq!(tail_path("/a/b", 3), "/a/b");
        assert_eq!(tail_path("", 3), "");
        assert_eq!(tail_path("C:\\Users\\x\\work\\app", 2), ".../work/app");
    }

    #[test]
    fn a_closer_match_scores_higher() {
        let score = |text: &str| fuzzy("api", text).map(|m| m.score).unwrap();
        // The whole text, the start of the text, the start of a word, the middle of a word.
        let whole = score("api");
        let start = score("api-gateway");
        let word = score("billing-api");
        let inside = score("rapid");
        assert!(whole > start && start > word && word > inside);
        // Letters that are only in order come last.
        assert!(inside > fuzzy("api", "a-p-i-thing").unwrap().score);
    }

    #[test]
    fn a_word_matches_letters_in_order() {
        let found = fuzzy("fir", "fix invoice rounding").unwrap();
        // The `r` is the first one after the `i`: the start of the last word.
        assert_eq!(found.positions, [0, 1, 12]);
        assert!(fuzzy("xyz", "fix invoice rounding").is_none());
        assert!(fuzzy("rif", "fix invoice rounding").is_none());
        assert!(fuzzy("", "anything").is_none());
        assert!(fuzzy("longer than the text", "short").is_none());
    }

    #[test]
    fn matching_ignores_case_and_counts_characters() {
        let found = fuzzy("BILL", "Billing").unwrap();
        assert_eq!(found.positions, [0, 1, 2, 3]);
        // Places count characters: the word starts after one two-byte character and one wide one.
        let wide = fuzzy("api", "\u{e9}\u{4e2d}api").unwrap();
        assert_eq!(wide.positions, [2, 3, 4]);
    }

    #[test]
    fn a_kind_word_puts_that_kind_first() {
        let list = sample();
        // Without the word the exact name wins; with it every agent that matches comes before the others.
        let plain = names(&list, "feat");
        assert_eq!(plain[0], "feat-webhooks");
        let agents_first = names(&list, "agent");
        assert_eq!(
            agents_first[..3],
            ["fix invoice rounding", "retry queue", "write the docs"]
        );
        let with_word = names(&list, "agent feat");
        // `feat` matches the worktree and, through its branch, its agent: the agent leads.
        assert_eq!(with_word[0], "retry queue");
        assert_eq!(with_word[1], "feat-webhooks");
        // The plural works, and a worktree is a workspace too.
        assert_eq!(names(&list, "agents")[0], "fix invoice rounding");
        let spaces = names(&list, "spaces");
        assert_eq!(spaces[..2], ["billing-api", "feat-webhooks"]);
        // A word of the person's language names a kind too.
        let words = [(Kind::Agent, "ajan".to_owned())];
        let hits = rank(&list, "ajan", &words);
        assert_eq!(list[hits[0].index].kind, Kind::Agent);
    }

    #[test]
    fn every_word_must_match() {
        let list = sample();
        assert_eq!(names(&list, "fix rounding"), ["fix invoice rounding"]);
        assert!(names(&list, "fix nothinglikeit").is_empty());
        // The same word in two places counts twice, so a name with it is better than a path.
        let both = names(&list, "billing");
        assert_eq!(both[0], "billing-api");
    }

    #[test]
    fn an_empty_text_lists_what_needs_you_first() {
        let list = sample();
        let order = names(&list, "");
        // Needs, working (no agent is "ready" here), then workspaces, then the quiet agent, then the rest.
        assert_eq!(
            order,
            [
                "fix invoice rounding",
                "retry queue",
                "billing-api",
                "feat-webhooks",
                "write the docs",
                "build",
                "zsh"
            ]
        );
        assert_eq!(rank(&list, "  ", &[]).len(), list.len());
    }

    #[test]
    fn a_match_in_the_path_is_tagged() {
        let list = sample();
        // `projects` is only in the folder of the first workspace and its panes.
        let hits = rank(&list, "projects", &[]);
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|h| h.tag == Some(Field::Path)));
        // The branch is the reason for a match on `webhooks` in a pane whose name does not hold it.
        let hits = rank(&list, "webhooks", &[]);
        let agent = hits
            .iter()
            .find(|h| list[h.index].name == "retry queue")
            .unwrap();
        assert_eq!(agent.tag, Some(Field::Branch));
        // A match in the name needs no tag, and its places are marked.
        let hits = rank(&list, "docs", &[]);
        let docs = hits
            .iter()
            .find(|h| list[h.index].name == "write the docs")
            .unwrap();
        assert_eq!(docs.tag, None);
        assert_eq!(docs.marks, [10, 11, 12, 13]);
    }

    #[test]
    fn the_list_is_cut_at_the_limit() {
        let rows: Vec<PaneRow> = (0..HIT_LIMIT + 10)
            .map(|n| {
                row(
                    &format!("t{n}"),
                    SHELL_AGENT,
                    &format!("shell {n}"),
                    None,
                    NO_BRANCH,
                    "",
                )
            })
            .collect();
        let list = entries(&[machine(
            "local",
            vec![card("s1", "big", "", None, false, rows)],
        )]);
        assert_eq!(rank(&list, "", &[]).len(), HIT_LIMIT);
    }

    /// The quick commands of the terminal bar: the two built-in tools and one the person named.
    fn quick_list() -> Vec<QuickCommand> {
        vec![
            QuickCommand {
                name: String::new(),
                command: "lazygit".to_owned(),
            },
            QuickCommand {
                name: String::new(),
                command: "yazi".to_owned(),
            },
            QuickCommand {
                name: "Disk usage".to_owned(),
                command: "ncdu -x /".to_owned(),
            },
        ]
    }

    /// The sample world with the quick commands after it, as the panel builds the list.
    fn with_quick() -> Vec<Entry> {
        let mut list = sample();
        let commands = quick_list();
        let usable: Vec<(usize, &QuickCommand)> = commands.iter().enumerate().collect();
        list.extend(quick_entries(&usable));
        list
    }

    #[test]
    fn a_quick_command_is_listed_by_its_name_and_its_command_line() {
        let commands = quick_list();
        // Only the second and third can start now: the places in the settings list are kept.
        let usable = [(1, &commands[1]), (2, &commands[2])];
        let list = quick_entries(&usable);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].kind, Kind::Quick);
        assert_eq!(list[0].quick, Some(1));
        assert_eq!(list[0].name, "yazi");
        assert_eq!(list[0].context, "yazi");
        assert_eq!(list[1].quick, Some(2));
        assert_eq!(list[1].name, "Disk usage");
        assert_eq!(list[1].context, "ncdu -x /");
        // The program's own name and the whole command line can be typed too.
        assert!(list[1].texts.contains(&(Field::Program, "ncdu".to_owned())));
        assert!(
            list[1]
                .texts
                .contains(&(Field::Command, "ncdu -x /".to_owned()))
        );
        // Nothing but quick commands has a number.
        assert!(sample().iter().all(|e| e.quick.is_none()));
    }

    #[test]
    fn typing_the_name_of_a_quick_command_lists_it_first() {
        let list = with_quick();
        assert_eq!(names(&list, "lazygit")[0], "lazygit");
        assert_eq!(names(&list, "yazi")[0], "yazi");
        // Letters in order are enough, as for everything else.
        assert_eq!(names(&list, "lzg")[0], "lazygit");
        // A command that was given another name is found by the program and by the line.
        assert_eq!(names(&list, "ncdu")[0], "Disk usage");
        assert_eq!(names(&list, "ncdu -x")[0], "Disk usage");
        // A folder that holds the word does not beat the command's own name.
        let mut list = list;
        let mut pane = list[0].clone();
        pane.texts = vec![(Field::Path, "/Users/x/lazygit-notes".to_owned())];
        pane.name = "notes".to_owned();
        list.push(pane);
        assert_eq!(names(&list, "lazygit")[0], "lazygit");
    }

    #[test]
    fn the_kind_word_quick_puts_the_quick_commands_first() {
        let list = with_quick();
        let first: Vec<Kind> = rank(&list, "quick", &[])
            .iter()
            .take(3)
            .map(|hit| list[hit.index].kind)
            .collect();
        assert_eq!(first, [Kind::Quick; 3]);
        // The word of the person's language, in several words, is named by each of them.
        let words = [(Kind::Quick, "comando rápido".to_owned())];
        let hits = rank(&list, "comando", &words);
        assert_eq!(list[hits[0].index].kind, Kind::Quick);
        let hits = rank(&list, "rápido yazi", &words);
        assert_eq!(list[hits[0].index].name, "yazi");
        // With nothing typed the quick commands come last, after what needs the person.
        let all = names(&list, "");
        assert_eq!(all[all.len() - 3..], ["lazygit", "yazi", "Disk usage"]);
    }

    /// A place is gone to while its parts exist; a workspace stands in for a pane that went, a pane row does not.
    #[test]
    fn a_place_is_found_while_its_parts_are_still_there() {
        let place = |space: Option<&str>, pane: Option<&str>| Place {
            machine: "local".to_owned(),
            space: space.map(str::to_owned),
            pane: pane.map(str::to_owned),
        };
        let at = place(Some("s1"), Some("t1"));
        // Everything is there: the pane is chosen whatever the kind.
        for kind in [Kind::Pane, Kind::Agent, Kind::Space, Kind::Tab] {
            assert_eq!(
                resolve(kind, &at, &["s1"], &["t1"]),
                Some(Target::Pane("t1".to_owned()))
            );
        }
        // The pane went, the workspace stayed: a workspace, a worktree or a tab falls back to it; a pane does not.
        for kind in [Kind::Space, Kind::Worktree, Kind::Tab] {
            assert_eq!(
                resolve(kind, &at, &["s1"], &["t9"]),
                Some(Target::Space("s1".to_owned()))
            );
        }
        assert_eq!(resolve(Kind::Pane, &at, &["s1"], &["t9"]), None);
        assert_eq!(resolve(Kind::Agent, &at, &["s1"], &[]), None);
        // The workspace went too: nothing to go to.
        assert_eq!(resolve(Kind::Space, &at, &[], &[]), None);
        // A workspace that never had a pane (an empty one) is chosen by itself; a machine needs nothing else.
        assert_eq!(
            resolve(Kind::Space, &place(Some("s2"), None), &["s2"], &[]),
            Some(Target::Space("s2".to_owned()))
        );
        assert_eq!(
            resolve(Kind::Machine, &place(None, None), &[], &[]),
            Some(Target::Machine)
        );
    }

    /// The marks of a name are in text order and appear once, whatever order the words were typed in or how often.
    #[test]
    fn the_marks_of_a_name_are_in_text_order_without_repeats() {
        let list = sample();
        for query in ["invoice fix", "fix fix invoice"] {
            let hits = rank(&list, query, &[]);
            let hit = hits
                .iter()
                .find(|hit| list[hit.index].name == "fix invoice rounding")
                .expect("the row is listed");
            assert!(!hit.marks.is_empty());
            assert!(
                hit.marks.windows(2).all(|pair| pair[0] < pair[1]),
                "{query}: {:?}",
                hit.marks
            );
        }
    }

    /// Letters that are only in order never beat a piece of the text that is there whole, however long the word is.
    #[test]
    fn a_word_spread_over_a_text_does_not_beat_the_word_itself() {
        let word = "abcdefghijklmnop";
        let spread = fuzzy(word, "a-b-c-d-e-f-g-h-i-j-k-l-m-n-o-p").unwrap();
        let whole = fuzzy(word, "abcdefghijklmnop-x").unwrap();
        assert!(spread.score <= SCATTERED_MAX);
        assert!(whole.score > spread.score);
        // Even a piece in the middle of a long text scores above the best spread match.
        let long = format!("{}{word}{}", "x".repeat(60), "y".repeat(60));
        assert!(fuzzy(word, &long).unwrap().score > SCATTERED_MAX);
    }

    /// The kind that was named comes first however many words add to the score of the others.
    #[test]
    fn the_named_kind_comes_first_whatever_the_scores_add_up_to() {
        let list = sample();
        let query = format!("agent {}", "billing ".repeat(20));
        let hits = rank(&list, &query, &[]);
        assert!(!hits.is_empty());
        let first = &list[hits[0].index];
        assert_eq!(first.kind, Kind::Agent, "{}", first.name);
        // Once the agents are over, the others follow (the named ones are a block at the front).
        let named: Vec<bool> = hits.iter().map(|hit| hit.named).collect();
        assert!(named.windows(2).all(|pair| pair[0] >= pair[1]));
    }

    /// A short window shows fewer rows (one at least), a tall one the most there are.
    #[test]
    fn a_short_window_shows_fewer_rows() {
        assert_eq!(rows_that_fit(1000.0, 46.0, 8), 8);
        assert_eq!(rows_that_fit(8.0 * 46.0, 46.0, 8), 8);
        assert_eq!(rows_that_fit(8.0 * 46.0 - 1.0, 46.0, 8), 7);
        assert_eq!(rows_that_fit(100.0, 46.0, 8), 2);
        // Never none, even when nothing fits (the cursor row has to show) or the numbers are odd.
        assert_eq!(rows_that_fit(10.0, 46.0, 8), 1);
        assert_eq!(rows_that_fit(-50.0, 46.0, 8), 1);
        assert_eq!(rows_that_fit(f32::NAN, 46.0, 8), 8);
        assert_eq!(rows_that_fit(500.0, 0.0, 8), 8);
    }

    /// The names of the kinds and the reasons of a match are chosen in code, so the scan of the literal calls does not
    /// see them: each has a text in every language.
    #[test]
    fn every_kind_and_reason_has_twelve_texts() {
        for kind in Kind::ALL {
            crate::i18n::twelve_texts(kind.label_key()).unwrap();
        }
        for field in [
            Field::Name,
            Field::Program,
            Field::Branch,
            Field::Path,
            Field::Command,
        ] {
            if let Some(key) = field.tag_key() {
                crate::i18n::twelve_texts(key).unwrap();
            }
        }
    }
}
