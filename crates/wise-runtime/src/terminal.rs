//! The real `claude` / `codex` program for a single agent run, started in a terminal the user can
//! type into. Nothing here widens permissions: no sandbox or approval flags are passed, so each
//! CLI asks the user as it normally does.
use crate::workflow::Launch;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
use wise_domain::{Agent, Error, Provider, Result};

/// Linux refuses a single argument over 128 KiB; stay well under it.
pub const MAX_PROMPT_BYTES: usize = 100_000;

/// A prompt starting with `-` would be read as a flag.
fn positional(prompt: &str) -> String {
    let text = prompt.trim();
    if text.starts_with('-') {
        format!("Task:\n{text}")
    } else {
        text.to_owned()
    }
}

/// `mcp` are the agent's MCP flags (they must come before the prompt); `add_dirs` are extra folders
/// Claude Code may read, such as the copies of the issue's attached files.
pub fn launch(
    agent: &Agent,
    prompt: &str,
    cwd: &Path,
    mcp: &[String],
    add_dirs: &[PathBuf],
    session_id: Option<&str>,
) -> Result<Launch> {
    let prompt = positional(prompt);
    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(Error(
            "The task is too long to pass on the command line".into(),
        ));
    }
    let model = agent.model.trim();
    let mut args: Vec<String> = vec![];
    match agent.provider {
        Provider::Claude => {
            // The prompt comes first: the list flags below would swallow one placed after them.
            args.push(prompt);
            // A known id lets the chat be reopened later.
            if let Some(id) = session_id {
                args.extend(["--session-id".into(), id.into()]);
            }
            if agent.lean_context {
                args.extend(["--setting-sources".into(), "project".into()]);
            }
            if !model.is_empty() {
                args.extend(["--model".into(), model.into()]);
            }
            args.extend(mcp.iter().cloned());
            for dir in add_dirs {
                args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
            }
        }
        Provider::Codex => {
            args.extend(mcp.iter().cloned());
            if !model.is_empty() {
                args.extend(["--model".into(), model.into()]);
            }
            // No `--add-dir`: Codex only accepts it when its sandbox may write, and exits with an
            // error under the default read-only one. It can read the listed files without it.
            args.push(prompt);
        }
        _ => {
            return Err(Error(
                "Only Codex and Claude Code agents can open in a terminal".into(),
            ));
        }
    }
    Ok(Launch {
        program: agent.program().to_owned(),
        args,
        env: HashMap::new(),
        cwd: cwd.to_owned(),
    })
}

/// Reopens a chat the agent already had; both CLIs need its session id.
pub fn resume(
    agent: &Agent,
    session: Option<&str>,
    cwd: &Path,
    mcp: &[String],
    add_dirs: &[PathBuf],
) -> Result<Launch> {
    let model = agent.model.trim();
    let mut args: Vec<String> = vec![];
    match agent.provider {
        Provider::Claude => {
            let id =
                session.ok_or_else(|| Error("This run has no saved Claude Code chat".into()))?;
            args.extend(["--resume".into(), id.into()]);
            if agent.lean_context {
                args.extend(["--setting-sources".into(), "project".into()]);
            }
            if !model.is_empty() {
                args.extend(["--model".into(), model.into()]);
            }
            args.extend(mcp.iter().cloned());
            for dir in add_dirs {
                args.extend(["--add-dir".into(), dir.to_string_lossy().into_owned()]);
            }
        }
        Provider::Codex => {
            let id = session.ok_or_else(|| Error("This run has no saved Codex chat".into()))?;
            // After `resume`, so that its own parser sees the model and MCP overrides.
            args.push("resume".into());
            if !model.is_empty() {
                args.extend(["--model".into(), model.into()]);
            }
            args.extend(mcp.iter().cloned());
            args.push(id.into());
        }
        _ => {
            return Err(Error(
                "Only Codex and Claude Code chats can be reopened in a terminal".into(),
            ));
        }
    }
    Ok(Launch {
        program: agent.program().to_owned(),
        args,
        env: HashMap::new(),
        cwd: cwd.to_owned(),
    })
}

