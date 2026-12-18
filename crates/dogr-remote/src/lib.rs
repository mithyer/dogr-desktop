//! Local SSH setup helpers shared across all remote SSH backends (herdr-core, dogr-backend, Rex).
//!
//! Provides local default key discovery and on-demand `id_ed25519` generation ([`keys`]), host-key probing and
//! SHA-256 fingerprint confirmation ([`host_key`]), and one-time passwordless key deployment via `SSH_ASKPASS`
//! ([`askpass`]).
//!
//! Passwords are never saved to disk or configuration, never passed on command lines, and never logged.
// TEST:keys::tests, host_key::tests, askpass::tests
pub mod askpass;
pub mod host_key;
pub mod keys;

pub use askpass::{DeployError, deploy_public_key};
pub use host_key::{
    HostKeyEntry, HostKeyError, HostKeyOutcome, HostKeyPrompt, ResolvedHostConfig, SshDest,
    SshTools, check_host_key, resolve_config, trust_host_key,
};
pub use keys::{
    KeyError, LocalKey, ensure_default_key, ensure_default_key_in, find_default_key,
    find_default_key_in, parse_public_key_line, sha256_fingerprint,
};
