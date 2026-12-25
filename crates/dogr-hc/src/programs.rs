//! The programs a pane can run, as far as the screens draw them: a key, the name shown, whether the picture is drawn in
//! one colour, and the other names the program goes by.
//!
//! The table is herdr-app's `defaults/programs.json` (Apache-2.0, commit 2d1464e02ddad5484eaaf9a5b59b594e3930aeba, see
//! `NOTICE`), reduced to the programs the iOS app also shows (its `programs.json`) plus `omp` and `goose`, which the
//! agent probe can start. The pictures are in `crates/dogr-app/assets/program-icons/<key>.svg`.
//!
//! DOGR: the table is Rust data here instead of JSON, and the lookup rule is herdr-app's `programs.rs::find` (a key
//! first, then an alias, in any case) with the three generic entries kept apart.

use crate::facts::SHELL_AGENT;

/// One program.
#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    /// The key (also the name of its picture file).
    pub key: &'static str,
    /// The name to show.
    pub name: &'static str,
    /// Whether the picture is one colour that the app draws in the text colour (the others keep their own colours).
    pub tint: bool,
    /// Other names the same program goes by, lower case (`claude-code`, `agy`).
    pub aliases: &'static [&'static str],
}

/// The key of the picture of an agent that has no picture of its own.
pub const GENERIC_AGENT: &str = "agent";
/// The key of the picture of a plain shell.
pub const GENERIC_SHELL: &str = "shell";
/// The key of the picture of any other program (kept for the table's completeness).
pub const GENERIC_PROGRAM: &str = "program";

/// Every program, in herdr-app's order, then the three generic entries.
// TEST:programs[every_program_has_a_unique_key, the_generic_entries_exist]
pub const PROGRAMS: &[Program] = &[
    Program {
        key: "claude",
        name: "Claude Code",
        tint: false,
        aliases: &["claude-code"],
    },
    Program {
        key: "codex",
        name: "Codex",
        tint: false,
        aliases: &[],
    },
    Program {
        key: "pi",
        name: "Pi",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "pig",
        name: "PiG",
        tint: false,
        aliases: &[],
    },
    Program {
        key: "opencode",
        name: "OpenCode",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "cursor",
        name: "Cursor",
        tint: true,
        aliases: &["agent", "cursor-agent"],
    },
    Program {
        key: "copilot",
        name: "Copilot",
        tint: true,
        aliases: &["github-copilot"],
    },
    Program {
        key: "amp",
        name: "Amp",
        tint: false,
        aliases: &[],
    },
    Program {
        key: "grok",
        name: "Grok",
        tint: true,
        aliases: &["grok-build"],
    },
    Program {
        key: "dsh-tui",
        name: "DeepSeek Harness",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "goose",
        name: "goose",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "antigravity",
        name: "Antigravity",
        tint: false,
        aliases: &["agy"],
    },
    Program {
        key: "kimi",
        name: "Kimi",
        tint: false,
        aliases: &["kimi-code", "kimicodecli"],
    },
    Program {
        key: "kiro",
        name: "Kiro",
        tint: false,
        aliases: &["kiro-cli"],
    },
    Program {
        key: "hermes",
        name: "Hermes",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "mastracode",
        name: "Mastra Code",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "qoder",
        name: "Qoder",
        tint: true,
        aliases: &["qodercli"],
    },
    Program {
        key: "muse",
        name: "Muse",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "crush",
        name: "Crush",
        tint: false,
        aliases: &[],
    },
    Program {
        key: "command-code",
        name: "Command Code",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "prime-agent",
        name: "Prime",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "gemini",
        name: "Gemini",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "ollama",
        name: "Ollama",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "omp",
        name: "oh-my-pi",
        tint: true,
        aliases: &["oh-my-pi"],
    },
    // DOGR: the commander of dogr-pi-commander, by the name it reports.
    Program {
        key: "dgrm",
        name: "Commander",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "agent",
        name: "Agent",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "shell",
        name: "Shell",
        tint: true,
        aliases: &[],
    },
    Program {
        key: "program",
        name: "Program",
        tint: true,
        aliases: &[],
    },
];

/// Whether a key is one of the three generic entries.
fn generic(key: &str) -> bool {
    matches!(key, GENERIC_AGENT | GENERIC_SHELL | GENERIC_PROGRAM)
}

/// Finds the entry of a program by the name it runs under.
///
/// # Parameters
/// - `name`: the key, an alias, or the process name, in any case.
///
/// # Returns
/// The program: a key wins over an alias, and a generic entry is only found by its own key. `None` when no entry has
/// that name.
// TEST:programs[a_key_beats_an_alias, aliases_find_their_program, the_generic_names_are_found_by_key]
pub fn program_for(name: &str) -> Option<&'static Program> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return None;
    }
    PROGRAMS.iter().find(|p| p.key == name).or_else(|| {
        PROGRAMS
            .iter()
            .find(|p| !generic(p.key) && p.aliases.contains(&name.as_str()))
    })
}

