//! Finds the Codex and Claude Code CLIs on this computer and checks that they answer.
use crate::provider;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use wise_domain::*;

pub const SERVICES: [Provider; 2] = [Provider::Codex, Provider::Claude];
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);
const TEST_TIMEOUT: Duration = Duration::from_secs(90);
const TEST_PROMPT: &str = "Reply with the single word OK.";

#[derive(Debug, Clone, PartialEq)]
pub enum Connection {
    NotInstalled,
    /// Found on this computer, not yet asked to answer.
    Detected,
    Connected,
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct ServiceStatus {
    pub provider: Provider,
    pub path: Option<PathBuf>,
    pub version: String,
    pub connection: Connection,
}

/// Folders where CLIs usually live. A desktop launcher starts Wise without the shell's PATH, so
/// `~/.local/bin` and Node version managers would otherwise be invisible.
fn extra_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for sub in [
            ".local/bin",
            ".cargo/bin",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
        ] {
            dirs.push(home.join(sub));
        }
        let versions = home.join(".nvm/versions/node");
        if let Ok(entries) = std::fs::read_dir(versions) {
            dirs.extend(entries.flatten().map(|e| e.path().join("bin")));
        }
    }
    for dir in ["/usr/local/bin", "/opt/homebrew/bin", "/snap/bin"] {
        dirs.push(PathBuf::from(dir));
    }
    dirs
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// A name is searched on PATH and the usual install folders; anything with a `/` is used as given.
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(|p| is_executable(p));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(extra_dirs())
        .map(|dir| dir.join(name))
        .find(|p| is_executable(p))
}

/// The command to look for: the user's own path for it when set (a folder means `<folder>/<name>`),
/// otherwise the usual name.
pub fn executable_for(name: &str, custom: Option<&str>) -> String {
    match custom.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) if Path::new(c).is_dir() => Path::new(c).join(name).display().to_string(),
        Some(c) => c.to_owned(),
        None => name.to_owned(),
    }
}

pub async fn detect(provider: Provider, custom: Option<&str>) -> ServiceStatus {
    detect_executable(provider, &executable_for(provider.executable(), custom)).await
}

/// Starts the real CLI with a one-word prompt, so it spends a token or two of the user's account.
pub async fn test(root: &Path, provider: Provider, custom: Option<&str>) -> ServiceStatus {
    test_executable(
        root,
        provider,
        &executable_for(provider.executable(), custom),
    )
    .await
}

/// A tool Wise only needs to find, such as an editor: it has no connection to test.
#[derive(Debug, Clone)]
pub struct ToolStatus {
    pub path: Option<PathBuf>,
    pub version: String,
}

/// Antigravity ships its command as `agy` (and `antigravity` in older installs).
pub const ANTIGRAVITY: [&str; 2] = ["agy", "antigravity"];

pub async fn detect_tool(names: &[&str], custom: Option<&str>) -> ToolStatus {
    let candidates: Vec<String> = match custom.map(str::trim).filter(|c| !c.is_empty()) {
        Some(_) => vec![executable_for(names[0], custom)],
        None => names.iter().map(|n| (*n).to_owned()).collect(),
    };
    let Some(path) = candidates.iter().find_map(|c| find_in_path(c)) else {
        return ToolStatus {
            path: None,
            version: String::new(),
        };
    };
    let version = version_of(&path).await;
    ToolStatus {
        path: Some(path),
        version,
    }
}

