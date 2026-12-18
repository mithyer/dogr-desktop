//! One-time `SSH_ASKPASS` runner and idempotent deployment of the user's local SSH public key to remote
//! `authorized_keys`.
//!
//! Password authentication is strictly transient: the secret is handed to a detached `ssh` child process through an
//! environment variable only (`DOGR_ASKPASS_VALUE`), read once by the platform `SSH_ASKPASS` helper script (guarded by
//! a marker file so a subsequent OTP/2FA prompt cannot loop), and never written to disk, command arguments or logs.
// TEST:askpass::tests (this file)
use crate::host_key::{SshDest, SshTools, first_meaningful_line};
use crate::keys::parse_public_key_line;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic counter for private `SSH_ASKPASS` scratch folders.
static ASKPASS_COUNTER: AtomicU64 = AtomicU64::new(0);

/// POSIX shell script executed on the remote host; reads the public key line from stdin and appends it to
/// `~/.ssh/authorized_keys` once with strict `0700`/`0600` permissions.
const POSIX_DEPLOY_CMD: &str = "sh -c 'umask 077 && key=$(cat) && [ -n \"$key\" ] && mkdir -p \"$HOME/.ssh\" && chmod 700 \"$HOME/.ssh\" && ak=\"$HOME/.ssh/authorized_keys\" && touch \"$ak\" && chmod 600 \"$ak\" && { grep -Fx -- \"$key\" \"$ak\" >/dev/null 2>&1 || { [ -s \"$ak\" ] && [ -n \"$(tail -c 1 \"$ak\")\" ] && printf \"\\n\" >> \"$ak\"; printf \"%s\\n\" \"$key\" >> \"$ak\"; }; }'";

