//! The page that stands where the terminal would be while there is no herdr-core the window can use.
//!
//! herdr-app shows a whole setup window for this; here it is a page in the terminal column, because the columns beside it
//! (machines, spaces) are simply empty without a core. Two cases (see [`Need`]): herdr-core is not on this computer
//! (install it, or point at the one that is somewhere else), or it is there and the connection to it failed (try again).
//! A core that is too old is not a case of its own: the window updates it by itself (`session::connect`).
//!
//! This file is the plain data: which page, what stage it is in, and which text a failure gets. The drawing and the
//! actions are in `ui/setup_area.rs`.
use dogr_hc::install::InstallError;
use dogr_shell::BackendKind;
use gpui_kit::SharedString;

/// Why the page is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// No herdr-core was found on this computer.
    Install,
    /// A core was found but the connection to it failed; the text says why (data from the connection, shown as it is).
    Connect(String),
}

impl Need {
    /// The page to show for a failed start.
    ///
    /// # Parameters
    /// - `found`: whether a herdr-core program was found on this computer (`dogr_hc::core_bin::found`).
    /// - `why`: what the failed start said.
    ///
    /// # Returns
    /// [`Need::Connect`] when a core was found (the problem is the connection), else [`Need::Install`].
    // TEST:setup::tests[a_missing_core_gets_the_install_page_and_a_found_one_the_connection_page]
    pub fn of(found: bool, why: &str) -> Need {
        if found {
            Need::Connect(why.to_owned())
        } else {
            Need::Install
        }
    }
}

/// What the page is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Waiting for the person to choose.
    Offer,
    /// The installer is running (the buttons wait).
    Installing,
    /// The last try did not work.
    Failed(Failure),
}

/// What went wrong, as a text key and the data to show after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The key of the sentence that says what happened.
    pub key: &'static str,
    /// Optional program name filled into the sentence's `%@` place (for example `herdr-core` or `dogr-backend`).
    pub arg: Option<&'static str>,
    /// What the computer said (a program name, curl's or the script's last lines, a path): shown as it is, under the
    /// sentence.
    pub detail: Option<String>,
}

impl Failure {
    /// A failure whose sentence takes no placeholder argument.
    ///
    /// # Parameters
    /// - `key`: the key of the sentence that says what happened.
    /// - `detail`: optional raw detail shown under the sentence.
    pub fn plain(key: &'static str, detail: Option<String>) -> Self {
        Failure {
            key,
            arg: None,
            detail,
        }
    }

    /// The failure sentence in the active language, filling [`Failure::arg`] when present.
    pub fn text(&self) -> SharedString {
        match self.arg {
            Some(arg) => crate::i18n::tf(self.key, &[&arg]),
            None => crate::i18n::t(self.key),
        }
    }
}

/// The words for a failed installation.
///
/// # Parameters
/// - `error`: why the installation did not finish.
// TEST:setup::tests[every_install_failure_has_words]
pub fn failure_of(error: &InstallError) -> Failure {
    let (key, arg, detail) = match error {
        InstallError::Unsupported => ("desktop.setup.error.unsupported", None, None),
        InstallError::MissingTool(name) => {
            ("desktop.setup.error.tool", None, Some((*name).to_owned()))
        }
        InstallError::Download(said) => ("desktop.setup.error.download", None, Some(said.clone())),
        InstallError::Script(said) => ("desktop.setup.error.script", None, Some(said.clone())),
        InstallError::NotFound => (
            "desktop.setup.error.notFound",
            Some(crate::version_note::program_name(BackendKind::Herdr)),
            None,
        ),
    };
    Failure {
        key,
        arg,
        // An empty detail is nothing to show.
        detail: detail.filter(|d| !d.trim().is_empty()),
    }
}

/// The words for a failed installation of dogr-backend (the add panel's button). The sentences about the installer
/// itself (a missing program, a download, a script) are the same as for herdr-core's; an unsupported OS keeps its own
/// sentence and a missing binary fills `dogr-backend` into the shared not-found sentence.
///
/// # Parameters
/// - `error`: why the installation did not finish.
// TEST:setup::tests[the_dogr_backend_install_names_its_own_program]
pub fn dgrn_failure_of(error: &InstallError) -> Failure {
    let mut failure = failure_of(error);
    match error {
        InstallError::Unsupported => {
            failure.key = "desktop.add.dgrn.install.error.unsupported";
        }
        InstallError::NotFound => {
            failure.arg = Some(crate::version_note::program_name(BackendKind::DogrBackend));
        }
        _ => {}
    }
    failure
}

/// The words for a file the person chose that is not herdr-core.
///
/// # Parameters
/// - `path`: what they chose.
// TEST:setup::tests[a_file_that_is_not_the_core_names_the_file]
pub fn not_a_core(path: &str) -> Failure {
    Failure::plain("desktop.setup.error.notCore", Some(path.to_owned()))
}

