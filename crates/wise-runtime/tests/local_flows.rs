use chrono::Utc;
use std::{path::Path, process::Command as ProcessCommand, time::Duration};
use uuid::Uuid;
use wise_domain::*;
use wise_runtime::Engine;
fn git(repo: &Path, args: &[&str]) {
    let out = ProcessCommand::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
/// The project's first folder resource: the repository these tests attach.
async fn repo_resource(engine: &Engine) -> Option<Uuid> {
    engine.snapshot().await.unwrap().projects[0]
        .resources
        .first()
        .map(|r| r.id)
}
async fn setup() -> (tempfile::TempDir, Engine, Uuid, Uuid) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init"]);
    std::fs::write(repo.join("readme.md"), "original\n").unwrap();
    git(&repo, &["add", "."]);
    git(
        &repo,
        &[
            "-c",
            "user.name=Wise Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            "fixture",
        ],
    );
    let engine = Engine::open(tmp.path().join("data"), tokio::runtime::Handle::current()).unwrap();
    engine
        .execute(Command::SaveSettings(Settings {
            notifications: false,
            ..Default::default()
        }))
        .await
        .unwrap();
    engine
        .execute(Command::CreateProject {
            name: "Local project".into(),
            description: String::new(),
            color: String::new(),
        })
        .await
        .unwrap();
    let project_id = engine.snapshot().await.unwrap().projects[0].id;
    engine
        .execute(Command::SetRepository {
            project_id,
            repository: repo,
        })
        .await
        .unwrap();
    let project = engine.snapshot().await.unwrap().projects[0].id;
    engine
        .execute(Command::CreateIssue {
            project_id: project,
            title: "A task".into(),
            description: "Test fixture".into(),
            remind_at: None,
            due_at: None,
            labels: vec![],
        })
        .await
        .unwrap();
    let snap = engine.snapshot().await.unwrap();
    let issue = snap.issues[0].id;
    let agent = snap
        .agents
        .iter()
        .find(|a| a.provider == Provider::Fixture)
        .unwrap()
        .id;
    (tmp, engine, issue, agent)
}
async fn finished(engine: &Engine, id: Uuid) -> Run {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let run = engine
                .snapshot()
                .await
                .unwrap()
                .runs
                .into_iter()
                .find(|r| r.id == id)
                .unwrap();
            if run.state.terminal() {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn fixture_run_persists_transcript_and_isolated_review() {
    let (tmp, engine, issue, agent) = setup().await;
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id: agent,
            prompt: String::new(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    let run = finished(&engine, id).await;
    assert_eq!(run.state, RunState::Completed);
    assert!(run.worktree.is_dir());
    assert!(!engine.events(id, None).await.unwrap().is_empty());
    std::fs::write(run.worktree.join("new.rs"), "fn main() {}\n").unwrap();
    assert!(engine.diff(id).await.unwrap().contains("+fn main()"));
    assert!(!tmp.path().join("repo/new.rs").exists());
    engine.shutdown().await.unwrap();
}
#[tokio::test]
async fn backup_relocates_attachments_and_preserves_original_data() {
    let (tmp, engine, issue, _) = setup().await;
    let source = tmp.path().join("attachment.txt");
    std::fs::write(&source, "portable attachment").unwrap();
    engine
        .execute(Command::Attach {
            issue_id: issue,
            source,
        })
        .await
        .unwrap();
    let backup = tmp.path().join("backup.db");
    engine
        .execute(Command::Backup(backup.clone()))
        .await
        .unwrap();
    let restore = tmp.path().join("restored");
    wise_runtime::restore_backup(&backup, &restore).unwrap();
    // Other tests fork agent processes in this same process; a child holds a copy of the just
    // released lock file until it execs, so the first open can briefly see the directory as busy.
    let mut attempts = 0;
    let restored = loop {
        match Engine::open(restore.clone(), tokio::runtime::Handle::current()) {
            Ok(engine) => break engine,
            Err(_) if attempts < 40 => {
                attempts += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => panic!("restored data directory never became available: {error}"),
        }
    };
    let snapshot = restored.snapshot().await.unwrap();
    assert_eq!(snapshot.issues.len(), 1);
    assert!(snapshot.attachments[0].path.starts_with(&restore));
    assert_eq!(
        std::fs::read_to_string(&snapshot.attachments[0].path).unwrap(),
        "portable attachment"
    );
    assert!(wise_runtime::restore_backup(&backup, engine.root()).is_err());
    restored.shutdown().await.unwrap();
    engine.shutdown().await.unwrap();
}
#[tokio::test]
async fn same_issue_cannot_have_concurrent_runs_and_cancel_is_truthful() {
    let (_tmp, engine, issue, agent) = setup().await;
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id: agent,
            prompt: String::new(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    assert!(
        engine
            .execute(Command::StartRun {
                issue_id: issue,
                agent_id: agent,
                prompt: String::new(),
                resource_id: repo_resource(&engine).await,
            })
            .await
            .is_err()
    );
    let id = engine.snapshot().await.unwrap().runs[0].id;
    engine.execute(Command::CancelRun(id)).await.unwrap();
    assert_eq!(finished(&engine, id).await.state, RunState::Cancelled);
    engine.shutdown().await.unwrap();
}
#[cfg(unix)]
#[tokio::test]
async fn cancellation_remains_responsive_after_output_pipes_close() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "closed pipes fixture".into(),
        provider: Provider::Custom,
        executable: "/bin/sh".into(),
        arguments: vec![
            "-c".into(),
            "cat >/dev/null; exec 1>&- 2>&-; sleep 60".into(),
        ],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id,
            prompt: "fixture".into(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    tokio::time::sleep(Duration::from_millis(500)).await;
    engine.execute(Command::CancelRun(id)).await.unwrap();
    let run = tokio::time::timeout(Duration::from_secs(5), finished(&engine, id))
        .await
        .unwrap();
    assert_eq!(run.state, RunState::Cancelled);
    engine.shutdown().await.unwrap();
}
#[tokio::test]
async fn missing_cli_fails_with_retained_worktree_and_no_false_success() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "missing".into(),
        provider: Provider::Custom,
        executable: "/wise-fixture-missing-executable".into(),
        arguments: vec![],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id: id,
            prompt: String::new(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    let run = finished(&engine, id).await;
    assert_eq!(run.state, RunState::Failed);
    assert!(run.worktree.is_dir());
    assert!(run.error.unwrap().contains("Cannot launch"));
    engine.shutdown().await.unwrap();
}
#[tokio::test]
async fn missed_schedule_is_recorded_without_starting_work() {
    let (_tmp, engine, issue, agent) = setup().await;
    engine
        .execute(Command::SaveSchedule(Schedule {
            id: Uuid::new_v4(),
            issue_id: issue,
            agent_id: agent,
            interval_minutes: 1,
            next_at: Utc::now() - chrono::Duration::minutes(10),
            enabled: true,
            missed: 0,
            resource_id: repo_resource(&engine).await,
        }))
        .await
        .unwrap();
    engine.tick_schedules().await.unwrap();
    let snapshot = engine.snapshot().await.unwrap();
    assert!(snapshot.runs.is_empty());
    assert!(snapshot.schedules[0].missed >= 10);
    assert!(snapshot.schedules[0].next_at > Utc::now());
    assert!(!snapshot.notices.is_empty());
    engine.shutdown().await.unwrap();
}
#[tokio::test]
async fn exclusive_instance_lock_prevents_two_supervisors() {
    let (_tmp, engine, _, _) = setup().await;
    assert!(Engine::open(engine.root().into(), tokio::runtime::Handle::current()).is_err());
    engine.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "uses an installed provider CLI and its account; requires WISE_RUN_LIVE_AGENTS=1"]
async fn live_codex_smoke() {
    live_provider(Provider::Codex).await;
}
#[tokio::test]
#[ignore = "uses an installed provider CLI and its account; requires WISE_RUN_LIVE_AGENTS=1"]
async fn live_claude_smoke() {
    live_provider(Provider::Claude).await;
}
async fn live_provider(provider: Provider) {
    assert_eq!(std::env::var("WISE_RUN_LIVE_AGENTS").as_deref(), Ok("1"));
    let (_tmp, engine, issue, _) = setup().await;
    let agent = engine
        .snapshot()
        .await
        .unwrap()
        .agents
        .into_iter()
        .find(|a| a.provider == provider)
        .unwrap();
    engine.execute(Command::StartRun{resource_id:repo_resource(&engine).await,issue_id:issue,agent_id:agent.id,prompt:"Reply with exactly WISE_SMOKE_OK. Do not use any tools, read or write files, or run commands.".into()}).await.unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    let result = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let run = engine
                .snapshot()
                .await
                .unwrap()
                .runs
                .into_iter()
                .find(|r| r.id == id)
                .unwrap();
            if run.state.terminal() {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    if result.is_err() {
        engine.execute(Command::CancelRun(id)).await.unwrap();
        engine.shutdown().await.unwrap();
        panic!("Provider did not finish in 120 seconds");
    }
    let run = result.unwrap();
    let events = engine.events(id, None).await.unwrap();
    engine.shutdown().await.unwrap();
    assert_eq!(
        run.state,
        RunState::Completed,
        "{}\n{}",
        run.error.unwrap_or_default(),
        events
            .iter()
            .map(|e| format!("{}: {}", e.kind, e.text))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        events.iter().any(|e| e.text.contains("WISE_SMOKE_OK")),
        "No provider response in transcript"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn worktree_preparation_can_be_cancelled_during_a_blocked_hook() {
    use std::os::unix::fs::PermissionsExt;
    let (tmp, engine, issue, agent) = setup().await;
    let hook = tmp.path().join("repo/.git/hooks/post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nsleep 60\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id: agent,
            prompt: String::new(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    tokio::time::sleep(Duration::from_millis(300)).await;
    engine.execute(Command::CancelRun(id)).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), finished(&engine, id))
            .await
            .unwrap()
            .state,
        RunState::Cancelled
    );
    engine.shutdown().await.unwrap();
}
#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancellation_stops_a_child_tool_process() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "child process fixture".into(),
        provider: Provider::Custom,
        executable: "/bin/sh".into(),
        arguments: vec![
            "-c".into(),
            "cat >/dev/null; sleep 60 & printf 'child=%s\\n' \"$!\"; wait".into(),
        ],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id,
            prompt: "fixture".into(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            for event in engine.events(id, None).await.unwrap() {
                if let Some(pid) = event.text.strip_prefix("child=") {
                    return pid.trim().parse::<u32>().unwrap();
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    engine.execute(Command::CancelRun(id)).await.unwrap();
    assert_eq!(finished(&engine, id).await.state, RunState::Cancelled);
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
    assert!(
        stat.is_err()
            || stat
                .unwrap()
                .rsplit_once(')')
                .unwrap()
                .1
                .trim_start()
                .starts_with('Z'),
        "child still executing"
    );
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn acp_handshake_stream_and_explicit_permission_work_end_to_end() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "ACP fixture".into(),
        provider: Provider::Acp,
        executable: env!("CARGO_BIN_EXE_wise-protocol-fixture").into(),
        arguments: vec!["--permission".into()],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id,
            prompt: "fixture".into(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    let permission = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(permission) = engine.snapshot().await.unwrap().permissions.first() {
                return permission.clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        engine
            .execute(Command::ResolvePermission {
                id: permission.id,
                option: Some("invalid".into())
            })
            .await
            .is_err()
    );
    engine
        .execute(Command::ResolvePermission {
            id: permission.id,
            option: Some("allow".into()),
        })
        .await
        .unwrap();
    let run = finished(&engine, id).await;
    assert_eq!(run.state, RunState::Completed);
    assert_eq!(run.session_id.as_deref(), Some("wise-fixture-session"));
    assert!(engine.snapshot().await.unwrap().permissions.is_empty());
    assert!(
        engine
            .events(id, None)
            .await
            .unwrap()
            .iter()
            .any(|e| e.text.contains("Hello from the ACP fixture"))
    );
    engine.shutdown().await.unwrap();
}
#[tokio::test]
async fn malformed_acp_output_fails_instead_of_reporting_completion() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "ACP malformed fixture".into(),
        provider: Provider::Acp,
        executable: env!("CARGO_BIN_EXE_wise-protocol-fixture").into(),
        arguments: vec!["--malformed".into()],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id,
            prompt: "fixture".into(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    let run = finished(&engine, id).await;
    assert_eq!(run.state, RunState::Failed);
    assert!(run.error.unwrap().contains("Malformed ACP JSON"));
    engine.shutdown().await.unwrap();
}

/// A project with no resources and one issue, plus the fixture agent.
async fn bare_project() -> (tempfile::TempDir, Engine, Uuid, Uuid, Uuid) {
    let tmp = tempfile::tempdir().unwrap();
    let engine = Engine::open(tmp.path().join("data"), tokio::runtime::Handle::current()).unwrap();
    engine
        .execute(Command::CreateProject {
            name: "Marketing".into(),
            description: "Campaigns".into(),
            color: String::new(),
        })
        .await
        .unwrap();
    let project = engine.snapshot().await.unwrap().projects[0].id;
    engine
        .execute(Command::CreateIssue {
            project_id: project,
            title: "Plan launch".into(),
            description: String::new(),
            remind_at: None,
            due_at: None,
            labels: vec![],
        })
        .await
        .unwrap();
    let snap = engine.snapshot().await.unwrap();
    let agent = snap
        .agents
        .iter()
        .find(|a| a.provider == Provider::Fixture)
        .unwrap()
        .id;
    (tmp, engine, project, snap.issues[0].id, agent)
}

async fn start_and_finish(
    engine: &Engine,
    issue: Uuid,
    agent: Uuid,
    resource: Option<Uuid>,
) -> Run {
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id: agent,
            prompt: String::new(),
            resource_id: resource,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs.last().unwrap().id;
    finished(engine, id).await
}

#[tokio::test]
async fn a_project_without_resources_runs_in_private_scratch_space() {
    let (tmp, engine, project, issue, agent) = bare_project().await;
    assert!(
        engine.snapshot().await.unwrap().projects[0]
            .resources
            .is_empty()
    );
    let run = start_and_finish(&engine, issue, agent, None).await;
    assert_eq!(run.state, RunState::Completed, "{:?}", run.error);
    assert!(!run.in_place && run.resource_id.is_none());
    assert!(run.worktree.starts_with(tmp.path().join("data")));
    assert!(
        run.worktree.join(".git").exists(),
        "scratch is its own repository"
    );
    // Files the agent makes show up in the diff, and the project stays untouched.
    std::fs::write(run.worktree.join("brief.md"), "# Launch\n").unwrap();
    assert!(engine.diff(run.id).await.unwrap().contains("+# Launch"));
    let _ = project;
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_plain_folder_is_edited_in_place_and_a_git_folder_gets_an_isolated_copy() {
    let (tmp, engine, project, issue, agent) = bare_project().await;
    let plain = tmp.path().join("media");
    std::fs::create_dir(&plain).unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        vec!["init", "-q"],
        vec![
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "c",
        ],
    ] {
        assert!(
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
    }
    for (title, path) in [("Media", &plain), ("Backend", &repo)] {
        engine
            .execute(Command::AddResource {
                project_id: project,
                title: title.into(),
                kind: ResourceKind::Folder,
                location: path.display().to_string(),
            })
            .await
            .unwrap();
    }
    let resources = engine.snapshot().await.unwrap().projects[0]
        .resources
        .clone();
    let id_of = |t: &str| resources.iter().find(|r| r.title == t).unwrap().id;

    let in_place = start_and_finish(&engine, issue, agent, Some(id_of("Media"))).await;
    assert_eq!(in_place.state, RunState::Completed, "{:?}", in_place.error);
    assert!(in_place.in_place);
    assert_eq!(in_place.worktree, plain.canonicalize().unwrap());
    assert!(engine.diff(in_place.id).await.unwrap().contains("directly"));
    assert!(
        !plain.join(".git").exists(),
        "nothing is initialised in the user's folder"
    );

    let isolated = start_and_finish(&engine, issue, agent, Some(id_of("Backend"))).await;
    assert_eq!(isolated.state, RunState::Completed, "{:?}", isolated.error);
    assert!(!isolated.in_place);
    assert_ne!(isolated.worktree, repo.canonicalize().unwrap());
    assert_eq!(isolated.resource_id, Some(id_of("Backend")));

    // Retrying keeps the choice.
    engine
        .execute(Command::RetryRun(isolated.id))
        .await
        .unwrap();
    let again = engine
        .snapshot()
        .await
        .unwrap()
        .runs
        .last()
        .unwrap()
        .clone();
    assert_eq!(again.resource_id, Some(id_of("Backend")));
    finished(&engine, again.id).await;
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_run_refuses_a_resource_that_is_not_a_folder_of_its_project() {
    let (_tmp, engine, project, issue, agent) = bare_project().await;
    engine
        .execute(Command::AddResource {
            project_id: project,
            title: "Docs".into(),
            kind: ResourceKind::Link,
            location: "https://example.com/brief".into(),
        })
        .await
        .unwrap();
    let link = engine.snapshot().await.unwrap().projects[0].resources[0].id;
    for bad in [link, Uuid::new_v4()] {
        let error = engine
            .execute(Command::StartRun {
                issue_id: issue,
                agent_id: agent,
                prompt: String::new(),
                resource_id: Some(bad),
            })
            .await
            .unwrap_err();
        assert!(!error.0.is_empty());
    }
    assert!(engine.snapshot().await.unwrap().runs.is_empty());
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn agent_prompt_and_named_provider_skills_lead_the_run_prompt() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "Reviewer".into(),
        provider: Provider::Custom,
        executable: "/bin/sh".into(),
        arguments: vec!["-c".into(), "cat >/dev/null".into()],
        model: String::new(),
        prompt: "  You are a careful reviewer.  ".into(),
        service_skills: vec!["tdd".into(), "code-review".into()],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id,
            prompt: "Fix the bug".into(),
            resource_id: repo_resource(&engine).await,
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().runs[0].id;
    let run = finished(&engine, id).await;
    assert!(
        run.prompt
            .starts_with("You are a careful reviewer.\n\nFix the bug"),
        "{}",
        run.prompt
    );
    assert!(
        run.prompt
            .ends_with("installed skills where they apply: tdd, code-review.")
    );
    engine.shutdown().await.unwrap();
}

#[test]
fn agents_saved_before_the_prompt_field_still_load() {
    let old = r#"{"id":"00000000-0000-0000-0000-000000000001","name":"Old","provider":"Codex","executable":"codex","arguments":[],"model":"","group":"squad","skill_ids":[]}"#;
    let agent: Agent = serde_json::from_str(old).unwrap();
    assert!(agent.prompt.is_empty() && agent.service_skills.is_empty());
}

#[tokio::test]
async fn two_runs_cannot_edit_the_same_plain_folder_at_once_and_other_folders_stay_free() {
    let (tmp, engine, project, issue, agent) = bare_project().await;
    engine
        .execute(Command::CreateIssue {
            project_id: project,
            title: "Second".into(),
            description: String::new(),
            remind_at: None,
            due_at: None,
            labels: vec![],
        })
        .await
        .unwrap();
    let second = engine.snapshot().await.unwrap().issues[1].id;
    let slow = Agent {
        id: Uuid::new_v4(),
        name: "Slow".into(),
        provider: Provider::Custom,
        executable: "/bin/sh".into(),
        arguments: vec!["-c".into(), "sleep 30".into()],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let slow_id = slow.id;
    engine.execute(Command::SaveAgent(slow)).await.unwrap();
    for name in ["shared", "other"] {
        let dir = tmp.path().join(name);
        std::fs::create_dir(&dir).unwrap();
        engine
            .execute(Command::AddResource {
                project_id: project,
                title: name.into(),
                kind: ResourceKind::Folder,
                location: dir.display().to_string(),
            })
            .await
            .unwrap();
    }
    let resources = engine.snapshot().await.unwrap().projects[0]
        .resources
        .clone();
    let id_of = |t: &str| resources.iter().find(|r| r.title == t).unwrap().id;
    let start = |issue_id, agent_id, resource| {
        engine.execute(Command::StartRun {
            issue_id,
            agent_id,
            prompt: String::new(),
            resource_id: Some(resource),
        })
    };
    start(issue, slow_id, id_of("shared")).await.unwrap();
    let error = start(second, agent, id_of("shared")).await.unwrap_err();
    assert!(
        error.0.contains("already editing that folder"),
        "{}",
        error.0
    );
    start(second, agent, id_of("other"))
        .await
        .expect("a different folder is free");
    let running = engine.snapshot().await.unwrap().runs[0].id;
    engine.execute(Command::CancelRun(running)).await.unwrap();
    finished(&engine, running).await;
    start(issue, agent, id_of("shared"))
        .await
        .expect("free again once the first run ended");
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_scheduled_run_whose_folder_was_removed_is_reported_in_the_inbox() {
    let (tmp, engine, project, issue, agent) = bare_project().await;
    let dir = tmp.path().join("assets");
    std::fs::create_dir(&dir).unwrap();
    engine
        .execute(Command::AddResource {
            project_id: project,
            title: "Assets".into(),
            kind: ResourceKind::Folder,
            location: dir.display().to_string(),
        })
        .await
        .unwrap();
    let resource = engine.snapshot().await.unwrap().projects[0].resources[0].id;
    engine
        .execute(Command::SaveSchedule(Schedule {
            id: Uuid::new_v4(),
            issue_id: issue,
            agent_id: agent,
            interval_minutes: 60,
            next_at: Utc::now() - chrono::Duration::seconds(5),
            enabled: true,
            missed: 0,
            resource_id: Some(resource),
        }))
        .await
        .unwrap();
    engine
        .execute(Command::RemoveResource {
            project_id: project,
            resource_id: resource,
        })
        .await
        .unwrap();
    engine.tick_schedules().await.unwrap();
    let snap = engine.snapshot().await.unwrap();
    assert!(snap.runs.is_empty(), "nothing ran in some other folder");
    assert!(
        snap.notices
            .iter()
            .any(|n| n.text.contains("was not started")),
        "{:?}",
        snap.notices
    );
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_terminal_run_gets_its_launch_and_ends_once_with_the_issue_in_review() {
    let (tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "Terminal agent".into(),
        provider: Provider::Claude,
        executable: "/bin/true".into(),
        arguments: vec![],
        model: "opus".into(),
        prompt: "Be careful.".into(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    let attached = tmp.path().join("brief.txt");
    std::fs::write(&attached, "details").unwrap();
    engine
        .execute(Command::Attach {
            issue_id: issue,
            source: attached,
        })
        .await
        .unwrap();

    let (id, launch) = engine
        .start_terminal(issue, agent_id, String::new(), None)
        .await
        .unwrap();
    assert_eq!(launch.program, "/bin/true");
    assert!(
        launch.args[0].starts_with("Be careful."),
        "{:?}",
        launch.args
    );
    assert!(
        launch.args[0].contains("brief.txt"),
        "the attached file is listed for the agent"
    );
    assert!(launch.args.windows(2).any(|w| w == ["--model", "opus"]));
    let dir = launch
        .args
        .iter()
        .skip_while(|a| *a != "--add-dir")
        .nth(1)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(format!("{dir}/brief.txt")).unwrap(),
        "details"
    );
    assert!(
        launch.cwd.is_dir(),
        "the folder exists before the terminal starts"
    );

    let snapshot = engine.snapshot().await.unwrap();
    assert_eq!(snapshot.runs[0].state, RunState::Running);
    // One agent run per issue at a time, terminal or not.
    assert!(
        engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .is_err()
    );

    engine
        .finish_terminal(id, RunState::Completed, None)
        .await
        .unwrap();
    engine
        .finish_terminal(id, RunState::Failed, Some("late".into()))
        .await
        .unwrap();
    let snapshot = engine.snapshot().await.unwrap();
    assert_eq!(
        snapshot.runs[0].state,
        RunState::Completed,
        "only the first finish counts"
    );
    assert_eq!(
        snapshot
            .issues
            .iter()
            .find(|i| i.id == issue)
            .unwrap()
            .status,
        Status::Review
    );
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn quitting_interrupts_a_terminal_run_instead_of_hanging() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "Terminal agent".into(),
        provider: Provider::Codex,
        executable: "/bin/true".into(),
        arguments: vec![],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    engine
        .start_terminal(issue, agent_id, String::new(), None)
        .await
        .unwrap();
    engine.shutdown().await.unwrap();
    let run = engine.snapshot().await.unwrap().runs.remove(0);
    assert_eq!(run.state, RunState::Interrupted);
}

#[tokio::test]
async fn other_providers_cannot_open_in_a_terminal_and_leave_no_open_run() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "Fixture".into(),
        provider: Provider::Fixture,
        executable: String::new(),
        arguments: vec![],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    assert!(
        engine
            .start_terminal(issue, agent_id, String::new(), None)
            .await
            .is_err()
    );
    let runs = engine.snapshot().await.unwrap().runs;
    assert!(runs.iter().all(|r| r.state.terminal()), "{runs:?}");
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_terminal_run_always_gets_the_whole_issue_and_a_typed_prompt_is_added_to_it() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "Terminal agent".into(),
        provider: Provider::Codex,
        executable: "/bin/true".into(),
        arguments: vec![],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    let snapshot = engine.snapshot().await.unwrap();
    let issue_record = snapshot
        .issues
        .iter()
        .find(|i| i.id == issue)
        .unwrap()
        .clone();
    let (_, launch) = engine
        .start_terminal(issue, agent_id, "Use British spelling".into(), None)
        .await
        .unwrap();
    let prompt = launch.args.last().unwrap();
    assert!(prompt.starts_with(&issue_record.title), "{prompt}");
    assert!(prompt.contains(&issue_record.description), "{prompt}");
    assert!(
        prompt.contains("Additional instructions for this run:\nUse British spelling"),
        "{prompt}"
    );
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_finished_terminal_chat_can_be_reopened_once_in_its_own_folder() {
    let (_tmp, engine, issue, _) = setup().await;
    let agent = Agent {
        id: Uuid::new_v4(),
        name: "Terminal agent".into(),
        provider: Provider::Claude,
        executable: "/bin/true".into(),
        arguments: vec![],
        model: "opus".into(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    };
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    let (id, first) = engine
        .start_terminal(issue, agent_id, String::new(), None)
        .await
        .unwrap();
    // Claude Code is started with the run's id as its session, so the chat can be found again.
    assert!(
        first
            .args
            .windows(2)
            .any(|w| w == ["--session-id", id.to_string().as_str()])
    );
    // A run that is still going cannot be reopened.
    assert!(engine.reopen_terminal(id).await.is_err());
    engine
        .finish_terminal(id, RunState::Completed, None)
        .await
        .unwrap();

    let again = engine.reopen_terminal(id).await.unwrap();
    assert_eq!(again.args[..2], ["--resume".to_owned(), id.to_string()]);
    assert_eq!(
        again.cwd, first.cwd,
        "the chat continues in the run's own folder"
    );
    let snapshot = engine.snapshot().await.unwrap();
    assert_eq!(snapshot.runs.len(), 1, "the same run record is reused");
    assert_eq!(snapshot.runs[0].state, RunState::Running);
    assert!(
        engine.reopen_terminal(id).await.is_err(),
        "not twice at once"
    );

    engine
        .finish_terminal(id, RunState::Completed, None)
        .await
        .unwrap();
    // Without its folder there is nothing to continue in.
    std::fs::remove_dir_all(&first.cwd).unwrap();
    let err = engine.reopen_terminal(id).await.unwrap_err().0;
    assert!(err.contains("folder is gone"), "{err}");
    engine.shutdown().await.unwrap();
}

/// A second Git folder for the task, added to the project as a "Frontend" resource.
async fn add_folder(
    engine: &Engine,
    tmp: &std::path::Path,
    title: &str,
) -> (Uuid, std::path::PathBuf) {
    let dir = tmp.join(title);
    std::fs::create_dir(&dir).unwrap();
    git(&dir, &["init"]);
    std::fs::write(dir.join("app.txt"), "one\n").unwrap();
    git(&dir, &["add", "."]);
    git(
        &dir,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-m",
            "c",
        ],
    );
    let project = engine.snapshot().await.unwrap().projects[0].id;
    engine
        .execute(Command::AddResource {
            project_id: project,
            title: title.into(),
            kind: ResourceKind::Folder,
            location: dir.display().to_string(),
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().projects[0]
        .resources
        .iter()
        .find(|r| r.title == title)
        .unwrap()
        .id;
    (id, dir)
}

fn claude_agent() -> Agent {
    Agent {
        id: Uuid::new_v4(),
        name: "Terminal agent".into(),
        provider: Provider::Claude,
        executable: "/bin/true".into(),
        arguments: vec![],
        model: String::new(),
        prompt: String::new(),
        service_skills: vec![],
        mcp_servers: vec![],
        lean_context: false,
        avatar: Default::default(),
        skill_ids: vec![],
    }
}

#[tokio::test]
async fn a_task_with_two_folders_opens_an_isolated_copy_of_each_and_diffs_both() {
    let (tmp, engine, issue, _) = setup().await;
    let (frontend, original) = add_folder(&engine, tmp.path(), "Frontend").await;
    let snap = engine.snapshot().await.unwrap();
    let backend = snap.projects[0]
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::Folder && r.title != "Frontend")
        .map(|r| r.id)
        .expect("the project's repository is a folder");
    let mut task = snap.issues[0].clone();
    task.resource_ids = vec![backend, frontend];
    engine.execute(Command::SaveIssue(task)).await.unwrap();
    let agent = claude_agent();
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();

    let (id, launch) = engine
        .start_terminal(issue, agent_id, String::new(), Some(backend))
        .await
        .unwrap();
    let run = engine
        .snapshot()
        .await
        .unwrap()
        .runs
        .into_iter()
        .find(|r| r.id == id)
        .unwrap();
    assert_eq!(run.extras.len(), 1);
    let extra = &run.extras[0];
    assert_eq!(extra.title, "Frontend");
    assert!(!extra.in_place);
    assert_ne!(
        extra.root, original,
        "an isolated copy, never the user's folder"
    );
    assert!(
        extra.root.starts_with(tmp.path().join("data")),
        "under Wise's own folders"
    );
    // The agent is told, and may open the copy.
    let prompt = &launch.args[0];
    assert!(
        prompt.contains("spans more than one folder") && prompt.contains("Frontend:"),
        "{prompt}"
    );
    let dirs: Vec<&String> = launch
        .args
        .iter()
        .zip(launch.args.iter().skip(1))
        .filter(|(a, _)| *a == "--add-dir")
        .map(|(_, b)| b)
        .collect();
    assert!(
        dirs.iter().any(|d| **d == extra.path.display().to_string()),
        "{dirs:?}"
    );
    // A change in the copy shows in the run's diff under the folder's heading; the original is unchanged.
    std::fs::write(extra.root.join("app.txt"), "two\n").unwrap();
    let diff = engine.diff(id).await.unwrap();
    assert!(
        diff.contains("=== Frontend ===") && diff.contains("+two"),
        "{diff}"
    );
    assert_eq!(
        std::fs::read_to_string(original.join("app.txt")).unwrap(),
        "one\n"
    );
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_second_run_cannot_edit_a_plain_extra_folder_another_run_is_editing() {
    let (tmp, engine, issue, _) = setup().await;
    let plain = tmp.path().join("assets");
    std::fs::create_dir(&plain).unwrap();
    let project = engine.snapshot().await.unwrap().projects[0].id;
    engine
        .execute(Command::AddResource {
            project_id: project,
            title: "Assets".into(),
            kind: ResourceKind::Folder,
            location: plain.display().to_string(),
        })
        .await
        .unwrap();
    let snap = engine.snapshot().await.unwrap();
    let assets = snap.projects[0]
        .resources
        .iter()
        .find(|r| r.title == "Assets")
        .unwrap()
        .id;
    engine
        .execute(Command::CreateIssue {
            project_id: project,
            title: "Other".into(),
            description: String::new(),
            remind_at: None,
            due_at: None,
            labels: vec![],
        })
        .await
        .unwrap();
    let snap = engine.snapshot().await.unwrap();
    let other = snap.issues.iter().find(|i| i.title == "Other").unwrap().id;
    for id in [issue, other] {
        let mut task = snap.issues.iter().find(|i| i.id == id).unwrap().clone();
        task.resource_ids = vec![Uuid::nil(), assets];
        engine.execute(Command::SaveIssue(task)).await.unwrap();
    }
    let agent = claude_agent();
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    let (_, launch) = engine
        .start_terminal(issue, agent_id, String::new(), None)
        .await
        .unwrap();
    assert!(
        launch
            .args
            .iter()
            .any(|a| a == &plain.display().to_string()),
        "edited directly"
    );
    let refused = engine
        .start_terminal(other, agent_id, String::new(), None)
        .await
        .unwrap_err();
    assert!(refused.0.contains("already editing"), "{}", refused.0);
    engine.shutdown().await.unwrap();
}

/// A plain (non-Git) folder added as the resource `title`.
async fn add_plain(
    engine: &Engine,
    tmp: &std::path::Path,
    title: &str,
) -> (Uuid, std::path::PathBuf) {
    let dir = tmp.join(title);
    std::fs::create_dir(&dir).unwrap();
    let project = engine.snapshot().await.unwrap().projects[0].id;
    engine
        .execute(Command::AddResource {
            project_id: project,
            title: title.into(),
            kind: ResourceKind::Folder,
            location: dir.display().to_string(),
        })
        .await
        .unwrap();
    let id = engine.snapshot().await.unwrap().projects[0]
        .resources
        .iter()
        .find(|r| r.title == title)
        .unwrap()
        .id;
    (id, dir)
}

#[tokio::test]
async fn a_plain_main_folder_still_shows_a_git_extra_folders_changes_and_reopen_keeps_it() {
    let (tmp, engine, issue, _) = setup().await;
    let (plain, _) = add_plain(&engine, tmp.path(), "Notes").await;
    let (frontend, _) = add_folder(&engine, tmp.path(), "Frontend").await;
    let mut task = engine.snapshot().await.unwrap().issues[0].clone();
    task.resource_ids = vec![plain, frontend];
    engine.execute(Command::SaveIssue(task)).await.unwrap();
    let agent = claude_agent();
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();

    let (id, _) = engine
        .start_terminal(issue, agent_id, String::new(), Some(plain))
        .await
        .unwrap();
    let run = engine.snapshot().await.unwrap().runs.remove(0);
    assert!(run.in_place, "the main folder is edited directly");
    let extra = run.extras[0].clone();
    std::fs::write(extra.root.join("app.txt"), "two\n").unwrap();
    let diff = engine.diff(id).await.unwrap();
    assert!(
        diff.contains("worked directly"),
        "the main folder's note stays: {diff}"
    );
    assert!(
        diff.contains("=== Frontend ===") && diff.contains("+two"),
        "{diff}"
    );

    // The reopened chat is given the second folder too.
    engine
        .finish_terminal(id, RunState::Completed, None)
        .await
        .unwrap();
    let again = engine.reopen_terminal(id).await.unwrap();
    let dirs: Vec<&String> = again
        .args
        .iter()
        .zip(again.args.iter().skip(1))
        .filter(|(a, _)| *a == "--add-dir")
        .map(|(_, b)| b)
        .collect();
    assert!(
        dirs.iter().any(|d| **d == extra.path.display().to_string()),
        "{dirs:?}"
    );
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_chat_cannot_be_reopened_onto_a_plain_extra_folder_another_run_now_holds() {
    let (tmp, engine, issue, _) = setup().await;
    let (shared, _) = add_plain(&engine, tmp.path(), "Shared").await;
    let snap = engine.snapshot().await.unwrap();
    let project = snap.projects[0].id;
    engine
        .execute(Command::CreateIssue {
            project_id: project,
            title: "Other".into(),
            description: String::new(),
            remind_at: None,
            due_at: None,
            labels: vec![],
        })
        .await
        .unwrap();
    let snap = engine.snapshot().await.unwrap();
    let other = snap.issues.iter().find(|i| i.title == "Other").unwrap().id;
    for id in [issue, other] {
        let mut task = snap.issues.iter().find(|i| i.id == id).unwrap().clone();
        task.resource_ids = vec![Uuid::nil(), shared];
        engine.execute(Command::SaveIssue(task)).await.unwrap();
    }
    let agent = claude_agent();
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    let (first, _) = engine
        .start_terminal(issue, agent_id, String::new(), None)
        .await
        .unwrap();
    engine
        .finish_terminal(first, RunState::Completed, None)
        .await
        .unwrap();
    // Another task takes the folder while the first chat is closed.
    engine
        .start_terminal(other, agent_id, String::new(), None)
        .await
        .unwrap();
    let refused = engine.reopen_terminal(first).await.unwrap_err();
    assert!(refused.0.contains("already editing"), "{}", refused.0);
    engine.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_git_folder_with_no_commits_yet_opens_a_copy_holding_its_files() {
    let (tmp, engine, issue, _) = setup().await;
    // `git init` and a file, but never a commit (and the user's own `status.showUntrackedFiles=no`
    // must not matter).
    let dir = tmp.path().join("fresh");
    std::fs::create_dir(&dir).unwrap();
    git(&dir, &["init"]);
    std::fs::write(dir.join("hello.py"), "print(1)\n").unwrap();
    let project = engine.snapshot().await.unwrap().projects[0].id;
    engine
        .execute(Command::AddResource {
            project_id: project,
            title: "Fresh".into(),
            kind: ResourceKind::Folder,
            location: dir.display().to_string(),
        })
        .await
        .unwrap();
    let fresh = engine.snapshot().await.unwrap().projects[0]
        .resources
        .iter()
        .find(|r| r.title == "Fresh")
        .unwrap()
        .id;
    let agent = claude_agent();
    let agent_id = agent.id;
    engine.execute(Command::SaveAgent(agent)).await.unwrap();
    let (id, launch) = engine
        .start_terminal(issue, agent_id, String::new(), Some(fresh))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(launch.cwd.join("hello.py")).unwrap(),
        "print(1)\n",
        "the copy holds the folder's files"
    );
    let run = engine.snapshot().await.unwrap().runs.remove(0);
    assert_eq!(run.base_commit.len(), 40);
    let first = engine.diff(id).await.unwrap();
    assert!(first.contains("No changes"), "nothing changed yet: {first}");
    std::fs::write(launch.cwd.join("hello.py"), "print(2)\n").unwrap();
    let diff = engine.diff(id).await.unwrap();
    assert!(
        diff.contains("-print(1)") && diff.contains("+print(2)"),
        "{diff}"
    );
    // The user's folder: still no commit, no new branch, untouched file.
    assert!(
        !std::process::Command::new("git")
            .args([
                "-C",
                dir.to_str().unwrap(),
                "rev-parse",
                "--verify",
                "-q",
                "HEAD"
            ])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("hello.py")).unwrap(),
        "print(1)\n"
    );
    engine.shutdown().await.unwrap();
}
