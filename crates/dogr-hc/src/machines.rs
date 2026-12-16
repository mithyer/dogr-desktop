//! Adding machines through the core (`machine.add`), and the pure parts around it: the words of a failure, the command a
//! person runs when the core cannot answer, and the hosts of `~/.ssh/config`. Removing and dialling a machine are one call
//! of the connection's handle (`Terminals::machine_rm`, `machine_connect`), made where the window needs them.
//!
//! The core does the work (it runs the system `ssh` and checks that `hc` answers there); this module only turns its
//! answers into words a screen can act on. What needs a person (a password, a new host key, installing `hc` on the other
//! machine) cannot be answered through a JSON call: the caller offers to run `hc machine add` in a terminal instead
//! ([`AddError::needs_person`], [`add_command`]).
// TEST:machines::tests (this file), live[a_machine_is_added_listed_used_and_removed] (crates/dogr-hc/tests/live.rs)
use dogr_shell::CallOptions;
use dogr_shell::commands::{MachineAdd, MachineEntry, Terminals};

/// What to add.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AddRequest {
    /// How ssh reaches the machine: `vps` (a Host of `~/.ssh/config`), `user@host`, `user@host:2222`, `ssh://user@host:2222`.
    /// Empty when `via` is used.
    pub target: String,
    /// The name here; empty: the core picks the target's host.
    pub name: String,
    /// The `hc` session on that machine; empty: its default one.
    pub session: String,
    /// A command that reaches the machine instead of ssh (it is given a shell line as its last argument). Needs `name`.
    pub via: String,
    /// Mark the machine short-lived (a sandbox); the screens leave such machines out.
    pub temporary: bool,
}

impl AddRequest {
    /// The library's request; empty fields are left out so the core's defaults apply.
    // TEST:machines::tests[a_request_leaves_out_empty_fields]
    pub fn to_shell(&self) -> MachineAdd {
        let text = |field: &str| Some(field.trim().to_owned()).filter(|t| !t.is_empty());
        MachineAdd {
            target: text(&self.target),
            via: text(&self.via),
            name: text(&self.name),
            session: text(&self.session),
            temporary: self.temporary,
            // Only a Rex host has endpoints; the window keeps those in its own list.
            endpoints: Vec::new(),
        }
    }
}

/// Why a machine could not be added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddError {
    /// Another machine already has this name here.
    NameTaken,
    /// This target is already added.
    AlreadyAdded,
    /// ssh could not reach it; the core's words are kept.
    Unreachable(String),
    /// `hc` is not installed on the other machine.
    HcMissing,
    /// The `hc` there is too old or too new to talk to.
    Incompatible,
    /// ssh asked a question that needs a person (password, passphrase, host key); the core's words are kept.
    NeedsLogin(String),
    /// The request itself was wrong (no target, `via` without a name); the core's words are kept.
    Invalid(String),
    /// Anything else, with the core's words (or ours, when the core did not answer).
    Other(String),
}

impl AddError {
    /// Whether answering takes a person at a terminal, so the screen should offer `hc machine add` there.
    pub fn needs_person(&self) -> bool {
        matches!(
            self,
            AddError::HcMissing | AddError::Incompatible | AddError::NeedsLogin(_)
        )
    }
}

impl AddError {
    /// Classifies the failure of a machine-adding call of the library by the action it asks of a person.
    ///
    /// The library keeps the core's own message with its hint added in brackets, so a text kept here may be a little longer
    /// than the core's message alone.
    ///
    /// # Parameters
    /// - `error`: what `Terminals::machine_add` returned.
    ///
    /// # Returns
    /// The failure in this module's words.
    // TEST:machines::tests[the_librarys_actions_become_our_errors, a_library_question_for_a_person_is_told_from_an_unreachable_machine]
    pub fn from_shell(error: &dogr_shell::Error) -> AddError {
        use dogr_shell::ActionRequired as A;
        let message = error.message.clone();
        match &error.action {
            Some(A::NameTaken) => AddError::NameTaken,
            Some(A::AlreadyAdded) => AddError::AlreadyAdded,
            Some(A::BackendMissing) => AddError::HcMissing,
            Some(A::Incompatible) => AddError::Incompatible,
            Some(A::InvalidInput) => AddError::Invalid(message),
            Some(A::LoginNeeded | A::AuthFailed | A::HostKey) => AddError::NeedsLogin(message),
            Some(A::Unreachable) if asks_a_person(&message) => AddError::NeedsLogin(message),
            Some(A::Unreachable) => AddError::Unreachable(message),
            _ if asks_a_person(&message) => AddError::NeedsLogin(message),
            _ => AddError::Other(message),
        }
    }
}