/// The entry for a key that must exist (the three generic ones).
fn entry(key: &str) -> &'static Program {
    PROGRAMS
        .iter()
        .find(|p| p.key == key)
        .expect("the table holds the generic entries")
}

/// The program that a pane's row is drawn with.
///
/// # Parameters
/// - `agent`: the pane's agent name (`SHELL_AGENT` for a plain shell).
/// - `command`: the foreground process name (empty when unknown).
///
/// # Returns
/// For an agent its own entry, else the generic agent. For a plain shell the entry of the program it runs when the table
/// knows that program (an agent the apps have no status rules for, such as `gemini`, still gets its picture), else the
/// shell.
// TEST:programs[an_agent_has_its_picture, an_unknown_agent_is_generic, a_shell_running_a_known_program_shows_it]
pub fn program_of(agent: &str, command: &str) -> &'static Program {
    if agent != SHELL_AGENT {
        return program_for(agent).unwrap_or_else(|| entry(GENERIC_AGENT));
    }
    // A process is never "the generic agent" by its name, but `agent` is also cursor's own command: look at the
    // programs of the table only.
    let name = command.trim().to_lowercase();
    PROGRAMS
        .iter()
        .filter(|p| !generic(p.key))
        .find(|p| p.key == name)
        .or_else(|| {
            PROGRAMS
                .iter()
                .filter(|p| !generic(p.key))
                .find(|p| p.aliases.contains(&name.as_str()))
        })
        .unwrap_or_else(|| entry(GENERIC_SHELL))
}

#[cfg(test)]
mod tests {
    use super::{GENERIC_AGENT, GENERIC_PROGRAM, GENERIC_SHELL, PROGRAMS, program_for, program_of};
    use crate::agents::AGENTS;
    use crate::facts::{SHELL_AGENT, agent_for_app};
    use std::collections::HashSet;

    #[test]
    fn every_program_has_a_unique_key() {
        let keys: HashSet<&str> = PROGRAMS.iter().map(|p| p.key).collect();
        assert_eq!(keys.len(), PROGRAMS.len());
    }

    #[test]
    fn the_generic_entries_exist() {
        for key in [GENERIC_AGENT, GENERIC_SHELL, GENERIC_PROGRAM] {
            assert!(PROGRAMS.iter().any(|p| p.key == key), "{key}");
        }
    }

    #[test]
    fn aliases_find_their_program() {
        assert_eq!(program_for("claude-code").map(|p| p.key), Some("claude"));
        assert_eq!(program_for("AGY").map(|p| p.key), Some("antigravity"));
        assert_eq!(program_for("kiro-cli").map(|p| p.key), Some("kiro"));
        assert_eq!(program_for(" Cursor-Agent ").map(|p| p.key), Some("cursor"));
        assert!(program_for("").is_none());
        assert!(program_for("htop").is_none());
    }

    #[test]
    fn a_key_beats_an_alias() {
        // `agent` is cursor's alias and also the generic key: the key wins.
        assert_eq!(program_for("agent").map(|p| p.key), Some("agent"));
    }

    #[test]
    fn the_generic_names_are_found_by_key() {
        assert_eq!(program_for("shell").map(|p| p.key), Some("shell"));
        assert_eq!(program_for("program").map(|p| p.key), Some("program"));
    }

    #[test]
    fn an_agent_has_its_picture() {
        assert_eq!(program_of("claude", "").key, "claude");
        assert_eq!(program_of("agy", "").key, "antigravity");
        assert_eq!(program_of("omp", "").name, "oh-my-pi");
    }

    #[test]
    fn an_unknown_agent_is_generic() {
        // The apps know these agent names, the table has no picture for them.
        assert_eq!(program_of("mcode", "").key, GENERIC_AGENT);
        assert_eq!(program_of("openclaw", "").key, GENERIC_AGENT);
    }

    #[test]
    fn a_shell_running_a_known_program_shows_it() {
        assert_eq!(program_of(SHELL_AGENT, "gemini").key, "gemini");
        assert_eq!(program_of(SHELL_AGENT, "agent").key, "cursor");
        assert_eq!(program_of(SHELL_AGENT, "zsh").key, GENERIC_SHELL);
        assert_eq!(program_of(SHELL_AGENT, "").key, GENERIC_SHELL);
        // A process that is only called "program" or "shell" is not a program of the table.
        assert_eq!(program_of(SHELL_AGENT, "program").key, GENERIC_SHELL);
    }

    #[test]
    fn every_startable_agent_and_every_known_agent_name_has_a_row() {
        for agent in AGENTS {
            assert!(program_for(agent.key).is_some(), "{}", agent.key);
        }
        // Every agent name the apps know either has its picture or is deliberately generic.
        for name in [
            "agy",
            "antigravity",
            "claude",
            "codex",
            "cursor",
            "dgrm",
            "dsh-tui",
            "grok",
            "hermes",
            "kiro",
            "muse",
            "omp",
            "opencode",
            "pi",
        ] {
            let agent = agent_for_app(name).expect(name);
            assert_ne!(program_of(agent, "").key, GENERIC_AGENT, "{name}");
        }
    }
}
