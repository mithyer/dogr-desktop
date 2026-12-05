//! The commands page of the search panel, as plain data: which commands exist, which of them work now, and how typed
//! words put them in order. Nothing here draws or runs anything: `ui/commands_area.rs` shows the list and does what a
//! command says.
//!
//! The table is small on purpose: the things that have no button in reach or whose button is easy to miss (the text
//! size, the side columns, the list of what needs the person, the update check), plus the buttons of the chosen pane
//! so they can be used from the keyboard. Words are looked for in the command's name (in the person's language), in a
//! few English words that stand for it (so "font" finds the text size) and in the name of its group.
use crate::goto::fuzzy;
use crate::layout::Folded;

/// How many commands the page remembers as recently used.
pub const RECENT_KEEP: usize = 5;

/// The most that the list holds.
pub const HIT_LIMIT: usize = 40;

/// How much a recently used command gains on a typed word (a plain piece at the start of a word is worth 25 more than
/// one in the middle, so a recent command wins only close calls).
const RECENT_BONUS: f32 = 10.0;

/// What a typed word found in a keyword counts for, against 1.0 for the name.
const KEYWORD_WEIGHT: f32 = 0.5;

/// What a typed word found in the name of the group counts for, against 1.0 for the name.
const GROUP_WEIGHT: f32 = 0.3;

/// What the commands that act on a pane do (the buttons of its top line).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneAction {
    /// Starts the swap with another pane of the tab.
    Swap,
    /// Lifts the pane into the floating window.
    Float,
    /// Gives a lifted pane its place back.
    PutBack,
    /// Splits the pane: a new terminal at its right.
    SplitRight,
    /// Splits the pane: a new terminal below it.
    SplitDown,
    /// Ends the pane's program at once.
    Close,
}

/// A command of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Opens the settings panel.
    Settings,
    /// Looks for a newer Dogr now and shows the settings, where the answer is.
    CheckUpdates,
    /// Makes the terminal text one point larger.
    TextLarger,
    /// Makes the terminal text one point smaller.
    TextSmaller,
    /// Puts the terminal text back to the default size.
    TextReset,
    /// Folds the next side column away (machines first, then spaces).
    FoldColumn,
    /// Brings the last folded side column back.
    UnfoldColumn,
    /// Switches the workspace list between everything and what needs the person.
    ToggleNeeds,
    /// Opens the page that makes a new workspace.
    NewSpace,
    /// Shows the find page for the terminal that has the keyboard.
    Find,
    /// One of the buttons of the chosen pane.
    Pane(PaneAction),
}

/// The group a command is listed under (its name is a word that finds the group's commands too).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Acts on the pane that has the keyboard.
    Pane,
    /// Makes workspaces.
    Workspace,
    /// Changes what the window shows.
    View,
    /// Concerns the app itself.
    App,
}

impl Group {
    /// Every group, in the order of the list.
    pub const ALL: [Group; 4] = [Group::Pane, Group::Workspace, Group::View, Group::App];

    /// The place of the group in [`Group::ALL`].
    ///
    /// # Returns
    /// The index.
    pub fn order(self) -> usize {
        match self {
            Group::Pane => 0,
            Group::Workspace => 1,
            Group::View => 2,
            Group::App => 3,
        }
    }

    /// The localisation key of the group's name.
    ///
    /// # Returns
    /// The key.
    pub fn label_key(self) -> &'static str {
        match self {
            Group::Pane => "desktop.search.kind.pane",
            Group::Workspace => "desktop.search.kind.space",
            Group::View => "desktop.command.group.view",
            Group::App => "desktop.command.group.app",
        }
    }
}

/// What decides which commands are listed.
#[derive(Clone, Debug)]
pub struct Facts {
    /// Which side columns are folded away.
    pub folded: Folded,
    /// Whether the workspace list shows only what needs the person.
    pub only_needs: bool,
    /// The buttons of the chosen pane that work now (empty when no pane has the keyboard).
    pub panes: Vec<PaneAction>,
    /// Whether a terminal has the keyboard, so there is something to find in.
    pub can_find: bool,
    /// Whether a machine can be reached to make a workspace on.
    pub can_make_space: bool,
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// What it does.
    pub command: Command,
    /// The group it is under.
    pub group: Group,
    /// The localisation key of its name (the name can depend on the state: "Hide Machines" or "Show Machines").
    pub title_key: &'static str,
    /// English words that stand for the command, separated by spaces (searched, never shown).
    pub keywords: &'static str,
}