/// Whether ssh's words say it wanted an answer from a person.
fn asks_a_person(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "password",
        "passphrase",
        "host key",
        "permission denied",
        "login",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

/// Adds a machine through a connection's handle.
///
/// The library sends the call as one that changes something and never repeats it: a lost answer is reported as an error
/// whose outcome is unknown, and the caller looks at the machine list before trying again.
///
/// # Parameters
/// - `terminals`: the handle of the connection that adds the machine (herdr-core's).
/// - `request`: what to add.
///
/// # Returns
/// The machine as the backend now lists it, or why not.
// TEST:live[a_machine_is_added_listed_used_and_removed] (crates/dogr-hc/tests/live.rs)
pub fn add_machine(
    terminals: &dyn Terminals,
    request: &AddRequest,
) -> Result<MachineEntry, AddError> {
    // The call waits for the machine (the library's default for adding is 90 s).
    terminals
        .machine_add(&request.to_shell(), CallOptions::default())
        .map_err(|e| AddError::from_shell(&e))
}

/// The command a person runs in a terminal to add a machine that needs answers (`hc machine add ...`).
///
/// # Parameters
/// - `request`: what to add.
/// - `install`: also copy `hc` to the other machine when it is missing or too old (`--install`).
///
/// # Returns
/// The program and arguments, ready for `terminal.run`.
pub fn add_command(request: &AddRequest, install: bool) -> Vec<String> {
    add_command_of("hc", request, install)
}

/// The command a person runs in a terminal to add a machine through a core of another program (`<program> machine add
/// ...`): `hc` for herdr-core, the path of `dgrn` for a dogr-backend, which takes the same words.
///
/// # Parameters
/// - `program`: the program that runs `machine add`.
/// - `request`: what to add.
/// - `install`: also copy the core's program to the other machine when it is missing or too old (`--install`).
///
/// # Returns
/// The program and arguments, ready for `terminal.run`.
// TEST:machines::tests[the_add_command_of_another_program_has_the_same_words]
pub fn add_command_of(program: &str, request: &AddRequest, install: bool) -> Vec<String> {
    let mut argv: Vec<String> = [program, "machine", "add"].map(String::from).into();
    if !request.target.trim().is_empty() {
        argv.push(request.target.trim().to_owned());
    }
    for (flag, text) in [
        ("--name", &request.name),
        ("--session", &request.session),
        ("--via", &request.via),
    ] {
        if !text.trim().is_empty() {
            argv.push(flag.into());
            argv.push(text.trim().to_owned());
        }
    }
    if request.temporary {
        argv.push("--temp".into());
    }
    if install {
        argv.push("--install".into());
    }
    argv
}

/// One Host entry of `~/.ssh/config` that a person can pick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshHost {
    /// The first name after `Host` (what `ssh <alias>` takes).
    pub alias: String,
    /// `HostName`, when the entry has one.
    pub hostname: Option<String>,
    /// `User`, when the entry has one.
    pub user: Option<String>,
}

/// The named hosts of an ssh config text: patterns (`*`, `?`, `!`) are skipped, and so are `Match` blocks. Only this
/// text is read; `Include` lines are for [`ssh_hosts_of_file`].
///
/// # Parameters
/// - `text`: the contents of an ssh config file.
/// - `hosts`: the list to add to; a name already in it is not added twice.
pub fn parse_ssh_config(text: &str, hosts: &mut Vec<SshHost>) {
    let mut current: Option<usize> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // `key value` or `key=value`.
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (
                k.to_lowercase(),
                v.trim_start_matches([' ', '\t', '=']).trim(),
            ),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                let names: Vec<&str> = value
                    .split_whitespace()
                    .filter(|h| !h.contains(['*', '?', '!']))
                    .collect();
                let known = |n: &str| hosts.iter().any(|h| h.alias == n);
                current = match names.iter().find(|n| !known(n)) {
                    Some(first) => {
                        hosts.push(SshHost {
                            alias: (*first).to_owned(),
                            hostname: None,
                            user: None,
                        });
                        Some(hosts.len() - 1)
                    }
                    None => None,
                };
            }
            "match" => current = None,
            "hostname" => {
                if let Some(i) = current {
                    hosts[i].hostname = Some(value.to_owned());
                }
            }
            "user" => {
                if let Some(i) = current {
                    hosts[i].user = Some(value.to_owned());
                }
            }
            _ => {}
        }
    }
}

/// The hosts of an ssh config file and of the files it includes (ssh stops 16 levels deep).
///
/// # Parameters
/// - `file`: the config file, usually `~/.ssh/config`.
/// - `home`: the home folder (`~` in an `Include`).
///
/// # Returns
/// The hosts in the order ssh reads them; a file that cannot be read adds none.
pub fn ssh_hosts_of_file(file: &std::path::Path, home: &std::path::Path) -> Vec<SshHost> {
    let mut hosts = Vec::new();
    read_ssh_file(file, home, &mut hosts, 0);
    hosts
}