/// Where the installer puts herdr-core, as the page says it (a short form with the home folder written as `~`).
///
/// # Parameters
/// - `bin_dir`: the folder.
/// - `home`: the person's home folder.
// TEST:setup::tests[the_install_place_is_written_short]
pub fn place_text(bin_dir: &std::path::Path, home: &std::path::Path) -> String {
    match bin_dir.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => bin_dir.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// No core found means the install page; a core that is there but does not answer means the connection page with
    /// what it said.
    // TEST:setup[Need::of]
    #[test]
    fn a_missing_core_gets_the_install_page_and_a_found_one_the_connection_page() {
        assert_eq!(Need::of(false, "connect: no"), Need::Install);
        assert_eq!(
            Need::of(true, "connect: no"),
            Need::Connect("connect: no".to_owned())
        );
    }

    /// Every way the installation can fail has a sentence; the data that goes after it is kept only when there is some.
    // TEST:setup[failure_of]
    #[test]
    fn every_install_failure_has_words() {
        let all = [
            InstallError::Unsupported,
            InstallError::MissingTool("curl"),
            InstallError::Download("curl: (6) Could not resolve host".to_owned()),
            InstallError::Script("exit 3".to_owned()),
            InstallError::NotFound,
        ];
        for error in &all {
            assert!(failure_of(error).key.starts_with("desktop.setup.error."));
        }
        assert_eq!(
            failure_of(&InstallError::MissingTool("tar"))
                .detail
                .as_deref(),
            Some("tar")
        );
        assert_eq!(failure_of(&InstallError::NotFound).detail, None);
        assert_eq!(
            failure_of(&InstallError::Script("  \n".into())).detail,
            None
        );
    }

    /// The sentence that names the program says dogr-backend; the others are shared with herdr-core's installer, and
    /// the detail is kept as it is.
    // TEST:setup[dgrn_failure_of]
    #[test]
    fn the_dogr_backend_install_names_its_own_program() {
        assert_eq!(
            dgrn_failure_of(&InstallError::Unsupported).key,
            "desktop.add.dgrn.install.error.unsupported"
        );
        let not_found = dgrn_failure_of(&InstallError::NotFound);
        assert_eq!(not_found.key, "desktop.setup.error.notFound");
        assert_eq!(not_found.arg, Some("dogr-backend"));
        assert_eq!(failure_of(&InstallError::NotFound).arg, Some("herdr-core"));
        let download = dgrn_failure_of(&InstallError::Download("curl: (22) 404".to_owned()));
        assert_eq!(download.key, "desktop.setup.error.download");
        assert_eq!(download.detail.as_deref(), Some("curl: (22) 404"));
        assert_eq!(
            dgrn_failure_of(&InstallError::MissingTool("tar"))
                .detail
                .as_deref(),
            Some("tar")
        );
        // The keys are picked by a `match`, which the scan of literal calls does not see: each has twelve texts, and
        // parameterized ones substitute the backend name cleanly in every language.
        for error in [
            InstallError::Unsupported,
            InstallError::MissingTool("curl"),
            InstallError::Download(String::new()),
            InstallError::Script(String::new()),
            InstallError::NotFound,
        ] {
            for failure in [failure_of(&error), dgrn_failure_of(&error)] {
                match failure.arg {
                    Some(arg) => {
                        let rows = crate::i18n::twelve_texts_with(failure.key, &[&arg])
                            .unwrap_or_else(|why| panic!("{error:?}: {why}"));
                        for (lang, text) in rows {
                            assert!(
                                text.contains(arg),
                                "{lang} ({}) missed {arg:?}: {text:?}",
                                failure.key
                            );
                        }
                    }
                    None => {
                        crate::i18n::twelve_texts(failure.key)
                            .unwrap_or_else(|why| panic!("{error:?}: {why}"));
                    }
                }
            }
        }
    }

    /// The page names the file that was refused.
    // TEST:setup[not_a_core]
    #[test]
    fn a_file_that_is_not_the_core_names_the_file() {
        let failure = not_a_core("/usr/bin/hc");
        assert_eq!(failure.key, "desktop.setup.error.notCore");
        assert_eq!(failure.detail.as_deref(), Some("/usr/bin/hc"));
    }

    /// A folder in the home folder is written with `~`; another is written whole.
    // TEST:setup[place_text]
    #[test]
    fn the_install_place_is_written_short() {
        let home = Path::new("/Users/me");
        assert_eq!(
            place_text(Path::new("/Users/me/.local/bin"), home),
            "~/.local/bin"
        );
        assert_eq!(place_text(Path::new("/opt/hc"), home), "/opt/hc");
        assert_eq!(place_text(Path::new("/opt/hc"), Path::new("")), "/opt/hc");
    }
}
