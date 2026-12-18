//! OpenSSH host-key verification, SHA-256 fingerprint capture and `known_hosts` trust updates.
//!
//! Host-key verification uses a two-step OpenSSH probe before sending any user credentials:
//! 1. Probe with `StrictHostKeyChecking=yes` and all authentication disabled (`PubkeyAuthentication=no`,
//!    `PasswordAuthentication=no`, `KbdInteractiveAuthentication=no`) against the user's real configuration.
//! 2. If OpenSSH reports an unknown or changed host key, capture the presented server key cleanly into a temporary
//!    `known_hosts` file with `StrictHostKeyChecking=accept-new`, parse its wire blob and format the `SHA256:...`
//!    fingerprint for explicit user confirmation.
// TEST:host_key::tests (this file)
use crate::keys::sha256_fingerprint;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use dogr_shell::ssh::SshTarget;
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic counter for private scratch directories created by this process.
static SCRATCH_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Executables used by host-key and askpass helpers. Tests point this struct at fake scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshTools {
    /// Path or command name of `ssh`.
    pub ssh: PathBuf,
    /// Path or command name of `ssh-keygen`.
    pub ssh_keygen: PathBuf,
}

impl Default for SshTools {
    fn default() -> Self {
        SshTools {
            ssh: PathBuf::from("ssh"),
            ssh_keygen: PathBuf::from("ssh-keygen"),
        }
    }
}

/// A parsed SSH destination accepted by system `ssh` (supports `host`, `user@host[:port]` and `ssh://user@host[:port]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshDest {
    /// Destination argument passed to `ssh` (`host` or `user@host`).
    pub destination: String,
    /// Explicit TCP port when supplied by the user.
    pub port: Option<u16>,
}

impl SshDest {
    /// Parses a user-supplied SSH destination string, validating characters via `dogr_shell::ssh::SshTarget`.
    ///
    /// # Parameters
    /// - `raw`: target text (`alias`, `user@host`, `user@host:2222` or `ssh://user@host:2222`).
    ///
    /// # Errors
    /// Returns [`HostKeyError::InvalidTarget`] when the destination is empty, carries paths/queries or contains
    /// characters `ssh` rejects.
    // TEST:host_key::tests[ssh_dest_parses_aliases_ports_and_ssh_urls]
    pub fn parse(raw: &str) -> Result<Self, HostKeyError> {
        let trimmed = raw.trim();
        let body = match trimmed.strip_prefix("ssh://") {
            Some(rest) => {
                if rest.contains(['/', '?', '#']) {
                    return Err(HostKeyError::InvalidTarget(
                        "ssh:// target cannot contain a path or query".to_owned(),
                    ));
                }
                rest
            }
            None => trimmed,
        };
        let target = SshTarget::parse(body).map_err(|e| HostKeyError::InvalidTarget(e.message))?;
        Ok(SshDest {
            destination: target.destination(),
            port: target.port(),
        })
    }

    /// Formats a clean display string (`destination` or `destination:port`).
    pub fn display(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.destination),
            None => self.destination.clone(),
        }
    }

    /// Appends `[-p port] [--] destination` to `args` for an `ssh` / `ssh -G` invocation.
    pub fn push_ssh_args(&self, args: &mut Vec<String>) {
        if let Some(port) = self.port {
            args.push("-p".to_owned());
            args.push(port.to_string());
        }
        args.push("--".to_owned());
        args.push(self.destination.clone());
    }
}

/// Host configuration subset resolved by `ssh -G` (respecting `~/.ssh/config` aliases, `Port`, `HostKeyAlias` and
/// `UserKnownHostsFile`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedHostConfig {
    /// Resolved host name (`hostname` from `ssh -G`).
    pub hostname: String,
    /// Resolved `hostkeyalias`, when set and not `none`.
    pub host_key_alias: Option<String>,
    /// Resolved TCP port (defaults to `22`).
    pub port: u16,
    /// Expanded user `known_hosts` paths in priority order.
    pub user_known_hosts_files: Vec<PathBuf>,
}