/// PowerShell fallback executed on Windows OpenSSH remotes when POSIX `sh` is unavailable; reads the public key from
/// stdin and writes UTF-8 without BOM to `$HOME\.ssh\authorized_keys`.
const WINDOWS_PS_SCRIPT: &str = "\
$k = ([Console]::In.ReadToEnd()).Trim()
if ([string]::IsNullOrWhiteSpace($k)) { exit 1 }
$d = Join-Path $HOME '.ssh'
New-Item -ItemType Directory -Force -Path $d | Out-Null
$ak = Join-Path $d 'authorized_keys'
$cur = if (Test-Path -LiteralPath $ak) { [System.IO.File]::ReadAllText($ak) } else { '' }
$lines = $cur -split \"\\r?\\n\"
if ($lines -notcontains $k) {
    $prefix = if ($cur.Length -gt 0 -and -not $cur.EndsWith(\"`n\")) { \"`n\" } else { '' }
    [System.IO.File]::AppendAllText($ak, $prefix + $k + \"`n\", [System.Text.UTF8Encoding]::new($false))
}";

/// Why deploying the local public key over a one-time SSH password failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeployError {
    /// Target syntax rejected before starting `ssh`.
    InvalidTarget(String),
    /// Public key line was malformed or missing.
    InvalidKey(String),
    /// Password was empty or rejected by the remote SSH server (or blocked by one-shot prompt guard on 2FA).
    BadPassword(String),
    /// Host key verification failed or changed unexpectedly.
    HostKey(String),
    /// Network, DNS or connection failure reaching the host.
    Unreachable(String),
    /// Executing the helper or remote append command failed.
    CommandFailed(String),
}

impl fmt::Display for DeployError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeployError::InvalidTarget(why)
            | DeployError::InvalidKey(why)
            | DeployError::BadPassword(why)
            | DeployError::HostKey(why)
            | DeployError::Unreachable(why)
            | DeployError::CommandFailed(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for DeployError {}

/// RAII private directory containing the one-shot `SSH_ASKPASS` helper and its usage marker.
struct AskpassScratch {
    dir: PathBuf,
    script: PathBuf,
    marker: PathBuf,
}

impl AskpassScratch {
    fn create() -> Result<Self, std::io::Error> {
        let seq = ASKPASS_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dogr-askpass-{}-{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dogr_platform::ssh::create_private_dir(&dir)?;
        let script = dogr_platform::ssh::write_one_shot_askpass(&dir)?;
        let marker = dir.join("used");
        Ok(AskpassScratch {
            dir,
            script,
            marker,
        })
    }
}

impl Drop for AskpassScratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Encodes a PowerShell script as UTF-16LE base64 for `-EncodedCommand`, avoiding quoting differences between remote
/// `cmd.exe` and `powershell.exe` default shells.
// TEST:askpass::tests[windows_remote_command_uses_utf16le_encoded_command]
pub fn windows_remote_command() -> String {
    let utf16_bytes: Vec<u8> = WINDOWS_PS_SCRIPT
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    format!(
        "powershell -NoProfile -NonInteractive -EncodedCommand {}",
        STANDARD.encode(utf16_bytes)
    )
}

/// Installs `public_key_line` into the remote user's `authorized_keys` using a single non-persisted password over
/// `SSH_ASKPASS`.
///
/// Assumes the remote host key is already trusted (`StrictHostKeyChecking=yes`). Call [`crate::host_key::check_host_key`]
/// first so unknown or changed host keys are presented to the user before sending any password.
///
/// # Parameters
/// - `tools`: `ssh` binary path.
/// - `target`: SSH target (`alias`, `user@host[:port]` or `ssh://...`).
/// - `password`: transient login password (only placed into child process environment, never logged or saved).
/// - `public_key_line`: single-line OpenSSH `.pub` key to append cleanly to remote `authorized_keys`.
///
/// # Errors
/// Returns [`DeployError`] classifying invalid input, rejected credentials, host-key issues, unreachable host or
/// remote command failure.
// TEST:askpass::tests[deploy_public_key_passes_askpass_env_and_stdin, deploy_public_key_falls_back_to_windows_powershell]
pub fn deploy_public_key(
    tools: &SshTools,
    target: &str,
    password: &str,
    public_key_line: &str,
) -> Result<(), DeployError> {
    if password.is_empty() {
        return Err(DeployError::BadPassword("empty password".to_owned()));
    }
    let dest = SshDest::parse(target).map_err(|e| DeployError::InvalidTarget(e.to_string()))?;
    let (normalized_key, _, _) = parse_public_key_line(public_key_line)
        .map_err(|e| DeployError::InvalidKey(e.to_string()))?;

    let (out, marker_used) =
        run_one_shot_ssh(tools, &dest, password, POSIX_DEPLOY_CMD, &normalized_key)?;
    if out.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&out.stderr);
    // If authentication succeeded (marker written) but the remote shell has no `sh`, try PowerShell on Windows.
    if marker_used && looks_like_missing_remote_sh(&stderr) {
        let win_cmd = windows_remote_command();
        let (win_out, win_marker) =
            run_one_shot_ssh(tools, &dest, password, &win_cmd, &normalized_key)?;
        if win_out.status.success() {
            return Ok(());
        }
        let win_err = String::from_utf8_lossy(&win_out.stderr);
        return Err(classify_deploy_error(&win_err, win_marker));
    }

    Err(classify_deploy_error(&stderr, marker_used))
}

fn run_one_shot_ssh(
    tools: &SshTools,
    dest: &SshDest,
    password: &str,
    remote_command: &str,
    stdin_key: &str,
) -> Result<(Output, bool), DeployError> {
    let scratch =
        AskpassScratch::create().map_err(|e| DeployError::CommandFailed(e.to_string()))?;

    let mut args = vec![
        "-T".to_owned(),
        "-o".to_owned(),
        "BatchMode=no".to_owned(),
        "-o".to_owned(),
        "StrictHostKeyChecking=yes".to_owned(),
        "-o".to_owned(),
        "ConnectTimeout=15".to_owned(),
        "-o".to_owned(),
        "ControlMaster=no".to_owned(),
        "-o".to_owned(),
        "ControlPath=none".to_owned(),
        "-o".to_owned(),
        "NumberOfPasswordPrompts=1".to_owned(),
        "-o".to_owned(),
        "PubkeyAuthentication=no".to_owned(),
        "-o".to_owned(),
        "PreferredAuthentications=keyboard-interactive,password".to_owned(),
    ];
    dest.push_ssh_args(&mut args);
    args.push(remote_command.to_owned());

    let mut child = dogr_platform::spawn::detached_command(&tools.ssh)
        .args(&args)
        .env("SSH_ASKPASS", &scratch.script)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("DISPLAY", "dogr:0")
        .env("DOGR_ASKPASS_MARKER", &scratch.marker)
        .env("DOGR_ASKPASS_VALUE", password)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| DeployError::CommandFailed(format!("cannot run ssh: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{stdin_key}");
    }
    let output = child
        .wait_with_output()
        .map_err(|e| DeployError::CommandFailed(format!("ssh failed: {e}")))?;
    let marker_used = scratch.marker.exists();
    Ok((output, marker_used))
}

fn looks_like_missing_remote_sh(stderr: &str) -> bool {
    let lower = stderr.to_lowercase();
    lower.contains("is not recognized as an internal or external command")
        || lower.contains("'sh' is not recognized")
        || lower.contains("commandnotfoundexception")
        || (lower.contains("the term 'sh'"))
}

fn classify_deploy_error(stderr: &str, marker_used: bool) -> DeployError {
    let lower = stderr.to_lowercase();
    let line = first_meaningful_line(stderr);
    let summary = if line.is_empty() {
        "ssh failed".to_owned()
    } else {
        line
    };
    if lower.contains("host key verification failed")
        || lower.contains("remote host identification has changed")
        || (lower.contains("offending ") && lower.contains(" key in "))
    {
        return DeployError::HostKey(summary);
    }
    if lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("too many authentication failures")
        || lower.contains("incorrect password")
    {
        return DeployError::BadPassword(summary);
    }
    if lower.contains("could not resolve")
        || lower.contains("connection refused")
        || lower.contains("connection timed out")
        || lower.contains("operation timed out")
        || lower.contains("network is unreachable")
        || lower.contains("no route to host")
        || lower.contains("connection closed by")
    {
        return DeployError::Unreachable(summary);
    }
    if marker_used && lower.is_empty() {
        return DeployError::BadPassword("authentication did not complete".to_owned());
    }
    DeployError::CommandFailed(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh scratch folder for a fake `ssh` script; only the Unix tests need it (they run shell scripts).
    #[cfg(unix)]
    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("dogr-remote-ask-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn windows_remote_command_uses_utf16le_encoded_command() {
        let cmd = windows_remote_command();
        let b64 = cmd
            .strip_prefix("powershell -NoProfile -NonInteractive -EncodedCommand ")
            .unwrap();
        let bytes = STANDARD.decode(b64).unwrap();
        let (pairs, _) = bytes.as_chunks::<2>();
        let u16s: Vec<u16> = pairs.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let decoded = String::from_utf16(&u16s).unwrap();
        assert!(decoded.contains("UTF8Encoding"));
        assert!(decoded.contains("authorized_keys"));
    }

    #[cfg(unix)]
    fn write_script(path: &PathBuf, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn deploy_public_key_passes_askpass_env_and_stdin() {
        let dir = scratch("deploy");
        let ssh = dir.join("fake-ssh");
        let ak = dir.join("authorized_keys");
        let got_pw = dir.join("pw");
        write_script(
            &ssh,
            &format!(
                r#"#!/bin/sh
set -eu
pw=$("$SSH_ASKPASS")
printf '%s' "$pw" > "{got_pw}"
# Verify one-shot guard blocks a second prompt.
if "$SSH_ASKPASS" >/dev/null 2>&1; then
    exit 99
fi
key=$(cat)
printf '%s\n' "$key" > "{ak}"
"#,
                got_pw = got_pw.display(),
                ak = ak.display()
            ),
        );
        let pub_line = format!("ssh-ed25519 {} user@mac", STANDARD.encode(b"my-pub-key"));
        deploy_public_key(
            &SshTools {
                ssh: ssh.clone(),
                ssh_keygen: PathBuf::from("ssh-keygen"),
            },
            "ray@example.com:2222",
            "s3cr3t%!'\"",
            &pub_line,
        )
        .unwrap();

        assert_eq!(std::fs::read_to_string(&got_pw).unwrap(), "s3cr3t%!'\"");
        assert_eq!(
            std::fs::read_to_string(&ak).unwrap(),
            format!("{pub_line}\n")
        );

        // Verify BadPassword classification.
        let bad_ssh = dir.join("bad-ssh");
        write_script(
            &bad_ssh,
            "#!/bin/sh\n\"$SSH_ASKPASS\" >/dev/null\necho 'Permission denied, please try again.' >&2\nexit 255\n",
        );
        let err = deploy_public_key(
            &SshTools {
                ssh: bad_ssh,
                ssh_keygen: PathBuf::from("ssh-keygen"),
            },
            "ray@example.com",
            "wrong",
            &pub_line,
        )
        .unwrap_err();
        assert!(matches!(err, DeployError::BadPassword(_)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn deploy_public_key_falls_back_to_windows_powershell() {
        let dir = scratch("winfb");
        let ssh = dir.join("fake-ssh-win");
        let cmd_log = dir.join("remote-cmd.log");
        write_script(
            &ssh,
            &format!(
                r#"#!/bin/sh
"$SSH_ASKPASS" >/dev/null
key=$(cat)
# Grab last argument (the remote command).
for last in "$@"; do :; done
printf '%s\n' "$last" >> "{log}"
case "$last" in
    powershell*)
        exit 0
        ;;
    *)
        echo "'sh' is not recognized as an internal or external command," >&2
        exit 1
        ;;
esac
"#,
                log = cmd_log.display()
            ),
        );
        let pub_line = format!("ssh-ed25519 {} user@mac", STANDARD.encode(b"win-key"));
        deploy_public_key(
            &SshTools {
                ssh,
                ssh_keygen: PathBuf::from("ssh-keygen"),
            },
            "winbox",
            "pw",
            &pub_line,
        )
        .unwrap();

        let logged = std::fs::read_to_string(&cmd_log).unwrap();
        assert!(logged.contains("sh -c"));
        assert!(logged.contains("powershell -NoProfile -NonInteractive -EncodedCommand"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