/// The newest Codex session that was started in `cwd`. Codex keeps one `rollout-*.jsonl` file per
/// session under `sessions/YYYY/MM/DD`; only the first line (its metadata: `id` and `cwd`) is read,
/// never the conversation.
pub fn codex_session_in(codex_home: &Path, cwd: &Path) -> Option<String> {
    use std::io::{BufRead, Read};
    const MAX_FILES: usize = 20_000;
    let want = cwd.canonicalize().unwrap_or_else(|_| cwd.to_owned());
    let mut seen = 0;
    let mut stack = vec![codex_home.join("sessions")];
    // Newest names first (the folders are dated and the files carry a timestamp), so the first
    // match is the newest session.
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            let mut kids: Vec<PathBuf> = std::fs::read_dir(&path)
                .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
                .unwrap_or_default();
            kids.sort();
            stack.extend(kids); // the newest ends up last, so it is popped first
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !(name.starts_with("rollout-") && name.ends_with(".jsonl")) {
            continue;
        }
        seen += 1;
        if seen > MAX_FILES {
            return None;
        }
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        // Capped, so a damaged file cannot make the scan read something huge.
        let mut line = String::new();
        if std::io::BufReader::new(file.take(64 * 1024))
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let Ok(meta) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let payload = &meta["payload"];
        let same = payload["cwd"].as_str().is_some_and(|p| {
            let p = Path::new(p);
            p.canonicalize().unwrap_or_else(|_| p.to_owned()) == want
        });
        if same && let Some(id) = payload["id"].as_str() {
            return Some(id.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn agent(provider: Provider, model: &str) -> Agent {
        Agent {
            id: Uuid::new_v4(),
            name: "a".into(),
            provider,
            executable: "/opt/tool".into(),
            arguments: vec![],
            model: model.into(),
            prompt: String::new(),
            skill_ids: vec![],
            service_skills: vec![],
            mcp_servers: vec![],
            lean_context: false,
            avatar: Default::default(),
        }
    }
    #[test]
    fn a_stray_word_in_executable_never_becomes_the_program() {
        let mut a = agent(Provider::Codex, "");
        a.executable = "planner".into();
        assert_eq!(new_chat(&a, "Do it", &[], &[]).unwrap().program, "codex");
        assert_eq!(
            resume(&a, Some("id"), Path::new("/w"), &[], &[])
                .unwrap()
                .program,
            "codex"
        );
    }

    fn new_chat(a: &Agent, prompt: &str, mcp: &[String], dirs: &[PathBuf]) -> Result<Launch> {
        launch(a, prompt, Path::new("/w"), mcp, dirs, None)
    }

    #[test]
    fn claude_gets_the_prompt_first_then_session_model_mcp_and_folders() {
        let mcp = vec![
            "--strict-mcp-config".to_owned(),
            "--mcp-config".into(),
            "/m.json".into(),
        ];
        let l = launch(
            &agent(Provider::Claude, "opus"),
            "Do it",
            Path::new("/w"),
            &mcp,
            &[PathBuf::from("/files")],
            Some("abc"),
        )
        .unwrap();
        assert_eq!(
            l.args,
            [
                "Do it",
                "--session-id",
                "abc",
                "--model",
                "opus",
                "--strict-mcp-config",
                "--mcp-config",
                "/m.json",
                "--add-dir",
                "/files"
            ]
        );
        assert_eq!(l.cwd, Path::new("/w"));
    }

    #[test]
    fn codex_gets_its_flags_before_the_prompt_and_no_add_dir() {
        let mcp = vec!["-c".to_owned(), "mcp_servers.x.enabled=false".into()];
        let l = launch(
            &agent(Provider::Codex, "gpt-x"),
            "Do it",
            Path::new("/w"),
            &mcp,
            &[PathBuf::from("/files")],
            Some("ignored"),
        )
        .unwrap();
        assert_eq!(
            l.args,
            [
                "-c",
                "mcp_servers.x.enabled=false",
                "--model",
                "gpt-x",
                "Do it"
            ]
        );
    }

    #[test]
    fn reopening_a_chat_resumes_the_saved_session_with_the_same_setup() {
        let mcp = vec!["--strict-mcp-config".to_owned()];
        let c = resume(
            &agent(Provider::Claude, "opus"),
            Some("abc"),
            Path::new("/w"),
            &mcp,
            &[PathBuf::from("/files")],
        )
        .unwrap();
        assert_eq!(
            c.args,
            [
                "--resume",
                "abc",
                "--model",
                "opus",
                "--strict-mcp-config",
                "--add-dir",
                "/files"
            ]
        );
        let mcp = vec!["-c".to_owned(), "mcp_servers.x.enabled=false".into()];
        let by_id = resume(
            &agent(Provider::Codex, "m"),
            Some("u-1"),
            Path::new("/w"),
            &mcp,
            &[],
        )
        .unwrap();
        assert_eq!(
            by_id.args,
            [
                "resume",
                "--model",
                "m",
                "-c",
                "mcp_servers.x.enabled=false",
                "u-1"
            ],
            "the overrides come after `resume`, where its own parser reads them"
        );
        assert!(resume(&agent(Provider::Codex, ""), None, Path::new("/w"), &[], &[]).is_err());
        assert!(
            resume(
                &agent(Provider::Claude, ""),
                None,
                Path::new("/w"),
                &[],
                &[]
            )
            .is_err()
        );
        assert!(
            resume(
                &agent(Provider::Custom, ""),
                Some("x"),
                Path::new("/w"),
                &[],
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn no_launch_ever_carries_a_permission_bypass_or_a_sandbox_override() {
        for provider in [Provider::Claude, Provider::Codex] {
            let a = agent(provider, "");
            for l in [
                new_chat(&a, "x", &[], &[]).unwrap(),
                resume(&a, Some("id"), Path::new("/w"), &[], &[]).unwrap(),
            ] {
                let all = l.args.join(" ");
                for bad in [
                    "bypass",
                    "dangerously",
                    "--sandbox",
                    "--permission-mode",
                    "full-auto",
                    "--yolo",
                ] {
                    assert!(!all.contains(bad), "{all}");
                }
            }
        }
    }

    #[test]
    fn a_title_that_looks_like_a_flag_stays_a_prompt_and_other_providers_are_refused() {
        let l = new_chat(&agent(Provider::Claude, ""), "- fix login", &[], &[]).unwrap();
        assert_eq!(l.args[0], "Task:\n- fix login");
        assert!(new_chat(&agent(Provider::Custom, ""), "x", &[], &[]).is_err());
        let long = "x".repeat(MAX_PROMPT_BYTES + 1);
        assert!(new_chat(&agent(Provider::Codex, ""), &long, &[], &[]).is_err());
    }

    fn session_file(home: &Path, day: &str, stamp: &str, id: &str, cwd: &str) {
        let dir = home.join("sessions").join(day);
        std::fs::create_dir_all(&dir).unwrap();
        let meta = serde_json::json!({"type": "session_meta", "payload": {"id": id, "cwd": cwd}});
        std::fs::write(
            dir.join(format!("rollout-{stamp}-{id}.jsonl")),
            format!("{meta}\n{{\"type\":\"event_msg\",\"private\":\"never read\"}}\n"),
        )
        .unwrap();
    }

    #[test]
    fn the_codex_session_of_a_folder_is_the_newest_one_started_there_and_nothing_else() {
        let home = tempfile::tempdir().unwrap();
        let (mine, other) = (home.path().join("mine"), home.path().join("other"));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let (mine_s, other_s) = (mine.to_str().unwrap(), other.to_str().unwrap());
        session_file(
            home.path(),
            "2026/09/24",
            "2026-09-24T10-00-00",
            "old-mine",
            mine_s,
        );
        session_file(
            home.path(),
            "2026/10/02",
            "2026-10-02T09-00-00",
            "new-mine",
            mine_s,
        );
        session_file(
            home.path(),
            "2026/10/03",
            "2026-10-03T09-00-00",
            "not-mine",
            other_s,
        );
        assert_eq!(
            codex_session_in(home.path(), &mine).as_deref(),
            Some("new-mine")
        );
        // Another run's folder never gets this folder's chat, and an empty one gets none.
        assert_eq!(
            codex_session_in(home.path(), &other).as_deref(),
            Some("not-mine")
        );
        let empty = home.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(codex_session_in(home.path(), &empty), None);
        assert_eq!(codex_session_in(&home.path().join("missing"), &mine), None);
    }

    #[test]
    fn lean_context_limits_claude_to_project_settings_on_launch_and_reopen_only_when_asked() {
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
        let has = |l: &Launch| {
            l.args
                .windows(2)
                .any(|w| w == ["--setting-sources", "project"])
        };
        let cwd = Path::new("/w");
        assert!(!has(&launch(&agent, "t", cwd, &[], &[], Some("s")).unwrap()));
        agent.lean_context = true;
        assert!(has(&launch(&agent, "t", cwd, &[], &[], Some("s")).unwrap()));
        assert!(has(&resume(&agent, Some("s"), cwd, &[], &[]).unwrap()));
        // Codex has no such flag: the option never reaches it.
        agent.provider = Provider::Codex;
        assert!(!has(&launch(&agent, "t", cwd, &[], &[], None).unwrap()));
    }
}