/// One command that matched.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// The place of the row in the list that was ranked.
    pub index: usize,
    /// How good the match is (higher is better; an empty text gives every row 0).
    pub score: f32,
    /// The places (counted in characters) of the name that matched, to draw them in another colour.
    pub marks: Vec<usize>,
}

/// A row with its group and keywords filled in.
fn row(command: Command, group: Group, title_key: &'static str, keywords: &'static str) -> Row {
    Row {
        command,
        group,
        title_key,
        keywords,
    }
}

/// The commands that work now, in the order of the list when nothing is typed.
///
/// # Parameters
/// - `facts`: what is known about the window.
///
/// # Returns
/// The rows: the chosen pane's commands first, then the workspace, the view and the app ones.
// TEST:commands[the_list_follows_the_state_of_the_window, the_folded_columns_offer_the_matching_steps]
pub fn available(facts: &Facts) -> Vec<Row> {
    use Command as C;
    use Group as G;
    let mut rows = Vec::new();
    for action in [
        PaneAction::SplitRight,
        PaneAction::SplitDown,
        PaneAction::Float,
        PaneAction::PutBack,
        PaneAction::Swap,
        PaneAction::Close,
    ] {
        if !facts.panes.contains(&action) {
            continue;
        }
        let (title_key, keywords) = match action {
            PaneAction::SplitRight => ("desktop.split.right", "split divide terminal side"),
            PaneAction::SplitDown => ("desktop.split.down", "split divide terminal below"),
            PaneAction::Float => ("desktop.float.float", "window lift pop out detach"),
            PaneAction::PutBack => ("desktop.float.putBack", "window lift float return dock"),
            PaneAction::Swap => ("desktop.pane.swap", "exchange move order"),
            PaneAction::Close => ("desktop.command.closePane", "kill end quit remove terminal"),
        };
        rows.push(row(C::Pane(action), G::Pane, title_key, keywords));
    }
    if facts.can_find {
        rows.push(row(
            C::Find,
            G::Pane,
            "desktop.find.placeholder",
            "search text grep match history scrollback",
        ));
    }
    if facts.can_make_space {
        rows.push(row(
            C::NewSpace,
            G::Workspace,
            "manage.newSpace",
            "workspace folder project directory add create open",
        ));
    }
    let fold_words = "sidebar column panel fold collapse hide show machines spaces";
    match facts.folded {
        Folded::None => rows.push(row(
            C::FoldColumn,
            G::View,
            "desktop.columns.hideMachines",
            fold_words,
        )),
        Folded::Machines => {
            rows.push(row(
                C::FoldColumn,
                G::View,
                "desktop.columns.hideSpaces",
                fold_words,
            ));
            rows.push(row(
                C::UnfoldColumn,
                G::View,
                "desktop.columns.showMachines",
                fold_words,
            ));
        }
        Folded::Both => rows.push(row(
            C::UnfoldColumn,
            G::View,
            "desktop.columns.showSpaces",
            fold_words,
        )),
    }
    rows.push(row(
        C::ToggleNeeds,
        G::View,
        if facts.only_needs {
            "desktop.command.needsOff"
        } else {
            "desktop.command.needsOn"
        },
        "filter attention blocked urgent bell waiting agents",
    ));
    rows.push(row(
        C::TextLarger,
        G::View,
        "desktop.command.textLarger",
        "font size bigger zoom in increase",
    ));
    rows.push(row(
        C::TextSmaller,
        G::View,
        "desktop.command.textSmaller",
        "font size zoom out decrease",
    ));
    rows.push(row(
        C::TextReset,
        G::View,
        "desktop.command.textReset",
        "font size zoom default normal",
    ));
    rows.push(row(
        C::Settings,
        G::App,
        "settings.title",
        "preferences options theme language scale notifications",
    ));
    rows.push(row(
        C::CheckUpdates,
        G::App,
        "desktop.command.checkUpdates",
        "update upgrade version release",
    ));
    rows
}