pub(crate) async fn version_of(path: &Path) -> String {
    tokio::time::timeout(
        VERSION_TIMEOUT,
        tokio::process::Command::new(path)
            .arg("--version")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .ok()
    .and_then(|result| result.ok())
    .and_then(|o| String::from_utf8(o.stdout).ok())
    .and_then(|s| s.lines().next().map(|l| l.trim().to_owned()))
    .unwrap_or_default()
}

async fn detect_executable(provider: Provider, executable: &str) -> ServiceStatus {
    let Some(path) = find_in_path(executable) else {
        return ServiceStatus {
            provider,
            path: None,
            version: String::new(),
            connection: Connection::NotInstalled,
        };
    };
    let version = version_of(&path).await;
    ServiceStatus {
        provider,
        path: Some(path),
        version,
        connection: Connection::Detected,
    }
}

async fn test_executable(root: &Path, provider: Provider, executable: &str) -> ServiceStatus {
    let mut status = detect_executable(provider, executable).await;
    let Some(path) = status.path.clone() else {
        return status;
    };
    status.connection = match ask(root, provider, &path).await {
        Ok(()) => Connection::Connected,
        Err(message) => Connection::Failed(message),
    };
    status
}

async fn ask(
    root: &Path,
    provider: Provider,
    executable: &Path,
) -> std::result::Result<(), String> {
    // Codex refuses to run outside a Git repository, so test inside a private empty one.
    let dir = root.join("connection-test");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if !dir.join(".git").exists() {
        let init = tokio::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .output()
            .await
            .map_err(|e| format!("git is required for the check: {e}"))?;
        if !init.status.success() {
            return Err("git init failed for the check folder".into());
        }
    }
    let agent = Agent {
        id: uuid::Uuid::new_v4(),
        name: "connection test".into(),
        provider,
        executable: executable.display().to_string(),
        arguments: vec![],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        skill_ids: vec![],
    };
    let mut command = provider::invocation(&agent, None).map_err(|e| e.0)?;
    let mut child = command
        .current_dir(&dir)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    // A CLI that fails at once exits without reading its prompt; its own error is the answer.
    if let Err(e) = stdin.write_all(TEST_PROMPT.as_bytes()).await
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        return Err(e.to_string());
    }
    drop(stdin);
    // Dropping the future on timeout kills the child (kill_on_drop).
    let output = tokio::time::timeout(TEST_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "No answer within 90 seconds".to_owned())?
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let failure = stdout
        .lines()
        .map(provider::parse)
        .find(|event| event.failed);
    let detail = |text: &str| {
        // Providers often wrap the reason in JSON like {"message": "..."}; show just the reason.
        let text = serde_json::from_str::<serde_json::Value>(text.trim())
            .ok()
            .and_then(|v| {
                v["message"]
                    .as_str()
                    .or(v["error"]["message"].as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| text.to_owned());
        let text = provider::redact(text.trim());
        let short: String = text.chars().take(300).collect();
        if short.is_empty() {
            "The CLI exited without an answer. Sign in with it in a terminal first.".to_owned()
        } else {
            short
        }
    };
    match (failure, output.status.success()) {
        (Some(event), _) => Err(detail(&event.text)),
        (None, true) => Ok(()),
        (None, false) => Err(detail(&String::from_utf8_lossy(&output.stderr))),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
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

    #[test]
    fn a_custom_path_replaces_the_name_and_a_folder_gets_the_name_added() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().display().to_string();
        assert_eq!(executable_for("claude", None), "claude");
        assert_eq!(executable_for("claude", Some("  ")), "claude");
        assert_eq!(
            executable_for("claude", Some("/x/my-claude")),
            "/x/my-claude"
        );
        assert_eq!(
            executable_for("claude", Some(&dir)),
            format!("{dir}/claude")
        );
    }

    #[tokio::test]
    async fn a_cli_outside_path_is_found_through_the_users_own_path() {
        let tmp = tempfile::tempdir().unwrap();
        let cli = script(tmp.path(), "agy", r#"echo "agy 9.9""#);
        let found = detect_tool(&ANTIGRAVITY, Some(tmp.path().to_str().unwrap())).await;
        assert_eq!(found.path.as_deref(), Some(cli.as_path()));
        assert_eq!(found.version, "agy 9.9");
        let missing = detect_tool(&["wise-no-such-tool-xyz"], None).await;
        assert!(missing.path.is_none());
    }

    #[tokio::test]
    async fn missing_cli_is_reported_as_not_installed() {
        let status = detect_executable(Provider::Codex, "wise-no-such-cli-xyz").await;
        assert_eq!(status.connection, Connection::NotInstalled);
        assert!(status.path.is_none());
    }

    #[tokio::test]
    async fn answering_cli_is_connected_and_failing_cli_shows_its_reason() {
        let tmp = tempfile::tempdir().unwrap();
        let good = script(
            tmp.path(),
            "good",
            r#"[ "$1" = "--version" ] && { echo "good 1.2.3"; exit 0; }
echo '{"type":"item.completed","item":{"text":"OK"}}'"#,
        );
        let bad = script(
            tmp.path(),
            "bad",
            r#"[ "$1" = "--version" ] && { echo "bad 0.1"; exit 0; }
echo '{"type":"turn.failed","error":{"message":"usage limit reached"}}'
exit 1"#,
        );
        let root = tmp.path().join("root");
        let ok = test_executable(&root, Provider::Codex, good.to_str().unwrap()).await;
        // An absolute path replaces each PATH entry in `join`, so it is found as given.
        assert_eq!(ok.version, "good 1.2.3");
        assert_eq!(ok.connection, Connection::Connected);
        let failed = ask(&root, Provider::Codex, &bad).await.unwrap_err();
        assert!(
            failed.contains("turn.failed") || failed.contains("usage limit"),
            "{failed}"
        );
        assert!(ask(&root, Provider::Codex, &good).await.is_ok());
    }
}
