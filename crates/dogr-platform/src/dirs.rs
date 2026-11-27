//! Where the app keeps its own files (the settings, the user's theme files). One answer per operating system, here, so
//! shared code never branches on the system itself.
//!
//! `DOGR_CONFIG_DIR` overrides the place on every system: tests and checks point it at a scratch folder so they never
//! touch the person's real settings.
use std::ffi::OsString;
use std::path::PathBuf;

/// The name of the environment variable that moves the settings folder.
pub const CONFIG_DIR_VAR: &str = "DOGR_CONFIG_DIR";

/// The folder for the app's settings and the user's themes.
///
/// macOS: `~/Library/Application Support/dev.dogr.desktop`. Linux and other Unix: `$XDG_CONFIG_HOME/dogr-desktop`, else
/// `~/.config/dogr-desktop`. Windows: `%APPDATA%\Dogr Desktop`. The folder is not created here.
///
/// # Returns
/// The path, or `None` when the system gives no home (then the app runs without saved settings).
/// TEST:dirs::tests
pub fn config_dir() -> Option<PathBuf> {
    config_dir_from(&|name| std::env::var_os(name))
}

/// [`config_dir`] with the environment passed in, so a test needs no real environment variables.
///
/// # Parameters
/// - `env`: reads an environment variable by name.
pub fn config_dir_from(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    // An empty value counts as not set, like the shells and the XDG rules treat it.
    let get = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = get(CONFIG_DIR_VAR) {
        return Some(dir);
    }
    #[cfg(target_os = "macos")]
    {
        get("HOME").map(|home| home.join("Library/Application Support/dev.dogr.desktop"))
    }
    #[cfg(windows)]
    {
        get("APPDATA").map(|dir| dir.join("Dogr Desktop"))
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        get("XDG_CONFIG_HOME")
            .or_else(|| get("HOME").map(|home| home.join(".config")))
            .map(|dir| dir.join("dogr-desktop"))
    }
}

#[cfg(test)]
mod tests {
    use super::{CONFIG_DIR_VAR, config_dir_from};
    use std::ffi::OsString;
    use std::path::PathBuf;

    /// A fake environment from pairs.
    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn the_override_wins_everywhere() {
        let got = config_dir_from(&env(&[(CONFIG_DIR_VAR, "/tmp/x"), ("HOME", "/home/a")]));
        assert_eq!(got, Some(PathBuf::from("/tmp/x")));
    }

    #[test]
    fn an_empty_override_is_ignored() {
        let got = config_dir_from(&env(&[(CONFIG_DIR_VAR, ""), ("HOME", "/home/a")]));
        assert_ne!(got, Some(PathBuf::from("")));
    }

    #[test]
    fn no_home_gives_nothing() {
        assert_eq!(config_dir_from(&env(&[])), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_uses_application_support() {
        let got = config_dir_from(&env(&[("HOME", "/Users/a")]));
        assert_eq!(
            got,
            Some(PathBuf::from(
                "/Users/a/Library/Application Support/dev.dogr.desktop"
            ))
        );
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    #[test]
    fn unix_prefers_xdg_config_home() {
        let got = config_dir_from(&env(&[("XDG_CONFIG_HOME", "/c"), ("HOME", "/home/a")]));
        assert_eq!(got, Some(PathBuf::from("/c/dogr-desktop")));
        let got = config_dir_from(&env(&[("HOME", "/home/a")]));
        assert_eq!(got, Some(PathBuf::from("/home/a/.config/dogr-desktop")));
    }
}
