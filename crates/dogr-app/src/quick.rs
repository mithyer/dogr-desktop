//! Quick commands: the buttons in the terminal bar that open a floating terminal and run a command in it (a file
//! manager, a monitor, ...). The person edits the list in a dialog; the list lives in the settings (one global list).
//!
//! This file holds the pure parts: the entry, the cleaning of a list, the text typed into the terminal and the program word
//! that picks a picture. The dialog is [`crate::quick_panel`], the floating window is `ui/float_area.rs`.

use serde::{Deserialize, Serialize};

/// How many quick commands there can be (the bar has to hold their buttons).
pub const MAX_QUICK: usize = 6;
/// The longest button name kept, in characters.
pub const MAX_NAME: usize = 24;

/// One quick command: a button name and the command line typed into a new shell.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct QuickCommand {
    /// The button's name; empty means "use the command's first word".
    pub name: String,
    /// The command line, as the person would type it into a shell (`yazi`, `htop -d 5`).
    pub command: String,
}

impl QuickCommand {
    /// The name the button shows: the typed name, else the command's first word.
    // TEST:quick::tests[a_button_without_a_name_shows_the_programs_name]
    pub fn label(&self) -> String {
        let name = self.name.trim();
        if name.is_empty() {
            self.program().to_owned()
        } else {
            name.to_owned()
        }
    }

    /// The command's first word (the program), without a folder in front of it.
    // TEST:quick::tests[a_button_without_a_name_shows_the_programs_name]
    pub fn program(&self) -> &str {
        let first = self.command.split_whitespace().next().unwrap_or_default();
        first.rsplit('/').next().unwrap_or_default()
    }
}

/// Cleans a list the person typed or a file held: drops entries with no command, trims, cuts names that are too long, and
/// keeps at most [`MAX_QUICK`] entries.
///
/// # Parameters
/// - `list`: the entries as they came.
///
/// # Returns
/// The entries to keep, in the same order.
// TEST:quick::tests[the_list_drops_empty_commands_and_stays_short]
pub fn clean(list: Vec<QuickCommand>) -> Vec<QuickCommand> {
    list.into_iter()
        .filter_map(|q| {
            let command = q.command.trim().to_owned();
            if command.is_empty() {
                return None;
            }
            let name: String = q.name.trim().chars().take(MAX_NAME).collect();
            Some(QuickCommand { name, command })
        })
        .take(MAX_QUICK)
        .collect()
}

/// Puts the built-in buttons (see [`crate::tools::builtins`]) in front of a list that has not had them yet. A built-in
/// button is left out when the list already has a command that runs the same program, so nobody gets a button twice.
///
/// # Parameters
/// - `list`: the person's list as it is (it may be empty).
///
/// # Returns
/// The built-in buttons that the list lacks, then the list. It is not cut: [`clean`] keeps [`MAX_QUICK`] of them.
// TEST:quick::tests[the_built_in_buttons_come_first_and_never_twice]
pub fn seed(list: Vec<QuickCommand>) -> Vec<QuickCommand> {
    let mut out: Vec<QuickCommand> = crate::tools::builtins()
        .into_iter()
        .filter(|built_in| !list.iter().any(|q| q.program() == built_in.program()))
        .collect();
    out.extend(list);
    out
}

/// The bytes typed into the new shell for a command: the line on one row, then Enter. A line break inside the command
/// would run its parts one by one, so breaks become spaces.
///
/// # Parameters
/// - `command`: the command line.
///
/// # Returns
/// The bytes to write to the terminal.
// TEST:quick::tests[a_command_is_typed_on_one_line_and_run]
pub fn typed(command: &str) -> Vec<u8> {
    let line: String = command
        .trim()
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    let mut out = line.into_bytes();
    out.push(b'\r');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quick command from two texts.
    fn q(name: &str, command: &str) -> QuickCommand {
        QuickCommand {
            name: name.to_owned(),
            command: command.to_owned(),
        }
    }

    // TEST:quick[the_list_drops_empty_commands_and_stays_short]
    #[test]
    fn the_list_drops_empty_commands_and_stays_short() {
        let cleaned = clean(vec![
            q("  files ", " yazi "),
            q("none", "   "),
            q("", "htop"),
        ]);
        assert_eq!(cleaned, vec![q("files", "yazi"), q("", "htop")]);
        let many: Vec<QuickCommand> = (0..20).map(|i| q("", &format!("cmd{i}"))).collect();
        assert_eq!(clean(many).len(), MAX_QUICK);
        let long = clean(vec![q(&"x".repeat(80), "a")]);
        assert_eq!(long[0].name.chars().count(), MAX_NAME);
    }

    // TEST:quick[a_button_without_a_name_shows_the_programs_name]
    #[test]
    fn a_button_without_a_name_shows_the_programs_name() {
        assert_eq!(q("", "/usr/local/bin/yazi --clear").label(), "yazi");
        assert_eq!(q("Files", "yazi").label(), "Files");
        assert_eq!(q("", "htop -d 5").program(), "htop");
        assert_eq!(q("", "").program(), "");
    }

    // TEST:quick[the_built_in_buttons_come_first_and_never_twice]
    #[test]
    fn the_built_in_buttons_come_first_and_never_twice() {
        let programs = |list: &[QuickCommand]| -> Vec<String> {
            list.iter().map(|q| q.program().to_owned()).collect()
        };
        // An empty list gets both, a list with its own commands gets them after the built-in ones.
        assert_eq!(programs(&seed(vec![])), ["lazygit", "yazi"]);
        assert_eq!(
            programs(&seed(vec![q("", "htop")])),
            ["lazygit", "yazi", "htop"]
        );
        // A command that already runs yazi (under its own name, with options, or by path) is not given a second button.
        let own = vec![q("Files", "yazi --clear"), q("", "/usr/bin/lazygit")];
        assert_eq!(seed(own.clone()), own);
    }

    // TEST:quick[a_command_is_typed_on_one_line_and_run]
    #[test]
    fn a_command_is_typed_on_one_line_and_run() {
        assert_eq!(typed(" yazi \n"), b"yazi\r".to_vec());
        assert_eq!(typed("a\nb"), b"a b\r".to_vec());
    }
}