impl ResolvedHostConfig {
    /// Returns the OpenSSH lookup token (`host`, or `[host]:port` when `port != 22`), preferring `host_key_alias`.
    // TEST:host_key::tests[resolved_config_builds_lookup_name_and_expands_tilde]
    pub fn lookup_name(&self) -> String {
        let base = self
            .host_key_alias
            .as_deref()
            .filter(|a| !a.is_empty())
            .unwrap_or(&self.hostname);
        if self.port != 22 && !base.is_empty() {
            format!("[{base}]:{}", self.port)
        } else {
            base.to_owned()
        }
    }

    /// First writable user `known_hosts` path, falling back to `<home>/.ssh/known_hosts`.
    pub fn primary_known_hosts(&self, home: Option<&Path>) -> PathBuf {
        self.user_known_hosts_files
            .first()
            .cloned()
            .or_else(|| home.map(|h| h.join(".ssh/known_hosts")))
            .unwrap_or_else(|| PathBuf::from(".ssh/known_hosts"))
    }
}

/// One captured `known_hosts` line together with its parsed algorithm and SHA-256 fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyEntry {
    /// Exact line generated by OpenSSH (trimmed of trailing newline).
    pub raw_line: String,
    /// First column of `known_hosts` (host name, bracketed host:port, comma list or `|1|...` hash).
    pub host_token: String,
    /// Key algorithm (for example `ssh-ed25519`).
    pub algorithm: String,
    /// OpenSSH SHA-256 fingerprint (`SHA256:...`).
    pub fingerprint: String,
}

/// Presented host key waiting for explicit user confirmation before writing to `known_hosts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostKeyPrompt {
    /// Destination displayed to the user (`alias` or `user@host:port`).
    pub display_host: String,
    /// Canonical OpenSSH lookup name (`[hostname]:port` / `hostkeyalias`) passed to `ssh-keygen -R`.
    pub lookup_host: String,
    /// `true` when OpenSSH reported a changed/offending host key (`REMOTE HOST IDENTIFICATION HAS CHANGED`).
    pub changed: bool,
    /// Host key entry (or entries, e.g. jump host + destination) captured via `StrictHostKeyChecking=accept-new`.
    pub entries: Vec<HostKeyEntry>,
    /// Destination `known_hosts` file where trusted entries will be appended.
    pub known_hosts_file: PathBuf,
    /// Existing `known_hosts` files scanned by `ssh-keygen -R` when replacing a changed key.
    pub remove_files: Vec<PathBuf>,
}

impl HostKeyPrompt {
    /// Returns the primary entry to highlight (the final entry in case a `ProxyJump` host appeared first).
    pub fn primary_entry(&self) -> Option<&HostKeyEntry> {
        self.entries.last()
    }
}

/// Result of probing a remote host's SSH identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostKeyOutcome {
    /// The remote host's key is already present and trusted in OpenSSH's `known_hosts`.
    Trusted,
    /// The host key is missing or does not match `known_hosts`; show [`HostKeyPrompt`] to the user.
    NeedsTrust(HostKeyPrompt),
    /// Could not reach the SSH server (DNS, connection refused, timeout, network error).
    Unreachable(String),
    /// Invalid target, missing `ssh` tool or unexpected probe error.
    Failed(String),
}

/// Error returned while parsing targets, probing config or updating `known_hosts`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostKeyError {
    /// Invalid SSH destination text.
    InvalidTarget(String),
    /// Running `ssh`, `ssh-keygen` or updating `known_hosts` failed.
    Failed(String),
}