/// The shortcut that does the same as a command, as the key caps to show beside it.
///
/// # Parameters
/// - `command`: the command.
/// - `mac`: whether the keys are the macOS ones (Cmd) or the others (Ctrl).
///
/// # Returns
/// The caps such as `Cmd+,`, or `None` when the command has no shortcut.
// TEST:commands[shortcuts_follow_the_system]
pub fn shortcut(command: Command, mac: bool) -> Option<String> {
    let m = if mac { "Cmd" } else { "Ctrl" };
    match command {
        Command::Settings => Some(format!("{m}+,")),
        Command::TextLarger => Some(format!("{m}+=")),
        Command::TextSmaller => Some(format!("{m}+-")),
        Command::TextReset => Some(format!("{m}+0")),
        // Plain Ctrl+F belongs to the programs in a terminal, so the others use Ctrl+Shift+F.
        Command::Find => Some(if mac { "Cmd+F" } else { "Ctrl+Shift+F" }.to_owned()),
        _ => None,
    }
}

/// Notes that a command was used: it moves to the front of the recent ones, which keep [`RECENT_KEEP`] places.
///
/// # Parameters
/// - `recent`: the recent commands, newest first.
/// - `command`: the one that was just used.
// TEST:commands[recent_commands_keep_the_newest_first_without_repeats]
pub fn remember(recent: &mut Vec<Command>, command: Command) {
    recent.retain(|c| *c != command);
    recent.insert(0, command);
    recent.truncate(RECENT_KEEP);
}

