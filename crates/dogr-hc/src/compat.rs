//! Whether a running herdr-core can serve this app: the protocol generation, the oldest version and the methods the
//! app calls, read from the core's hello (`dogr_shell::herdr::Connection::hello`).
//!
//! DOGR: the check of herdr-app's `src/hc.rs` (copied at 2d1464e, Apache-2.0, see NOTICE), moved here when the
//! connection code moved to the library. The rules are unchanged.
// TEST:compat::tests (this file), link_live[the_window_connects_and_the_core_answers] (crates/dogr-hc/tests/link_live.rs)
use serde_json::Value;

/// The supported core API generation; a generation change requires a matching app update.
pub const GENERATION: u64 = 1;

/// What the app calls on the core: a core without one of them can't run it.
pub const USES: &[&str] = &[
    "terminal.run",
    "terminal.list",
    "terminal.kill",
    "terminal.label",
    "terminal.attach",
    "terminal.keep",
    "doc.get",
    "doc.set",
    "events.subscribe",
];

/// Why a running core can't serve this app.
#[derive(Debug, Clone, PartialEq)]
pub enum Mismatch {
    /// Older than the oldest core this app works with: update the core.
    TooOld {
        /// The version the core says it runs.
        have: String,
        /// The oldest version this app works with.
        need: String,
    },
    /// A newer generation than this app speaks: update the app.
    Newer {
        /// The generation the core speaks.
        generation: u64,
    },
    /// It lacks methods the app calls (an unusual build): update the core.
    Missing(Vec<String>),
}

/// The oldest core this app works with (`distribution/core-version`).
pub fn core_min() -> &'static str {
    include_str!("../distribution/core-version").trim()
}

/// The three numbers of a version text (`hc 0.1.22`, `0.1.22-rc1`); a part that is not a number counts as 0.
fn semver(v: &str) -> (u64, u64, u64) {
    let mut p = v
        .trim()
        .trim_start_matches("hc ")
        .split(['.', '-'])
        .map(|n| n.parse::<u64>().unwrap_or(0));
    (
        p.next().unwrap_or(0),
        p.next().unwrap_or(0),
        p.next().unwrap_or(0),
    )
}

/// Whether a core's hello says it can serve this app.
///
/// # Parameters
/// - `hello`: the `result` of the core's hello (`Connection::hello()`): `generation`, `version`, `methods`.
///
/// # Returns
/// `Ok` when the core fits, else what is wrong with it.
// TEST:compat::tests[a_core_that_fits_passes, an_older_or_newer_core_is_told_apart, a_missing_method_is_named]
pub fn check(hello: &Value) -> Result<(), Mismatch> {
    let generation = hello.get("generation").and_then(Value::as_u64).unwrap_or(0);
    if generation > GENERATION {
        return Err(Mismatch::Newer { generation });
    }
    let have = hello
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0.0.0")
        .to_owned();
    if generation < GENERATION || semver(&have) < semver(core_min()) {
        return Err(Mismatch::TooOld {
            have,
            need: core_min().to_owned(),
        });
    }
    let methods: Vec<&str> = hello
        .get("methods")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let missing: Vec<String> = USES
        .iter()
        .filter(|m| !methods.contains(m))
        .map(|m| m.to_string())
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(Mismatch::Missing(missing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A hello of a core that fits.
    fn fitting() -> Value {
        json!({"generation": GENERATION, "version": core_min(), "methods": USES})
    }

    #[test]
    fn a_core_that_fits_passes() {
        assert_eq!(check(&fitting()), Ok(()));
        // A newer version of the same generation is fine.
        let mut newer = fitting();
        newer["version"] = json!("99.0.0");
        assert_eq!(check(&newer), Ok(()));
    }

    #[test]
    fn an_older_or_newer_core_is_told_apart() {
        let mut old = fitting();
        old["version"] = json!("0.0.1");
        assert_eq!(
            check(&old),
            Err(Mismatch::TooOld {
                have: "0.0.1".into(),
                need: core_min().into()
            })
        );
        let mut next = fitting();
        next["generation"] = json!(GENERATION + 1);
        assert_eq!(
            check(&next),
            Err(Mismatch::Newer {
                generation: GENERATION + 1
            })
        );
        // No generation at all is an old core.
        assert!(matches!(
            check(&json!({"version": core_min()})),
            Err(Mismatch::TooOld { .. })
        ));
    }

    #[test]
    fn a_missing_method_is_named() {
        let mut hello = fitting();
        hello["methods"] = json!(["terminal.run", "terminal.list"]);
        let Err(Mismatch::Missing(missing)) = check(&hello) else {
            panic!("methods are missing");
        };
        assert!(missing.contains(&"doc.get".to_owned()));
        assert!(!missing.contains(&"terminal.run".to_owned()));
    }

    /// The core's child lifetime default arrived with `core_min()`: older cores need an update.
    #[test]
    fn cores_without_the_new_child_lifetime_default_require_an_update() {
        for have in ["0.1.11", "0.1.12"] {
            let mut hello = fitting();
            hello["version"] = json!(have);
            assert!(matches!(check(&hello), Err(Mismatch::TooOld { .. })));
        }
        assert_eq!(check(&fitting()), Ok(()));
    }

    /// With one method present, the list of missing ones is the rest of `USES`, in order.
    #[test]
    fn the_missing_methods_are_the_rest_of_the_list() {
        let mut hello = fitting();
        hello["methods"] = json!(["terminal.run"]);
        assert_eq!(
            check(&hello),
            Err(Mismatch::Missing(
                USES[1..].iter().map(|m| m.to_string()).collect()
            ))
        );
    }

    #[test]
    fn versions_are_read_by_their_numbers() {
        assert!(semver("hc 0.1.22") > semver("0.1.9"));
        assert_eq!(semver("0.1.22-rc1"), (0, 1, 22));
        assert_eq!(semver("junk"), (0, 0, 0));
    }
}
