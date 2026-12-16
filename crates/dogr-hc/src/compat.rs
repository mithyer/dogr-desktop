//! Whether a running herdr-core can serve this app: the protocol generation, the oldest version and the abilities the
//! app uses, read from what the connection reports about itself (`dogr_shell::herdr::Connection::info`).
//!
//! DOGR: the check of herdr-app's `src/hc.rs` (copied at 2d1464e, Apache-2.0, see NOTICE), moved here when the
//! connection code moved to the library. The rules are the same; the vocabulary is the library's (a generation, a version
//! and [`Capability`] values, not the names of wire methods).
// TEST:compat::tests (this file), link_live[the_window_connects_and_the_core_answers] (crates/dogr-hc/tests/link_live.rs)
use dogr_shell::tested::{Relation, relation};
use dogr_shell::{BackendInfo, Capability};

/// The supported core API generation; a generation change requires a matching app update.
pub const GENERATION: u64 = 1;

/// What the app uses of a core: a core that lacks one of them can't run it. Each is a connection-wide ability the library
/// names; `Connection::info` derives it from the methods the core's hello lists (attach, `run`, documents and events).
///
/// The calls that always come with these in a generation 1 core (`terminal.list`, `kill`, `label`, `keep`, `doc.set`) are no
/// longer listed one by one: the generation and the oldest version stand for them.
pub const NEEDS: &[Capability] = &[
    Capability::TerminalAttach,
    Capability::TerminalAdmin,
    Capability::Documents,
    Capability::AgentStatus,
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
    /// It lacks abilities the app uses (an unusual build): update the core. The texts are the abilities' names.
    Missing(Vec<String>),
}

/// The oldest core this app works with (`distribution/core-version`).
pub fn core_min() -> &'static str {
    include_str!("../distribution/core-version").trim()
}

/// Whether a core's report says it can serve this app.
///
/// A version with no number at all (a core that did not say what it is) counts as too old: the library compares such a text
/// as `Relation::Unknown` and never refuses by it, so the refusal is made here, before the comparison.
///
/// # Parameters
/// - `info`: what the connection says about the core (`Connection::info()`): generation, version, abilities.
///
/// # Returns
/// `Ok` when the core fits, else what is wrong with it.
// TEST:compat::tests[a_core_that_fits_passes, an_older_or_newer_core_is_told_apart, a_core_with_no_readable_version_is_too_old, a_missing_ability_is_named]
pub fn check(info: &BackendInfo) -> Result<(), Mismatch> {
    let generation = info.generation.map_or(0, u64::from);
    if generation > GENERATION {
        return Err(Mismatch::Newer { generation });
    }
    let have = info.version.clone();
    let readable = relation(&have, "0") != Relation::Unknown;
    if generation < GENERATION || !readable || relation(&have, core_min()) == Relation::Older {
        return Err(Mismatch::TooOld {
            have,
            need: core_min().to_owned(),
        });
    }
    let missing: Vec<String> = NEEDS
        .iter()
        .filter(|capability| !info.supports(**capability))
        .map(|capability| format!("{capability:?}"))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(Mismatch::Missing(missing))
    }
}

