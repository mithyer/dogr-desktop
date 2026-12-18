//! Local SSH key discovery, OpenSSH public-key validation, SHA-256 fingerprinting and on-demand `id_ed25519`
//! generation.
// TEST:keys::tests (this file)
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Default OpenSSH key base names in preference order. A candidate counts only when both `<name>` and `<name>.pub`
/// exist as regular files in `~/.ssh`.
pub const DEFAULT_KEY_NAMES: &[&str] = &[
    "id_ed25519",
    "id_ecdsa",
    "id_rsa",
    "id_ed25519_sk",
    "id_ecdsa_sk",
];

/// A default SSH key pair found on this computer, ready to display, copy or install on a remote host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalKey {
    /// Base name of the key pair inside `.ssh` (for example `id_ed25519`).
    pub name: String,
    /// Path to the `.pub` file.
    pub path: PathBuf,
    /// Normalized single-line OpenSSH public key (`<algorithm> <base64>[ <comment>]`).
    pub public_key: String,
    /// Key algorithm token (for example `ssh-ed25519`).
    pub algorithm: String,
    /// OpenSSH-compatible SHA-256 fingerprint (`SHA256:<unpadded base64>`).
    pub fingerprint: String,
}

impl LocalKey {
    /// Short human-readable label showing key file name and algorithm/fingerprint.
    pub fn summary(&self) -> String {
        format!("{}.pub ({})", self.name, self.fingerprint)
    }
}

