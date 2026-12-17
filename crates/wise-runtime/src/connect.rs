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

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

pub async fn detect(provider: Provider) -> ServiceStatus {
    detect_executable(provider, provider.executable()).await
}

/// Starts the real CLI with a one-word prompt, so it spends a token or two of the user's account.
pub async fn test(root: &Path, provider: Provider) -> ServiceStatus {
    test_executable(root, provider, provider.executable()).await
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
    let version = tokio::time::timeout(
        VERSION_TIMEOUT,
        tokio::process::Command::new(&path)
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
    .unwrap_or_default();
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
