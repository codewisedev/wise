//! Finds the GitHub and GitLab command-line tools and checks that they are signed in.
//! Unlike the agent CLIs, a check here only runs `auth status`: it sends no prompt and spends no
//! model allowance.
use crate::{
    connect::{Connection, find_in_path},
    provider,
};
use std::{path::PathBuf, process::Stdio, time::Duration};

const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    GitHub,
    GitLab,
}
impl Host {
    pub const ALL: [Self; 2] = [Self::GitHub, Self::GitLab];
    pub fn executable(self) -> &'static str {
        match self {
            Self::GitHub => "gh",
            Self::GitLab => "glab",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub CLI",
            Self::GitLab => "GitLab CLI",
        }
    }
    /// What to type in a terminal to sign in.
    pub fn login_hint(self) -> &'static str {
        match self {
            Self::GitHub => "gh auth login",
            Self::GitLab => "glab auth login",
        }
    }
}
impl std::fmt::Display for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone)]
pub struct HostStatus {
    pub host: Host,
    pub path: Option<PathBuf>,
    pub version: String,
    pub connection: Connection,
}

pub async fn detect(host: Host) -> HostStatus {
    detect_executable(host, host.executable()).await
}

/// Runs `<cli> auth status`: Connected when it exits 0, otherwise Failed with the CLI's reason.
pub async fn test(host: Host) -> HostStatus {
    test_executable(host, host.executable()).await
}

async fn detect_executable(host: Host, executable: &str) -> HostStatus {
    let Some(path) = find_in_path(executable) else {
        return HostStatus {
            host,
            path: None,
            version: String::new(),
            connection: Connection::NotInstalled,
        };
    };
    let version = run(&path, &["--version"], VERSION_TIMEOUT)
        .await
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.lines().next().map(|l| l.trim().to_owned()))
        .unwrap_or_default();
    HostStatus {
        host,
        path: Some(path),
        version,
        connection: Connection::Detected,
    }
}

async fn test_executable(host: Host, executable: &str) -> HostStatus {
    let mut status = detect_executable(host, executable).await;
    let Some(path) = status.path.clone() else {
        return status;
    };
    status.connection = match run(&path, &["auth", "status"], AUTH_TIMEOUT).await {
        Ok(output) if output.status.success() => Connection::Connected,
        Ok(output) => Connection::Failed(reason(host, &output)),
        Err(message) => Connection::Failed(message),
    };
    status
}

async fn run(
    path: &std::path::Path,
    args: &[&str],
    limit: Duration,
) -> Result<std::process::Output, String> {
    let child = tokio::process::Command::new(path)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    tokio::time::timeout(limit, child)
        .await
        .map_err(|_| format!("No answer within {} seconds", limit.as_secs()))?
        .map_err(|e| e.to_string())
}

fn reason(host: Host, output: &std::process::Output) -> String {
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    // glab lists every check, passed ones too; only the other lines explain the failure.
    let text: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('✓'))
        .collect();
    let text = scrub_tokens(&provider::redact(&text.join("\n")));
    let short: String = text.chars().take(300).collect();
    if short.is_empty() {
        format!("Not signed in. Run `{}` in a terminal.", host.login_hint())
    } else {
        short
    }
}

/// Token prefixes of GitHub and GitLab; the CLIs mask tokens themselves, this is a second guard.
const TOKEN_PREFIXES: [&str; 7] = [
    "gho_",
    "ghp_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
];

fn scrub_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let secret = TOKEN_PREFIXES.iter().find_map(|prefix| {
            word.find(prefix)
                .filter(|at| word.len() - at > prefix.len() + 8)
        });
        match secret {
            Some(at) => {
                out.push_str(&word[..at]);
                out.push_str("[redacted]");
            }
            None => out.push_str(word),
        }
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(
            &path,
            format!("#!/bin/sh\n[ \"$WISE_WARMUP\" = 1 ] && exit 0\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test thread forking right now can briefly keep the file "busy" (ETXTBSY, os
        // error 26); run it once, harmlessly, until the OS lets it start.
        for _ in 0..200 {
            let started = std::process::Command::new(&path)
                .env("WISE_WARMUP", "1")
                .status();
            match started {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                _ => break,
            }
        }
        path
    }

    /// `find_in_path` searches PATH, so the stand-ins are given by absolute path instead.
    async fn check(host: Host, exe: &std::path::Path) -> HostStatus {
        test_executable(host, &exe.display().to_string()).await
    }

    #[tokio::test]
    async fn a_missing_cli_is_not_installed() {
        let status = detect_executable(Host::GitLab, "wise-no-such-cli-xyz").await;
        assert_eq!(status.connection, Connection::NotInstalled);
        assert!(status.path.is_none());
    }

    #[tokio::test]
    async fn signed_in_cli_is_connected_and_signed_out_cli_shows_its_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let signed_in = script(
            tmp.path(),
            "in",
            r#"[ "$1" = "--version" ] && { echo "gh version 9.9.9"; echo second; exit 0; }
[ "$1 $2" = "auth status" ] && { echo "Logged in to github.com"; exit 0; }
exit 2"#,
        );
        let signed_out = script(
            tmp.path(),
            "out",
            r#"[ "$1" = "--version" ] && { echo "glab 1.2.3"; exit 0; }
echo "✓ Git operations configured" >&2
echo "You are not logged in. token=glpat-abcdefghijklmnopqrstuvwxyz123456" >&2; exit 1"#,
        );

        let ok = check(Host::GitHub, &signed_in).await;
        assert_eq!(ok.connection, Connection::Connected);
        assert_eq!(ok.version, "gh version 9.9.9", "first line only");

        let bad = check(Host::GitLab, &signed_out).await;
        let Connection::Failed(why) = bad.connection else {
            panic!("expected failure")
        };
        assert!(why.contains("not logged in"), "{why}");
        assert!(
            !why.contains("glpat-abcdefghijklmnop"),
            "secrets are redacted: {why}"
        );
        assert!(
            !why.contains("Git operations"),
            "passed checks are left out: {why}"
        );
    }

    #[tokio::test]
    async fn a_silent_failure_tells_the_user_how_to_sign_in_and_a_hang_times_out() {
        let tmp = tempfile::tempdir().unwrap();
        let silent = script(tmp.path(), "silent", "exit 1");
        let Connection::Failed(why) = check(Host::GitHub, &silent).await.connection else {
            panic!("expected failure")
        };
        assert!(why.contains("gh auth login"), "{why}");

        let hang = script(tmp.path(), "hang", "sleep 30");
        let started = std::time::Instant::now();
        let out = run(&hang, &["--version"], Duration::from_millis(300)).await;
        assert!(out.unwrap_err().contains("No answer"));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