/// Whether a core that is not herdr-core (a dogr-backend) can serve this app: only what the connection reports about its
/// protocol and its abilities counts. Its version line is its own (`dgrn X.Y.Z`, not a herdr-core number), so it is not
/// compared with [`core_min`]; a core that is older than what the library was tested with is only reminded of on the
/// settings page (`version_note`), never refused. A report with no generation is accepted for the same reason: that
/// number belongs to herdr-core's protocol history.
///
/// # Parameters
/// - `info`: what the connection says about the core (`Connection::info()`).
///
/// # Returns
/// `Ok` when the core speaks no newer generation than [`GENERATION`] and has every ability of [`NEEDS`]; else
/// [`Mismatch::Newer`] or [`Mismatch::Missing`] (never [`Mismatch::TooOld`]).
// TEST:compat::tests[a_core_of_another_kind_is_checked_by_generation_and_abilities_only]
pub fn check_abilities(info: &BackendInfo) -> Result<(), Mismatch> {
    let generation = info.generation.map_or(0, u64::from);
    if generation > GENERATION {
        return Err(Mismatch::Newer { generation });
    }
    let missing: Vec<String> = NEEDS
        .iter()
        .filter(|capability| !info.supports(**capability))
        .map(|capability| format!("{capability:?}"))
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
    use dogr_shell::{BackendKind, CapabilityScope, ScopedCapability};

    /// What a core of this generation and the given version reports, with the abilities in `with`.
    fn report(generation: Option<u32>, version: &str, with: &[Capability]) -> BackendInfo {
        BackendInfo {
            kind: BackendKind::Herdr,
            version: version.to_owned(),
            generation,
            revision: None,
            capabilities: with
                .iter()
                .map(|capability| ScopedCapability {
                    capability: *capability,
                    scope: CapabilityScope::Connection,
                })
                .collect(),
        }
    }

    /// The report of a core that fits.
    fn fitting() -> BackendInfo {
        report(Some(GENERATION as u32), core_min(), NEEDS)
    }

    /// A dogr-backend's own version line is never compared with herdr-core's oldest version; only its generation and its
    /// abilities decide.
    #[test]
    fn a_core_of_another_kind_is_checked_by_generation_and_abilities_only() {
        let mut dgrn = report(Some(GENERATION as u32), "0.0.5", NEEDS);
        dgrn.kind = BackendKind::DogrBackend;
        assert_eq!(check_abilities(&dgrn), Ok(()));
        // A number below herdr-core's oldest version is too old for herdr-core's rule, which is why the other rule exists.
        assert!(matches!(check(&dgrn), Err(Mismatch::TooOld { .. })));
        // No generation and no readable version are accepted.
        dgrn.generation = None;
        dgrn.version = "unknown".into();
        assert_eq!(check_abilities(&dgrn), Ok(()));
        // A newer generation and a missing ability are refused.
        dgrn.generation = Some(GENERATION as u32 + 1);
        assert_eq!(
            check_abilities(&dgrn),
            Err(Mismatch::Newer {
                generation: GENERATION + 1
            })
        );
        let lacking = report(Some(GENERATION as u32), "0.1.23", &NEEDS[..2]);
        assert!(matches!(
            check_abilities(&lacking),
            Err(Mismatch::Missing(_))
        ));
    }

    #[test]
    fn a_core_that_fits_passes() {
        assert_eq!(check(&fitting()), Ok(()));
        // A newer version of the same generation is fine.
        let mut newer = fitting();
        newer.version = "99.0.0".into();
        assert_eq!(check(&newer), Ok(()));
        // The words around the number do not matter (`hc ` and a suffix).
        let mut worded = fitting();
        worded.version = format!("hc {}-rc1", core_min());
        assert_eq!(check(&worded), Ok(()));
    }

    #[test]
    fn an_older_or_newer_core_is_told_apart() {
        let mut old = fitting();
        old.version = "0.0.1".into();
        assert_eq!(
            check(&old),
            Err(Mismatch::TooOld {
                have: "0.0.1".into(),
                need: core_min().into()
            })
        );
        let mut next = fitting();
        next.generation = Some(GENERATION as u32 + 1);
        assert_eq!(
            check(&next),
            Err(Mismatch::Newer {
                generation: GENERATION + 1
            })
        );
        // No generation at all is an old core.
        let mut none = fitting();
        none.generation = None;
        assert!(matches!(check(&none), Err(Mismatch::TooOld { .. })));
    }

    /// The library compares a text with no number as `Unknown` and never refuses; the window still does, as it did when
    /// such a version counted as 0.0.0.
    #[test]
    fn a_core_with_no_readable_version_is_too_old() {
        for have in ["unknown", "", "none"] {
            let mut hello = fitting();
            hello.version = have.into();
            assert!(
                matches!(check(&hello), Err(Mismatch::TooOld { .. })),
                "{have:?}"
            );
        }
    }

    #[test]
    fn a_missing_ability_is_named() {
        let hello = report(
            Some(GENERATION as u32),
            core_min(),
            &[Capability::TerminalAdmin, Capability::TerminalAttach],
        );
        let Err(Mismatch::Missing(missing)) = check(&hello) else {
            panic!("abilities are missing");
        };
        assert_eq!(missing, ["Documents", "AgentStatus"]);
    }

    /// The core's child lifetime default arrived with `core_min()`: older cores need an update.
    #[test]
    fn cores_without_the_new_child_lifetime_default_require_an_update() {
        for have in ["0.1.11", "0.1.12"] {
            let mut hello = fitting();
            hello.version = have.into();
            assert!(matches!(check(&hello), Err(Mismatch::TooOld { .. })));
        }
        assert_eq!(check(&fitting()), Ok(()));
    }

    /// With one ability present, the list of missing ones is the rest of `NEEDS`, in order.
    #[test]
    fn the_missing_abilities_are_the_rest_of_the_list() {
        let hello = report(Some(GENERATION as u32), core_min(), &NEEDS[..1]);
        assert_eq!(
            check(&hello),
            Err(Mismatch::Missing(
                NEEDS[1..].iter().map(|c| format!("{c:?}")).collect()
            ))
        );
    }
}