impl fmt::Display for HostKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostKeyError::InvalidTarget(why) | HostKeyError::Failed(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for HostKeyError {}

/// RAII private directory used for temporary `known_hosts` capture files.
struct TempScratch {
    path: PathBuf,
}

impl TempScratch {
    fn new(prefix: &str) -> Result<Self, HostKeyError> {
        let seq = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dogr_platform::ssh::create_private_dir(&dir)
            .map_err(|e| HostKeyError::Failed(format!("cannot create scratch dir: {e}")))?;
        Ok(TempScratch { path: dir })
    }
}

impl Drop for TempScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Resolves OpenSSH client config for `dest` via `ssh -G` without opening a network connection.
///
/// # Parameters
/// - `tools`: `ssh` binary path.
/// - `dest`: parsed SSH destination.
/// - `home`: user's home directory used to expand `~` in `userknownhostsfile`.
///
/// # Errors
/// Returns [`HostKeyError::Failed`] when spawning `ssh -G` fails or returns non-zero.
// TEST:host_key::tests[resolved_config_builds_lookup_name_and_expands_tilde]
pub fn resolve_config(
    tools: &SshTools,
    dest: &SshDest,
    home: Option<&Path>,
) -> Result<ResolvedHostConfig, HostKeyError> {
    let mut args = vec!["-G".to_owned()];
    dest.push_ssh_args(&mut args);
    let out = dogr_platform::spawn::command(&tools.ssh)
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| HostKeyError::Failed(format!("cannot run ssh: {e}")))?;
    if !out.status.success() {
        let stderr = first_meaningful_line(&String::from_utf8_lossy(&out.stderr));
        let why = if stderr.is_empty() {
            format!("ssh -G exited with {}", out.status)
        } else {
            stderr
        };
        return Err(HostKeyError::Failed(why));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(parse_ssh_g_output(
        &text,
        &dest.destination,
        dest.port,
        home,
    ))
}

/// Parses key-value lines emitted by `ssh -G`.
// TEST:host_key::tests[resolved_config_builds_lookup_name_and_expands_tilde]
pub fn parse_ssh_g_output(
    stdout: &str,
    fallback_host: &str,
    fallback_port: Option<u16>,
    home: Option<&Path>,
) -> ResolvedHostConfig {
    let mut hostname = fallback_host
        .rsplit_once('@')
        .map_or(fallback_host, |(_, h)| h)
        .to_owned();
    let mut host_key_alias = None;
    let mut port = fallback_port.unwrap_or(22);
    let mut user_known_hosts_files = Vec::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some((key, val)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        let val = val.trim();
        match key {
            "hostname" if !val.is_empty() && val != "none" => {
                hostname = val.to_owned();
            }
            "hostkeyalias" if !val.is_empty() && val != "none" => {
                host_key_alias = Some(val.to_owned());
            }
            "port" => {
                if let Ok(parsed) = val.parse::<u16>()
                    && parsed != 0
                {
                    port = parsed;
                }
            }
            "userknownhostsfile" => {
                for raw_path in val.split_whitespace() {
                    if raw_path == "none" {
                        continue;
                    }
                    user_known_hosts_files.push(expand_tilde(raw_path, home));
                }
            }
            _ => {}
        }
    }

    ResolvedHostConfig {
        hostname,
        host_key_alias,
        port,
        user_known_hosts_files,
    }
}

/// Expands a leading `~` / `~/` / `~\` against `home`.
fn expand_tilde(raw: &str, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return PathBuf::from(raw);
    };
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

/// Parses OpenSSH `known_hosts` lines into [`HostKeyEntry`] records with computed SHA-256 fingerprints.
///
/// # Parameters
/// - `content`: text of a `known_hosts` file.
///
/// # Returns
/// Parsed host-key entries in file order; invalid or revoked lines are skipped.
// TEST:host_key::tests[parse_known_hosts_computes_sha256_fingerprints]
pub fn parse_known_hosts(content: &str) -> Vec<HostKeyEntry> {
    let mut entries = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        let (host_token, algo, b64) =
            if let Some(marker) = parts.first().filter(|p| p.starts_with('@')) {
                if *marker == "@revoked" || parts.len() < 4 {
                    continue;
                }
                (parts[1], parts[2], parts[3])
            } else {
                if parts.len() < 3 {
                    continue;
                }
                (parts[0], parts[1], parts[2])
            };
        let Ok(blob) = STANDARD.decode(b64) else {
            continue;
        };
        if blob.is_empty() {
            continue;
        }
        entries.push(HostKeyEntry {
            raw_line: trimmed.to_owned(),
            host_token: host_token.to_owned(),
            algorithm: algo.to_owned(),
            fingerprint: sha256_fingerprint(&blob),
        });
    }
    entries
}