/// Reads one config file, following its `Include` lines.
fn read_ssh_file(
    file: &std::path::Path,
    home: &std::path::Path,
    hosts: &mut Vec<SshHost>,
    depth: usize,
) {
    let Ok(text) = std::fs::read_to_string(file) else {
        return;
    };
    // An `Include` is applied where it stands, so the text is cut at each one.
    let mut chunk = String::new();
    for line in text.lines() {
        let mut parts = line
            .trim()
            .splitn(2, |c: char| c.is_whitespace() || c == '=');
        let key = parts.next().unwrap_or_default().to_lowercase();
        if key == "include" && depth < 16 {
            parse_ssh_config(&chunk, hosts);
            chunk.clear();
            for pattern in parts.next().unwrap_or_default().split_whitespace() {
                for included in expand_include(pattern.trim_matches('"'), home) {
                    read_ssh_file(&included, home, hosts, depth + 1);
                }
            }
        } else {
            chunk.push_str(line);
            chunk.push('\n');
        }
    }
    parse_ssh_config(&chunk, hosts);
}

/// The files an `Include` pattern names: `~` is home, a relative path is under `~/.ssh`, and `*` and `?` match in the
/// last path part (the common case, `config.d/*`).
fn expand_include(pattern: &str, home: &std::path::Path) -> Vec<std::path::PathBuf> {
    let path = if let Some(rest) = pattern.strip_prefix("~/") {
        home.join(rest)
    } else if pattern.starts_with('/') {
        std::path::PathBuf::from(pattern)
    } else {
        home.join(".ssh").join(pattern)
    };
    let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
        return Vec::new();
    };
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file() && glob_matches(&name, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    files.sort();
    files
}