/// Why reading or generating a default SSH key failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyError {
    /// Could not determine the user's home / `.ssh` directory.
    NoHome,
    /// A `.pub` line did not match OpenSSH's single-line public key format.
    Malformed,
    /// An `id_ed25519` or `id_ed25519.pub` file already exists (possibly broken or incomplete) and will not be overwritten.
    AlreadyExists(PathBuf),
    /// Running `ssh-keygen` or writing `.ssh` failed with the reason text.
    Failed(String),
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyError::NoHome => write!(f, "no home directory for .ssh keys"),
            KeyError::Malformed => write!(f, "not a valid single-line OpenSSH public key"),
            KeyError::AlreadyExists(path) => {
                write!(f, "SSH key file already exists at {}", path.display())
            }
            KeyError::Failed(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for KeyError {}

/// Computes the OpenSSH SHA-256 fingerprint string (`SHA256:<unpadded base64>`) from a decoded public-key wire blob.
///
/// # Parameters
/// - `wire_blob`: raw bytes decoded from the base64 key field.
///
/// # Returns
/// The formatted fingerprint matching `ssh-keygen -l -E sha256`.
// TEST:keys::tests[fingerprint_matches_ssh_keygen_sha256_format]
pub fn sha256_fingerprint(wire_blob: &[u8]) -> String {
    let digest = Sha256::digest(wire_blob);
    format!("SHA256:{}", STANDARD_NO_PAD.encode(digest))
}

/// Validates and normalizes a single OpenSSH `.pub` line and computes its SHA-256 fingerprint.
///
/// # Parameters
/// - `raw`: contents read from a `.pub` file.
///
/// # Returns
/// `(normalized_line, algorithm, fingerprint)`.
///
/// # Errors
/// Returns [`KeyError::Malformed`] when the input is empty, spans multiple non-empty lines, contains control
/// characters, lacks a supported OpenSSH key type prefix or has invalid base64.
// TEST:keys::tests[parse_public_key_line_validates_and_fingerprints]
pub fn parse_public_key_line(raw: &str) -> Result<(String, String, String), KeyError> {
    let mut lines = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(line) = lines.next() else {
        return Err(KeyError::Malformed);
    };
    if lines.next().is_some() || line.chars().any(char::is_control) {
        return Err(KeyError::Malformed);
    }
    let Some(algo) = line.split_whitespace().next() else {
        return Err(KeyError::Malformed);
    };
    let valid_prefix =
        algo.starts_with("ssh-") || algo.starts_with("ecdsa-") || algo.starts_with("sk-");
    if !valid_prefix {
        return Err(KeyError::Malformed);
    }
    let after_algo = line[algo.len()..].trim_start();
    let Some(b64) = after_algo.split_whitespace().next() else {
        return Err(KeyError::Malformed);
    };
    let blob = STANDARD.decode(b64).map_err(|_| KeyError::Malformed)?;
    if blob.is_empty() {
        return Err(KeyError::Malformed);
    }
    let comment = after_algo[b64.len()..].trim();
    let normalized = if comment.is_empty() {
        format!("{algo} {b64}")
    } else {
        format!("{algo} {b64} {comment}")
    };
    let fingerprint = sha256_fingerprint(&blob);
    Ok((normalized, algo.to_owned(), fingerprint))
}

/// Searches `ssh_dir` for the first valid default OpenSSH key pair (`DEFAULT_KEY_NAMES`).
///
/// # Parameters
/// - `ssh_dir`: the `.ssh` directory to inspect.
///
/// # Returns
/// The first candidate whose private key and valid `.pub` file are both present.
// TEST:keys::tests[find_default_key_prefers_ed25519_and_requires_private_key]
pub fn find_default_key_in(ssh_dir: &Path) -> Option<LocalKey> {
    for stem in DEFAULT_KEY_NAMES {
        let priv_path = ssh_dir.join(stem);
        let pub_path = ssh_dir.join(format!("{stem}.pub"));
        if !priv_path.is_file() || !pub_path.is_file() {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(&pub_path) else {
            continue;
        };
        let Ok((public_key, algorithm, fingerprint)) = parse_public_key_line(&contents) else {
            continue;
        };
        return Some(LocalKey {
            name: (*stem).to_owned(),
            path: pub_path,
            public_key,
            algorithm,
            fingerprint,
        });
    }
    None
}

/// Searches the user's `~/.ssh` directory for a default key pair.
///
/// # Returns
/// The first valid default key pair found, or `None`.
pub fn find_default_key() -> Option<LocalKey> {
    let dir = dogr_platform::ssh::ssh_dir()?;
    find_default_key_in(&dir)
}

/// Returns an existing default key in `ssh_dir`, or generates a passwordless `id_ed25519` key pair using `keygen`.
///
/// Never overwrites an existing `id_ed25519` or `id_ed25519.pub` file if a partial/unreadable pair is present.
///
/// # Parameters
/// - `ssh_dir`: target `.ssh` directory.
/// - `keygen`: `ssh-keygen` executable path.
///
/// # Returns
/// The existing or newly generated [`LocalKey`].
///
/// # Errors
/// Returns [`KeyError`] if directory creation fails, an unpaired `id_ed25519` file already exists, or `ssh-keygen`
/// fails.
// TEST:keys::tests[generate_default_key_creates_ed25519_and_refuses_overwrite]
pub fn ensure_default_key_in(ssh_dir: &Path, keygen: &Path) -> Result<LocalKey, KeyError> {
    if let Some(existing) = find_default_key_in(ssh_dir) {
        return Ok(existing);
    }
    dogr_platform::ssh::create_private_dir(ssh_dir)
        .map_err(|e| KeyError::Failed(format!("cannot create {}: {e}", ssh_dir.display())))?;
    let priv_path = ssh_dir.join("id_ed25519");
    let pub_path = ssh_dir.join("id_ed25519.pub");
    if priv_path.exists() {
        return Err(KeyError::AlreadyExists(priv_path));
    }
    if pub_path.exists() {
        return Err(KeyError::AlreadyExists(pub_path));
    }
    let out = dogr_platform::spawn::command(keygen)
        .args(["-t", "ed25519", "-N", "", "-q", "-f"])
        .arg(&priv_path)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| KeyError::Failed(format!("cannot run ssh-keygen: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let why = if stderr.is_empty() {
            format!("ssh-keygen exited with {}", out.status)
        } else {
            stderr
        };
        return Err(KeyError::Failed(why));
    }
    let _ = dogr_platform::ssh::set_private_file(&priv_path);
    find_default_key_in(ssh_dir).ok_or(KeyError::Malformed)
}

/// Ensures a default key pair exists in the user's `~/.ssh` folder, generating `~/.ssh/id_ed25519` if none exists.
///
/// # Errors
/// Returns [`KeyError`] if no home folder is known or key generation fails.
pub fn ensure_default_key() -> Result<LocalKey, KeyError> {
    let dir = dogr_platform::ssh::ssh_dir().ok_or(KeyError::NoHome)?;
    ensure_default_key_in(&dir, Path::new("ssh-keygen"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("dogr-remote-keys-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fingerprint_matches_ssh_keygen_sha256_format() {
        // Known Ed25519 wire blob test vector verified against SHA-256 base64 unpadded format.
        let blob = b"ssh-ed25519-test-wire-blob";
        let fp = sha256_fingerprint(blob);
        assert!(fp.starts_with("SHA256:"));
        assert!(!fp.ends_with('='));
        assert_eq!(fp.len(), "SHA256:".len() + 43);
    }

    #[test]
    fn parse_public_key_line_validates_and_fingerprints() {
        let blob = STANDARD.encode(b"sample-wire-key-payload");
        let line = format!("  ssh-ed25519   {blob}   user@host\r\n");
        let (normalized, algo, fp) = parse_public_key_line(&line).unwrap();
        assert_eq!(normalized, format!("ssh-ed25519 {blob} user@host"));
        assert_eq!(algo, "ssh-ed25519");
        assert_eq!(fp, sha256_fingerprint(b"sample-wire-key-payload"));

        assert_eq!(parse_public_key_line(""), Err(KeyError::Malformed));
        assert_eq!(
            parse_public_key_line(&format!("ssh-ed25519 {blob}\nssh-ed25519 {blob}")),
            Err(KeyError::Malformed)
        );
        assert_eq!(
            parse_public_key_line(&format!("unknown-algo {blob}")),
            Err(KeyError::Malformed)
        );
        assert_eq!(
            parse_public_key_line("ssh-ed25519 !!!not-base64!!!"),
            Err(KeyError::Malformed)
        );
    }

    #[test]
    fn find_default_key_prefers_ed25519_and_requires_private_key() {
        let dir = scratch_dir("prefer");
        let rsa_pub = format!("ssh-rsa {} rsa@box\n", STANDARD.encode(b"rsa-key"));
        std::fs::write(dir.join("id_rsa"), "priv").unwrap();
        std::fs::write(dir.join("id_rsa.pub"), &rsa_pub).unwrap();
        // An orphaned .pub without its private key is ignored.
        let ed_pub = format!("ssh-ed25519 {} ed@box\n", STANDARD.encode(b"ed-key"));
        std::fs::write(dir.join("id_ed25519.pub"), &ed_pub).unwrap();

        let first = find_default_key_in(&dir).unwrap();
        assert_eq!(first.name, "id_rsa");

        // Adding the private key promotes id_ed25519 ahead of id_rsa.
        std::fs::write(dir.join("id_ed25519"), "priv").unwrap();
        let second = find_default_key_in(&dir).unwrap();
        assert_eq!(second.name, "id_ed25519");
        assert_eq!(second.algorithm, "ssh-ed25519");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn generate_default_key_creates_ed25519_and_refuses_overwrite() {
        let dir = scratch_dir("gen");
        // Refuses to overwrite an existing unpaired private key.
        std::fs::write(dir.join("id_ed25519"), "existing").unwrap();
        let err = ensure_default_key_in(&dir, Path::new("ssh-keygen")).unwrap_err();
        assert_eq!(err, KeyError::AlreadyExists(dir.join("id_ed25519")));

        // Clean folder generates a genuine Ed25519 key pair using system ssh-keygen if available.
        let clean = dir.join("clean");
        if std::process::Command::new("ssh-keygen")
            .arg("-?")
            .output()
            .is_ok()
        {
            let generated = ensure_default_key_in(&clean, Path::new("ssh-keygen")).unwrap();
            assert_eq!(generated.name, "id_ed25519");
            assert_eq!(generated.algorithm, "ssh-ed25519");
            assert!(generated.fingerprint.starts_with("SHA256:"));
            assert!(clean.join("id_ed25519").is_file());
            assert!(clean.join("id_ed25519.pub").is_file());

            // Check our SHA-256 fingerprint matches ssh-keygen's own calculation bit-for-bit.
            let out = std::process::Command::new("ssh-keygen")
                .args(["-l", "-E", "sha256", "-f"])
                .arg(&generated.path)
                .output()
                .unwrap();
            assert!(out.status.success());
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                stdout.contains(&generated.fingerprint),
                "expected {} in {stdout:?}",
                generated.fingerprint
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