/// Probes whether `target`'s SSH host key is already trusted, unknown/changed or unreachable.
///
/// Never sends any private key, password or keyboard-interactive response to the remote host.
///
/// # Parameters
/// - `tools`: `ssh` / `ssh-keygen` paths.
/// - `target`: user-entered SSH target (`alias`, `user@host[:port]` or `ssh://...`).
///
/// # Returns
/// [`HostKeyOutcome`] indicating whether to connect directly or ask the user to confirm the SHA-256 fingerprint.
// TEST:host_key::tests[check_host_key_handles_trusted_unknown_changed_and_unreachable]
pub fn check_host_key(tools: &SshTools, target: &str) -> HostKeyOutcome {
    let dest = match SshDest::parse(target) {
        Ok(dest) => dest,
        Err(why) => return HostKeyOutcome::Failed(why.to_string()),
    };

    let mut step1_args = probe_base_args("yes");
    dest.push_ssh_args(&mut step1_args);
    step1_args.push("exit".to_owned());

    let step1 = match dogr_platform::spawn::detached_command(&tools.ssh)
        .args(&step1_args)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) => return HostKeyOutcome::Failed(format!("cannot run ssh: {e}")),
    };

    let stderr1 = String::from_utf8_lossy(&step1.stderr);
    let state = classify_probe_stderr(&stderr1, step1.status.success());
    let changed = match state {
        ProbeClass::Trusted => return HostKeyOutcome::Trusted,
        ProbeClass::Unreachable => {
            return HostKeyOutcome::Unreachable(first_meaningful_line(&stderr1));
        }
        ProbeClass::Unknown => false,
        ProbeClass::Changed => true,
    };

    let home = dogr_platform::ssh::home_dir();
    let config =
        resolve_config(tools, &dest, home.as_deref()).unwrap_or_else(|_| ResolvedHostConfig {
            hostname: dest
                .destination
                .rsplit_once('@')
                .map_or(dest.destination.as_str(), |(_, h)| h)
                .to_owned(),
            host_key_alias: None,
            port: dest.port.unwrap_or(22),
            user_known_hosts_files: Vec::new(),
        });

    let scratch = match TempScratch::new("dogr-hk") {
        Ok(s) => s,
        Err(e) => return HostKeyOutcome::Failed(e.to_string()),
    };
    let tmp_kh = scratch.path.join("known_hosts");

    let mut step2_args = probe_base_args("accept-new");
    step2_args.push("-o".to_owned());
    step2_args.push(format!("UserKnownHostsFile={}", tmp_kh.display()));
    step2_args.push("-o".to_owned());
    step2_args.push("GlobalKnownHostsFile=none".to_owned());
    dest.push_ssh_args(&mut step2_args);
    step2_args.push("exit".to_owned());

    let step2 = match dogr_platform::spawn::detached_command(&tools.ssh)
        .args(&step2_args)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) => return HostKeyOutcome::Failed(format!("cannot run ssh: {e}")),
    };

    let entries = std::fs::read_to_string(&tmp_kh)
        .map(|text| parse_known_hosts(&text))
        .unwrap_or_default();

    if entries.is_empty() {
        let stderr2 = String::from_utf8_lossy(&step2.stderr);
        let msg = first_meaningful_line(&stderr2);
        return if msg.is_empty() {
            HostKeyOutcome::Failed("could not read server host key".to_owned())
        } else {
            HostKeyOutcome::Unreachable(msg)
        };
    }

    let known_hosts_file = config.primary_known_hosts(home.as_deref());
    let remove_files = if config.user_known_hosts_files.is_empty() {
        vec![known_hosts_file.clone()]
    } else {
        config.user_known_hosts_files.clone()
    };

    HostKeyOutcome::NeedsTrust(HostKeyPrompt {
        display_host: dest.display(),
        lookup_host: config.lookup_name(),
        changed,
        entries,
        known_hosts_file,
        remove_files,
    })
}