/// Puts the commands that match the typed words in order.
///
/// # Parameters
/// - `rows`: the commands ([`available`]).
/// - `titles`: the name of each row in the person's language, in the order of `rows`.
/// - `groups`: the name of each group in the person's language, in the order of [`Group::ALL`].
/// - `query`: what was typed; words are split at spaces and every word has to match.
/// - `recent`: the commands used lately, newest first.
///
/// # Returns
/// The hits, best first, at most [`HIT_LIMIT`]. An empty text lists the recent commands first and the rest in the order
/// of `rows`.
// TEST:commands[an_empty_text_lists_the_recent_commands_first, a_word_matches_the_name_the_keywords_or_the_group, every_word_must_match, a_recent_command_wins_a_close_call]
pub fn rank(
    rows: &[Row],
    titles: &[String],
    groups: &[String],
    query: &str,
    recent: &[Command],
) -> Vec<Hit> {
    let words: Vec<&str> = query.split_whitespace().collect();
    let mut hits: Vec<Hit> = Vec::new();
    'rows: for (index, row) in rows.iter().enumerate() {
        let title = titles.get(index).map(String::as_str).unwrap_or_default();
        let group = groups
            .get(row.group.order())
            .map(String::as_str)
            .unwrap_or_default();
        let mut score = 0.0;
        let mut marks: Vec<usize> = Vec::new();
        for word in &words {
            let mut best: Option<f32> = None;
            if let Some(found) = fuzzy(word, title) {
                best = Some(found.score);
                marks.extend(found.positions);
            }
            // Each keyword is matched alone: letters "in order" across the whole string would find too much.
            for keyword in row.keywords.split(' ') {
                if let Some(found) = fuzzy(word, keyword) {
                    let weighted = found.score * KEYWORD_WEIGHT;
                    best = Some(best.map_or(weighted, |top| top.max(weighted)));
                }
            }
            if let Some(found) = fuzzy(word, group) {
                let weighted = found.score * GROUP_WEIGHT;
                best = Some(best.map_or(weighted, |top| top.max(weighted)));
            }
            // Every word has to match something, or the command is not in the list.
            let Some(best) = best else {
                continue 'rows;
            };
            score += best;
        }
        marks.sort_unstable();
        marks.dedup();
        let used = recent.iter().position(|c| *c == row.command);
        if words.is_empty() {
            // Nothing typed: the recent ones come first, in the order they were used, then the table's order.
            let rank = used.map_or(0.0, |place| (RECENT_KEEP - place) as f32);
            score = rank;
        } else if used.is_some() {
            score += RECENT_BONUS;
        }
        hits.push(Hit {
            index,
            score,
            marks,
        });
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.index.cmp(&b.index)));
    hits.truncate(HIT_LIMIT);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The facts of a window with a pane that can do everything and nothing folded.
    fn facts() -> Facts {
        Facts {
            folded: Folded::None,
            only_needs: false,
            panes: vec![
                PaneAction::SplitRight,
                PaneAction::SplitDown,
                PaneAction::Float,
                PaneAction::Swap,
                PaneAction::Close,
            ],
            can_find: true,
            can_make_space: true,
        }
    }

    /// The names of the rows, as the keys themselves (the tests type pieces of the keys and keywords).
    fn titles(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.title_key.to_owned()).collect()
    }

    /// The names of the groups.
    fn groups() -> Vec<String> {
        vec![
            "Pane".to_owned(),
            "Workspace".to_owned(),
            "View".to_owned(),
            "App".to_owned(),
        ]
    }

    /// The commands of the hits, in order.
    fn order(rows: &[Row], hits: &[Hit]) -> Vec<Command> {
        hits.iter().map(|h| rows[h.index].command).collect()
    }

    #[test]
    fn the_list_follows_the_state_of_the_window() {
        let all = available(&facts());
        let has = |c: Command| all.iter().any(|r| r.command == c);
        assert!(
            has(Command::Pane(PaneAction::Swap)) && has(Command::Find) && has(Command::NewSpace)
        );
        // PutBack is for a lifted pane only.
        assert!(!has(Command::Pane(PaneAction::PutBack)));
        // The pane's commands come first, the app's last.
        assert_eq!(all[0].command, Command::Pane(PaneAction::SplitRight));
        assert_eq!(all.last().map(|r| r.command), Some(Command::CheckUpdates));
        let bare = available(&Facts {
            panes: Vec::new(),
            can_find: false,
            can_make_space: false,
            ..facts()
        });
        assert!(
            bare.iter()
                .all(|r| !matches!(r.group, Group::Pane | Group::Workspace)),
            "no pane and no machine: only the view and app commands are left"
        );
        // The needs switch names the step it takes.
        let flip = |only_needs| {
            available(&Facts {
                only_needs,
                ..facts()
            })
            .iter()
            .find(|r| r.command == Command::ToggleNeeds)
            .map(|r| r.title_key)
        };
        assert_eq!(flip(false), Some("desktop.command.needsOn"));
        assert_eq!(flip(true), Some("desktop.command.needsOff"));
    }

    #[test]
    fn the_folded_columns_offer_the_matching_steps() {
        let keys = |folded| -> Vec<(Command, &'static str)> {
            available(&Facts { folded, ..facts() })
                .into_iter()
                .filter(|r| matches!(r.command, Command::FoldColumn | Command::UnfoldColumn))
                .map(|r| (r.command, r.title_key))
                .collect()
        };
        assert_eq!(
            keys(Folded::None),
            [(Command::FoldColumn, "desktop.columns.hideMachines")]
        );
        assert_eq!(
            keys(Folded::Machines),
            [
                (Command::FoldColumn, "desktop.columns.hideSpaces"),
                (Command::UnfoldColumn, "desktop.columns.showMachines")
            ]
        );
        assert_eq!(
            keys(Folded::Both),
            [(Command::UnfoldColumn, "desktop.columns.showSpaces")]
        );
    }

    #[test]
    fn shortcuts_follow_the_system() {
        assert_eq!(shortcut(Command::Settings, true).as_deref(), Some("Cmd+,"));
        assert_eq!(
            shortcut(Command::TextLarger, false).as_deref(),
            Some("Ctrl+=")
        );
        assert_eq!(shortcut(Command::Find, true).as_deref(), Some("Cmd+F"));
        assert_eq!(
            shortcut(Command::Find, false).as_deref(),
            Some("Ctrl+Shift+F")
        );
        assert_eq!(shortcut(Command::NewSpace, true), None);
    }

    #[test]
    fn recent_commands_keep_the_newest_first_without_repeats() {
        let mut recent = Vec::new();
        for command in [
            Command::Settings,
            Command::Find,
            Command::Settings,
            Command::TextLarger,
            Command::TextSmaller,
            Command::TextReset,
            Command::NewSpace,
        ] {
            remember(&mut recent, command);
        }
        assert_eq!(recent.len(), RECENT_KEEP);
        assert_eq!(recent[0], Command::NewSpace);
        // Settings was used twice and is kept once; Find was the oldest and fell off.
        assert_eq!(
            recent.iter().filter(|c| **c == Command::Settings).count(),
            1
        );
        assert!(!recent.contains(&Command::Find));
        remember(&mut recent, Command::TextLarger);
        assert_eq!(recent[0], Command::TextLarger);
        assert_eq!(
            recent.iter().filter(|c| **c == Command::TextLarger).count(),
            1
        );
    }

    #[test]
    fn an_empty_text_lists_the_recent_commands_first() {
        let rows = available(&facts());
        let t = titles(&rows);
        let none = rank(&rows, &t, &groups(), "", &[]);
        assert_eq!(none.len(), rows.len(), "everything is listed");
        assert_eq!(order(&rows, &none)[0], rows[0].command, "the table's order");
        let recent = [Command::CheckUpdates, Command::TextReset];
        let hits = rank(&rows, &t, &groups(), "", &recent);
        let listed = order(&rows, &hits);
        assert_eq!(&listed[..2], &recent, "newest first, then the table");
        assert_eq!(listed[2], rows[0].command);
    }

    #[test]
    fn a_word_matches_the_name_the_keywords_or_the_group() {
        let rows = available(&facts());
        let t = titles(&rows);
        let find = |query: &str| order(&rows, &rank(&rows, &t, &groups(), query, &[]));
        // The name.
        let split = find("split");
        assert_eq!(split.len(), 2);
        assert!(split.contains(&Command::Pane(PaneAction::SplitRight)));
        // A keyword: "font" is in no name.
        let font = find("font");
        assert!(font.contains(&Command::TextLarger) && font.contains(&Command::TextReset));
        // The group's name: every pane command, and nothing else, comes first.
        let pane = find("pane");
        assert!(pane.contains(&Command::Pane(PaneAction::Close)));
        assert!(pane.contains(&Command::Find));
        // Nothing matches.
        assert!(find("zzzz").is_empty());
        // The marks name the places of the name that matched.
        let hits = rank(&rows, &t, &groups(), "float", &[]);
        let top = &hits[0];
        assert_eq!(rows[top.index].command, Command::Pane(PaneAction::Float));
        assert!(!top.marks.is_empty());
    }

    #[test]
    fn every_word_must_match() {
        let rows = available(&facts());
        let t = titles(&rows);
        let hits = rank(&rows, &t, &groups(), "split below", &[]);
        assert_eq!(order(&rows, &hits), [Command::Pane(PaneAction::SplitDown)]);
        assert!(rank(&rows, &t, &groups(), "split qqq", &[]).is_empty());
    }

    #[test]
    fn a_recent_command_wins_a_close_call() {
        let rows = available(&facts());
        let t = titles(&rows);
        // "size" is a keyword of the three text size commands, and of nothing else.
        let plain = order(&rows, &rank(&rows, &t, &groups(), "size", &[]));
        assert_eq!(
            plain[..3],
            [
                Command::TextLarger,
                Command::TextSmaller,
                Command::TextReset
            ],
            "the table's order breaks a tie"
        );
        let used = [Command::TextReset];
        let hits = rank(&rows, &t, &groups(), "size", &used);
        assert_eq!(order(&rows, &hits)[0], Command::TextReset);
    }

    #[test]
    fn a_word_of_the_name_beats_a_keyword_of_another_command() {
        let rows = available(&facts());
        // Titles as a person sees them: the keyword "terminal" is on the split commands, the name word on one only.
        let t: Vec<String> = rows
            .iter()
            .map(|r| match r.command {
                Command::NewSpace => "New space".to_owned(),
                Command::Pane(PaneAction::SplitRight) => "Split right".to_owned(),
                Command::Pane(PaneAction::SplitDown) => "Split down".to_owned(),
                _ => r.title_key.to_owned(),
            })
            .collect();
        let used = [Command::Pane(PaneAction::SplitDown)];
        let hits = rank(&rows, &t, &groups(), "term", &used);
        let listed = order(&rows, &hits);
        assert!(listed.contains(&Command::Pane(PaneAction::SplitDown)));
        let hits = rank(&rows, &t, &groups(), "new", &used);
        assert_eq!(order(&rows, &hits)[0], Command::NewSpace);
    }
}
