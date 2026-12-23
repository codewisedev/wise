use serde_json::Value;
use std::process::Stdio;
use tokio::process::Command;
use wise_domain::*;

pub fn invocation(agent: &Agent, session: Option<&str>) -> Result<Command> {
    invocation_with(agent, session, &[])
}

/// `extra` are provider-specific flags that narrow the agent's MCP servers (see `manage`).
pub fn invocation_with(agent: &Agent, session: Option<&str>, extra: &[String]) -> Result<Command> {
    invocation_in(agent, session, extra, false)
}

/// `outside_git`: the run's folder is not a Git repository, which Codex refuses unless told that
/// is intended.
pub fn invocation_in(
    agent: &Agent,
    session: Option<&str>,
    extra: &[String],
    outside_git: bool,
) -> Result<Command> {
    let mut command = Command::new(agent.program());
    match agent.provider {
        Provider::Codex => {
            command.args(["--sandbox", "workspace-write"]);
            command.args(extra);
            if !agent.model.trim().is_empty() {
                command.args(["--model", &agent.model]);
            }
            command.args(["exec", "--json"]);
            if outside_git {
                command.arg("--skip-git-repo-check");
            }
            if let Some(session) = session {
                command.args(["resume", session]);
            }
            command.arg("-");
        }
        Provider::Claude => {
            command.args([
                "--print",
                "--verbose",
                "--output-format",
                "stream-json",
                "--include-partial-messages",
                "--permission-mode",
                "default",
            ]);
            command.args(extra);
            if agent.lean_context {
                command.args(["--setting-sources", "project"]);
            }
            if !agent.model.trim().is_empty() {
                command.args(["--model", &agent.model]);
            }
            if let Some(session) = session {
                command.args(["--resume", session]);
            }
        }
        Provider::Custom | Provider::Acp => {
            if session.is_some() {
                return Err(Error("Custom CLI resume is unsupported".into()));
            }
            command.args(&agent.arguments);
        }
        Provider::Fixture => return Err(Error("Fixture runs do not launch a CLI".into())),
    }
    // Provider-specific built-ins never accept extra flags that could override permissions.
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(target_os = "linux")]
    unsafe {
        let parent = libc::getpid();
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::other("Wise exited before agent startup"));
            }
            Ok(())
        });
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    Ok(command)
}
#[derive(Debug, Default)]
pub struct ParsedEvent {
    pub kind: String,
    pub text: String,
    pub session: Option<String>,
    pub input: u64,
    pub output: u64,
    pub failed: bool,
}
pub fn parse(line: &str) -> ParsedEvent {
    let Ok(value) = serde_json::from_str::<Value>(line) else {
        return ParsedEvent {
            kind: "output".into(),
            text: line.into(),
            ..Default::default()
        };
    };
    let kind = value["type"].as_str().unwrap_or("event").to_owned();
    let session = value["thread_id"]
        .as_str()
        .or(value["session_id"].as_str())
        .map(str::to_owned);
    let usage = value
        .get("usage")
        .or_else(|| value.get("message").and_then(|v| v.get("usage")));
    let mut text = String::new();
    if let Some(s) = value["item"]["text"].as_str().or(value["result"].as_str()) {
        text = s.into();
    }
    if let Some(parts) = value["message"]["content"].as_array() {
        for part in parts {
            if let Some(s) = part["text"].as_str() {
                text.push_str(s);
            }
        }
    }
    if let Some(s) = value["event"]["delta"]["text"].as_str() {
        text = s.into();
    }
    if text.is_empty() {
        text = line.into();
    }
    ParsedEvent {
        failed: value["is_error"].as_bool() == Some(true)
            || kind == "turn.failed"
            || kind == "error",
        kind,
        text,
        session,
        input: usage.and_then(|v| v["input_tokens"].as_u64()).unwrap_or(0),
        output: usage.and_then(|v| v["output_tokens"].as_u64()).unwrap_or(0),
    }
}
/// Redact known credential values inherited by the process and credential-shaped JSON fields.
pub fn redact(text: &str) -> String {
    let mut output = text.to_owned();
    for (name, value) in std::env::vars() {
        let name = name.to_ascii_uppercase();
        if value.len() >= 8
            && ["TOKEN", "SECRET", "PASSWORD", "API_KEY"]
                .iter()
                .any(|key| name.contains(key))
        {
            output = output.replace(&value, "[REDACTED]");
        }
    }
    if let Ok(mut json) = serde_json::from_str::<Value>(&output) {
        scrub(&mut json);
        output = json.to_string();
    }
    output
}
fn scrub(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                let key = key.to_lowercase();
                if [
                    "api_key",
                    "apikey",
                    "access_token",
                    "refresh_token",
                    "password",
                    "authorization",
                    "secret",
                ]
                .iter()
                .any(|s| key.contains(s))
                {
                    *value = Value::String("[REDACTED]".into());
                } else {
                    scrub(value);
                }
            }
        }
        Value::Array(values) => {
            for value in values {
                scrub(value);
            }
        }
        _ => {}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_handles_both_protocols_and_malformed_output() {
        assert_eq!(
            parse(r#"{"type":"item.completed","item":{"text":"hello"}}"#).text,
            "hello"
        );
        assert_eq!(
            parse(r#"{"type":"assistant","message":{"content":[{"text":"world"}]}}"#).text,
            "world"
        );
        assert_eq!(parse("not-json").kind, "output");
        assert!(parse(r#"{"type":"result","is_error":true}"#).failed);
        assert!(redact(r#"{"authorization":"Bearer private"}"#).contains("REDACTED"));
    }
    #[test]
    fn builtins_cannot_append_permission_bypass_flags() {
        let agent = Agent {
            id: uuid::Uuid::new_v4(),
            name: "c".into(),
            provider: Provider::Codex,
            executable: "codex".into(),
            arguments: vec!["--dangerously-bypass-approvals-and-sandbox".into()],
            model: String::new(),
            prompt: String::new(),
            service_skills: vec![],
            mcp_servers: vec![],
            lean_context: false,
            avatar: Default::default(),
            skill_ids: vec![],
        };
        let cmd = invocation(&agent, None).unwrap();
        let args: Vec<_> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(!args.iter().any(|a| a.contains("bypass")));
        assert!(args.contains(&"workspace-write".into()));
    }

    #[test]
    fn mcp_flags_reach_both_clis_before_the_prompt_is_read() {
        let mut agent = Agent {
            id: uuid::Uuid::new_v4(),
            name: "c".into(),
            provider: Provider::Codex,
            executable: "codex".into(),
            arguments: vec![],
            model: String::new(),
            prompt: String::new(),
            service_skills: vec![],
            mcp_servers: vec![],
            lean_context: false,
            avatar: Default::default(),
            skill_ids: vec![],
        };
        let args = |agent: &Agent| -> Vec<String> {
            invocation_with(agent, None, &["--flag".into(), "v".into()])
                .unwrap()
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy().to_string())
                .collect()
        };
        let codex = args(&agent);
        let at = |list: &[String], what: &str| list.iter().position(|a| a == what).unwrap();
        assert!(
            at(&codex, "--flag") < at(&codex, "exec"),
            "global flag precedes the subcommand"
        );
        agent.provider = Provider::Claude;
        assert!(args(&agent).contains(&"--flag".to_owned()));
    }

    #[test]
    fn lean_context_reaches_background_and_scheduled_claude_runs_only_when_asked() {
        let mut agent = Agent {
            id: uuid::Uuid::new_v4(),
            name: "c".into(),
            provider: Provider::Claude,
            executable: "claude".into(),
            arguments: vec![],
            model: String::new(),
            prompt: String::new(),
            service_skills: vec![],
            mcp_servers: vec![],
            lean_context: false,
            avatar: Default::default(),
            skill_ids: vec![],
        };
        let lean = |agent: &Agent| {
            let cmd = invocation(agent, None).unwrap();
            let args: Vec<_> = cmd
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy().to_string())
                .collect();
            args.windows(2)
                .any(|w| w == ["--setting-sources", "project"])
        };
        assert!(!lean(&agent));
        agent.lean_context = true;
        assert!(lean(&agent));
    }
}