/// Applies the user's "Trust and continue" decision for `prompt`, removing conflicting old entries when
/// `prompt.changed` is set and appending the confirmed `known_hosts` lines.
///
/// # Parameters
/// - `tools`: `ssh-keygen` binary path.
/// - `prompt`: confirmed host-key prompt returned by [`check_host_key`].
///
/// # Errors
/// Returns [`HostKeyError::Failed`] if `ssh-keygen -R` or updating `known_hosts` fails.
// TEST:host_key::tests[trust_host_key_writes_new_and_replaces_changed_entries]
pub fn trust_host_key(tools: &SshTools, prompt: &HostKeyPrompt) -> Result<(), HostKeyError> {
    if prompt.changed {
        let mut tokens = BTreeSet::new();
        if !prompt.lookup_host.is_empty() {
            tokens.insert(prompt.lookup_host.clone());
        }
        for entry in &prompt.entries {
            if !entry.host_token.starts_with("|1|") {
                for tok in entry.host_token.split(',').filter(|t| !t.is_empty()) {
                    tokens.insert(tok.to_owned());
                }
            }
        }
        for file in &prompt.remove_files {
            if !file.is_file() {
                continue;
            }
            for token in &tokens {
                let out = dogr_platform::spawn::command(&tools.ssh_keygen)
                    .arg("-R")
                    .arg(token)
                    .arg("-f")
                    .arg(file)
                    .stdin(Stdio::null())
                    .output()
                    .map_err(|e| HostKeyError::Failed(format!("cannot run ssh-keygen: {e}")))?;
                if !out.status.success() {
                    let stderr = first_meaningful_line(&String::from_utf8_lossy(&out.stderr));
                    return Err(HostKeyError::Failed(if stderr.is_empty() {
                        format!("ssh-keygen -R failed ({})", out.status)
                    } else {
                        stderr
                    }));
                }
            }
        }
    }

    if let Some(parent) = prompt.known_hosts_file.parent()
        && !parent.as_os_str().is_empty()
    {
        dogr_platform::ssh::create_private_dir(parent).map_err(|e| {
            HostKeyError::Failed(format!("cannot create {}: {e}", parent.display()))
        })?;
    }

    let existing = std::fs::read_to_string(&prompt.known_hosts_file).unwrap_or_default();
    let existing_lines: BTreeSet<&str> = existing.lines().map(str::trim).collect();
    let mut updated = existing.clone();
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    for entry in &prompt.entries {
        if !existing_lines.contains(entry.raw_line.as_str()) {
            updated.push_str(&entry.raw_line);
            updated.push('\n');
        }
    }
    std::fs::write(&prompt.known_hosts_file, updated).map_err(|e| {
        HostKeyError::Failed(format!(
            "cannot update {}: {e}",
            prompt.known_hosts_file.display()
        ))
    })?;
    dogr_platform::ssh::set_private_file(&prompt.known_hosts_file)
        .map_err(|e| HostKeyError::Failed(format!("cannot set permissions: {e}")))?;
    Ok(())
}