/// Whether `text` matches `pattern`, where `*` stands for any run of characters and `?` for one.
fn glob_matches(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    // `reach[j]`: the first `i` characters of the pattern match the first `j` of the text.
    let mut reach = vec![false; t.len() + 1];
    reach[0] = true;
    for &pc in &p {
        let mut next = vec![false; t.len() + 1];
        if pc == '*' {
            let mut any = false;
            for j in 0..=t.len() {
                any |= reach[j];
                next[j] = any;
            }
        } else {
            for j in 0..t.len() {
                next[j + 1] = reach[j] && (pc == '?' || pc == t[j]);
            }
        }
        reach = next;
    }
    reach[t.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library error with an action, as the adapter builds it from the core's answer.
    fn library_error(
        action: Option<dogr_shell::ActionRequired>,
        message: &str,
    ) -> dogr_shell::Error {
        let mut error = dogr_shell::Error::new(dogr_shell::ErrorKind::Conflict, message);
        error.action = action;
        error
    }

    #[test]
    fn the_librarys_actions_become_our_errors() {
        use dogr_shell::ActionRequired as A;
        let from = |action, message: &str| AddError::from_shell(&library_error(action, message));
        assert_eq!(from(Some(A::NameTaken), "x"), AddError::NameTaken);
        assert_eq!(from(Some(A::AlreadyAdded), "x"), AddError::AlreadyAdded);
        assert_eq!(from(Some(A::BackendMissing), "x"), AddError::HcMissing);
        assert_eq!(from(Some(A::Incompatible), "x"), AddError::Incompatible);
        assert_eq!(
            from(Some(A::InvalidInput), "no target"),
            AddError::Invalid("no target".into())
        );
        for action in [A::LoginNeeded, A::AuthFailed, A::HostKey] {
            assert!(matches!(from(Some(action), "x"), AddError::NeedsLogin(_)));
        }
        assert_eq!(
            from(Some(A::Unreachable), "connection refused"),
            AddError::Unreachable("connection refused".into())
        );
        assert_eq!(from(None, "no reply"), AddError::Other("no reply".into()));
    }

    #[test]
    fn a_library_question_for_a_person_is_told_from_an_unreachable_machine() {
        use dogr_shell::ActionRequired as A;
        let host_key = AddError::from_shell(&library_error(
            Some(A::Unreachable),
            "Host key verification failed.",
        ));
        assert!(host_key.needs_person());
        let denied = AddError::from_shell(&library_error(
            None,
            "me@box: Permission denied (publickey).",
        ));
        assert!(denied.needs_person());
        assert!(
            !AddError::from_shell(&library_error(Some(A::Unreachable), "timed out")).needs_person()
        );
        // Which failures need a person at a terminal.
        assert!(AddError::HcMissing.needs_person() && AddError::Incompatible.needs_person());
        assert!(!AddError::NameTaken.needs_person());
    }

    /// A core of another program takes the same words after its own name.
    #[test]
    fn the_add_command_of_another_program_has_the_same_words() {
        let request = AddRequest {
            target: "me@box".into(),
            name: "box".into(),
            ..Default::default()
        };
        let hc = add_command(&request, true);
        let other = add_command_of("/x/dgrn", &request, true);
        assert_eq!(hc[0], "hc");
        assert_eq!(other[0], "/x/dgrn");
        assert_eq!(hc[1..], other[1..]);
    }

    #[test]
    fn a_request_leaves_out_empty_fields() {
        let r = AddRequest {
            target: " me@box ".into(),
            name: "box".into(),
            ..Default::default()
        };
        assert_eq!(
            r.to_shell(),
            MachineAdd {
                target: Some("me@box".into()),
                name: Some("box".into()),
                ..Default::default()
            }
        );
        let temp = AddRequest {
            via: "ssh x".into(),
            name: "n".into(),
            temporary: true,
            ..Default::default()
        };
        assert_eq!(
            temp.to_shell(),
            MachineAdd {
                via: Some("ssh x".into()),
                name: Some("n".into()),
                temporary: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn the_terminal_command_repeats_the_request() {
        let r = AddRequest {
            target: "me@box:2222".into(),
            name: "box".into(),
            session: "work".into(),
            ..Default::default()
        };
        assert_eq!(
            add_command(&r, true),
            [
                "hc",
                "machine",
                "add",
                "me@box:2222",
                "--name",
                "box",
                "--session",
                "work",
                "--install"
            ]
        );
        let via = AddRequest {
            via: "wsl.exe -d Ubuntu -e sh -c".into(),
            name: "wsl".into(),
            temporary: true,
            ..Default::default()
        };
        assert_eq!(
            add_command(&via, false),
            [
                "hc",
                "machine",
                "add",
                "--name",
                "wsl",
                "--via",
                "wsl.exe -d Ubuntu -e sh -c",
                "--temp"
            ]
        );
    }

    #[test]
    fn ssh_config_hosts_skip_patterns_and_match_blocks() {
        let text = "# comment\nHost *\n  User nobody\nHost box box-alias\n  HostName 10.0.0.7\n  User me\nHost lab\nHost web*\nMatch host x\n  User ignored\nhost Lower\n  hostname=low.example\n";
        let mut hosts = Vec::new();
        parse_ssh_config(text, &mut hosts);
        let names: Vec<_> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, vec!["box", "lab", "Lower"]);
        assert_eq!(hosts[0].hostname.as_deref(), Some("10.0.0.7"));
        assert_eq!(hosts[0].user.as_deref(), Some("me"));
        assert_eq!(hosts[2].hostname.as_deref(), Some("low.example"));
        // The same name twice is listed once.
        parse_ssh_config("Host box\n  HostName other\n", &mut hosts);
        assert_eq!(hosts.len(), 3);
    }

    #[test]
    fn includes_are_followed_and_a_pattern_matches_files() {
        let dir = std::env::temp_dir().join(format!("dogr-ssh-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".ssh/config.d")).unwrap();
        std::fs::write(dir.join(".ssh/config"), "Include config.d/*\nHost direct\n").unwrap();
        std::fs::write(
            dir.join(".ssh/config.d/a-work"),
            "Host work\n  HostName 10.0.0.1\n",
        )
        .unwrap();
        std::fs::write(dir.join(".ssh/config.d/b-lab"), "Host lab\n").unwrap();
        std::fs::write(dir.join(".ssh/config.d/skip.txt"), "Host nope\n").unwrap();
        let hosts = ssh_hosts_of_file(&dir.join(".ssh/config"), &dir);
        let names: Vec<_> = hosts.iter().map(|h| h.alias.as_str()).collect();
        // The files of the pattern come first, in name order, because the `Include` stands first.
        assert_eq!(names, vec!["work", "lab", "nope", "direct"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn glob_matching_follows_star_and_question_mark() {
        assert!(glob_matches("*", "anything"));
        assert!(glob_matches("a-*", "a-work"));
        assert!(!glob_matches("a-*", "b-work"));
        assert!(glob_matches("c?nfig", "config"));
        assert!(!glob_matches("c?nfig", "cnfig"));
        assert!(glob_matches("*.conf", "x.conf"));
        assert!(!glob_matches("*.conf", "x.conf.bak"));
    }

    #[test]
    fn a_missing_config_file_adds_no_hosts() {
        let none = ssh_hosts_of_file(
            std::path::Path::new("/nonexistent/ssh/config"),
            std::path::Path::new("/nonexistent"),
        );
        assert!(none.is_empty());
    }
}