/// Shared non-authenticating `ssh` options used by both steps of the host-key probe.
fn probe_base_args(strict_checking: &str) -> Vec<String> {
    vec![
        "-T".to_owned(),
        "-o".to_owned(),
        "BatchMode=yes".to_owned(),
        "-o".to_owned(),
        format!("StrictHostKeyChecking={strict_checking}"),
        "-o".to_owned(),
        "ConnectTimeout=10".to_owned(),
        "-o".to_owned(),
        "ControlMaster=no".to_owned(),
        "-o".to_owned(),
        "ControlPath=none".to_owned(),
        "-o".to_owned(),
        "PubkeyAuthentication=no".to_owned(),
        "-o".to_owned(),
        "PasswordAuthentication=no".to_owned(),
        "-o".to_owned(),
        "KbdInteractiveAuthentication=no".to_owned(),
        "-o".to_owned(),
        "GSSAPIAuthentication=no".to_owned(),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeClass {
    Trusted,
    Unknown,
    Changed,
    Unreachable,
}

fn classify_probe_stderr(stderr: &str, exited_ok: bool) -> ProbeClass {
    let lower = stderr.to_lowercase();
    if lower.contains("remote host identification has changed")
        || (lower.contains("offending ") && lower.contains(" key in "))
    {
        return ProbeClass::Changed;
    }
    if lower.contains("host key verification failed")
        || lower.contains("are you sure you want to continue connecting")
        || lower.contains("the authenticity of host")
    {
        return ProbeClass::Unknown;
    }
    if exited_ok
        || lower.contains("permission denied")
        || lower.contains("authentication")
        || lower.contains("no more authentication methods")
    {
        return ProbeClass::Trusted;
    }
    ProbeClass::Unreachable
}

/// Extracts a concise single-line diagnostic from raw OpenSSH stderr output.
pub(crate) fn first_meaningful_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty()
                && !line.starts_with('@')
                && !line.starts_with("Warning: Permanently added")
        })
        .unwrap_or_default()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh scratch folder for a fake `ssh` script; only the Unix tests need it (they run shell scripts).
    #[cfg(unix)]
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dogr-remote-hk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ssh_dest_parses_aliases_ports_and_ssh_urls() {
        let a = SshDest::parse("vps").unwrap();
        assert_eq!(a.destination, "vps");
        assert_eq!(a.port, None);
        assert_eq!(a.display(), "vps");

        let b = SshDest::parse("ssh://ray@10.0.0.5:2222").unwrap();
        assert_eq!(b.destination, "ray@10.0.0.5");
        assert_eq!(b.port, Some(2222));
        assert_eq!(b.display(), "ray@10.0.0.5:2222");

        let mut args = Vec::new();
        b.push_ssh_args(&mut args);
        assert_eq!(args, vec!["-p", "2222", "--", "ray@10.0.0.5"]);

        assert!(SshDest::parse("").is_err());
        assert!(SshDest::parse("-oProxyCommand=bad").is_err());
        assert!(SshDest::parse("ssh://user@host/path").is_err());
    }

    #[test]
    fn resolved_config_builds_lookup_name_and_expands_tilde() {
        let sample = "\
hostname 192.168.1.90
port 2222
hostkeyalias none
userknownhostsfile ~/.ssh/known_hosts ~/.ssh/known_hosts2 none
";
        let home = PathBuf::from("/Users/alice");
        let cfg = parse_ssh_g_output(sample, "box", None, Some(&home));
        assert_eq!(cfg.hostname, "192.168.1.90");
        assert_eq!(cfg.port, 2222);
        assert_eq!(cfg.host_key_alias, None);
        assert_eq!(cfg.lookup_name(), "[192.168.1.90]:2222");
        assert_eq!(
            cfg.user_known_hosts_files,
            vec![
                PathBuf::from("/Users/alice/.ssh/known_hosts"),
                PathBuf::from("/Users/alice/.ssh/known_hosts2"),
            ]
        );
        assert_eq!(
            cfg.primary_known_hosts(Some(&home)),
            PathBuf::from("/Users/alice/.ssh/known_hosts")
        );

        let with_alias = parse_ssh_g_output(
            "hostname 1.2.3.4\nhostkeyalias bastion\nport 22\n",
            "x",
            None,
            None,
        );
        assert_eq!(with_alias.lookup_name(), "bastion");
    }

    #[test]
    fn parse_known_hosts_computes_sha256_fingerprints() {
        let b64 = STANDARD.encode(b"fake-ed25519-blob");
        let text = format!(
            "# comment\n\n[host.example]:2222 ssh-ed25519 {b64} comment\n@revoked host ssh-rsa {b64}\n"
        );
        let parsed = parse_known_hosts(&text);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].host_token, "[host.example]:2222");
        assert_eq!(parsed[0].algorithm, "ssh-ed25519");
        assert_eq!(
            parsed[0].fingerprint,
            sha256_fingerprint(b"fake-ed25519-blob")
        );
    }

    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn check_host_key_handles_trusted_unknown_changed_and_unreachable() {
        let dir = scratch("probe");
        let b64 = STANDARD.encode(b"captured-server-key");

        // 1. Already trusted (Permission denied without host key warning).
        let trusted_ssh = dir.join("ssh-trusted");
        write_script(
            &trusted_ssh,
            "#!/bin/sh\necho 'Permission denied (publickey).' >&2\nexit 255\n",
        );
        assert_eq!(
            check_host_key(
                &SshTools {
                    ssh: trusted_ssh,
                    ssh_keygen: PathBuf::from("ssh-keygen"),
                },
                "vps"
            ),
            HostKeyOutcome::Trusted
        );

        // 2. Unreachable host.
        let unreachable_ssh = dir.join("ssh-down");
        write_script(
            &unreachable_ssh,
            "#!/bin/sh\necho 'ssh: connect to host vps port 22: Connection refused' >&2\nexit 255\n",
        );
        assert_eq!(
            check_host_key(
                &SshTools {
                    ssh: unreachable_ssh,
                    ssh_keygen: PathBuf::from("ssh-keygen"),
                },
                "vps"
            ),
            HostKeyOutcome::Unreachable(
                "ssh: connect to host vps port 22: Connection refused".to_owned()
            )
        );

        // 3. Unknown host -> captures key in step 2; 4. Changed host -> sets changed=true.
        for (tag, step1_msg, expected_changed) in [
            ("unknown", "Host key verification failed.", false),
            (
                "changed",
                "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\nOffending ED25519 key in /tmp/kh:1\nHost key verification failed.",
                true,
            ),
        ] {
            let ssh_script = dir.join(format!("ssh-{tag}"));
            let kh_target = dir.join(format!("real-kh-{tag}"));
            write_script(
                &ssh_script,
                &format!(
                    r#"#!/bin/sh
if [ "$1" = "-G" ]; then
    echo "hostname 10.0.0.42"
    echo "port 2222"
    echo "userknownhostsfile {kh_file}"
    exit 0
fi
kh_out=""
for a in "$@"; do
    case "$a" in
        UserKnownHostsFile=*) kh_out="${{a#UserKnownHostsFile=}}" ;;
    esac
done
if [ -n "$kh_out" ]; then
    printf '[10.0.0.42]:2222 ssh-ed25519 {b64}\n' > "$kh_out"
    echo 'Permission denied (publickey).' >&2
    exit 255
fi
cat >&2 <<'EOF'
{step1_msg}
EOF
exit 255
"#,
                    kh_file = kh_target.display()
                ),
            );
            let outcome = check_host_key(
                &SshTools {
                    ssh: ssh_script,
                    ssh_keygen: PathBuf::from("ssh-keygen"),
                },
                "ray@box:2222",
            );
            match outcome {
                HostKeyOutcome::NeedsTrust(prompt) => {
                    assert_eq!(prompt.changed, expected_changed);
                    assert_eq!(prompt.display_host, "ray@box:2222");
                    assert_eq!(prompt.lookup_host, "[10.0.0.42]:2222");
                    assert_eq!(prompt.known_hosts_file, kh_target);
                    assert_eq!(prompt.entries.len(), 1);
                    assert_eq!(
                        prompt.entries[0].fingerprint,
                        sha256_fingerprint(b"captured-server-key")
                    );
                }
                other => panic!("expected NeedsTrust for {tag}, got {other:?}"),
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn trust_host_key_writes_new_and_replaces_changed_entries() {
        let dir = scratch("trust");
        let kh = dir.join("known_hosts");
        let keygen_log = dir.join("keygen.log");
        let fake_keygen = dir.join("fake-ssh-keygen");
        write_script(
            &fake_keygen,
            &format!(
                r#"#!/bin/sh
echo "$*" >> "{log}"
# When called with -R <token> -f <file>, rewrite file without lines starting with token.
if [ "$1" = "-R" ] && [ "$3" = "-f" ] && [ -f "$4" ]; then
    grep -Fv "$2 " "$4" > "$4.tmp" || true
    mv "$4.tmp" "$4"
fi
"#,
                log = keygen_log.display()
            ),
        );
        std::fs::write(
            &kh,
            "[10.0.0.42]:2222 ssh-ed25519 OLDKEY\nother.host ssh-ed25519 KEEP\n",
        )
        .unwrap();
        let new_b64 = STANDARD.encode(b"new-server-key");
        let prompt = HostKeyPrompt {
            display_host: "box".to_owned(),
            lookup_host: "[10.0.0.42]:2222".to_owned(),
            changed: true,
            entries: vec![HostKeyEntry {
                raw_line: format!("[10.0.0.42]:2222 ssh-ed25519 {new_b64}"),
                host_token: "[10.0.0.42]:2222".to_owned(),
                algorithm: "ssh-ed25519".to_owned(),
                fingerprint: sha256_fingerprint(b"new-server-key"),
            }],
            known_hosts_file: kh.clone(),
            remove_files: vec![kh.clone()],
        };
        trust_host_key(
            &SshTools {
                ssh: PathBuf::from("ssh"),
                ssh_keygen: fake_keygen,
            },
            &prompt,
        )
        .unwrap();

        let written = std::fs::read_to_string(&kh).unwrap();
        assert!(!written.contains("OLDKEY"));
        assert!(written.contains("other.host ssh-ed25519 KEEP"));
        assert!(written.contains(&format!("[10.0.0.42]:2222 ssh-ed25519 {new_b64}")));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
