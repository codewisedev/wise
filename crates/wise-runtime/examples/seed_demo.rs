//! Creates original demonstration data in an explicitly supplied fresh directory.
use chrono::Utc;
use std::{path::PathBuf, process::Command as Process};
use uuid::Uuid;
use wise_domain::*;
use wise_runtime::Engine;
#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let root = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("Pass a fresh demo data directory")?,
    );
    if root.join("wise.db").exists() {
        return Err("Refusing to overwrite an existing workspace".into());
    }
    std::fs::create_dir_all(&root)?;
    let repo = root.join("demo-repository");
    std::fs::create_dir(&repo)?;
    for args in [
        vec!["init"],
        vec![
            "-c",
            "user.name=Wise Demo",
            "-c",
            "user.email=demo@example.invalid",
            "commit",
            "--allow-empty",
            "-m",
            "Initial demo",
        ],
    ] {
        let status = Process::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .status()?;
        if !status.success() {
            return Err("Demo repository initialization failed".into());
        }
    }
    let engine = Engine::open(root.clone(), tokio::runtime::Handle::current())?;
    engine
        .execute(Command::SaveSettings(Settings {
            notifications: false,
            ..Default::default()
        }))
        .await?;
    engine
        .execute(Command::CreateProject {
            name: "Wise Studio".into(),
            description: "Demo project with a local repository.".into(),
            color: String::new(),
        })
        .await?;
    let project = engine.snapshot().await?.projects[0].id;
    engine
        .execute(Command::SetRepository {
            project_id: project,
            repository: repo,
        })
        .await?;
    for (title, description) in [
        (
            "Build a welcoming project overview",
            "A useful starting point for the day's work.",
        ),
        (
            "Review the local agent workflow",
            "Keep every decision and diff connected to its issue.",
        ),
        (
            "Improve keyboard navigation",
            "Make the entire workspace comfortable without a mouse.",
        ),
        (
            "Document backup and recovery",
            "Keep local work safe and recoverable.",
        ),
    ] {
        engine
            .execute(Command::CreateIssue {
                project_id: project,
                title: title.into(),
                description: description.into(),
                remind_at: None,
                due_at: None,
                labels: vec![],
            })
            .await?;
    }
    let snapshot = engine.snapshot().await?;
    for (index, mut issue) in snapshot.issues.into_iter().enumerate() {
        issue.status = Status::ALL[index];
        issue.labels = vec![
            if index % 2 == 0 {
                "experience"
            } else {
                "foundation"
            }
            .into(),
        ];
        issue.due_at = Some(Utc::now() + chrono::Duration::days(index as i64 + 1));
        engine.execute(Command::SaveIssue(issue)).await?;
    }
    // Two subtasks of the first issue, one of them already done, to show the relation.
    let first = engine.snapshot().await?.issues[0].id;
    for title in [
        "Sketch the empty states",
        "Check the contrast of muted text",
    ] {
        engine
            .execute(Command::CreateSubtask {
                parent_id: first,
                title: title.into(),
                description: String::new(),
            })
            .await?;
    }
    let mut done = engine.snapshot().await?.issues.pop().unwrap();
    done.status = Status::Done;
    engine.execute(Command::SaveIssue(done)).await?;
    let snapshot = engine.snapshot().await?;
    let issue = snapshot.issues[0].id;
    let fixture = snapshot
        .agents
        .iter()
        .find(|a| a.provider == Provider::Fixture)
        .unwrap()
        .id;
    let skill=Skill{id:Uuid::new_v4(),name:"Careful code review".into(),instructions:"Explain concrete risks, inspect the diff, and run focused verification.\n\nPreserve the user's work.".into()};
    engine.execute(Command::SaveSkill(skill)).await?;
    engine.execute(Command::Comment{issue_id:issue,text:"The workspace runs entirely on this computer. Agent responses and Git review stay with the task.".into()}).await?;
    engine
        .execute(Command::SaveSchedule(Schedule {
            id: Uuid::new_v4(),
            issue_id: issue,
            agent_id: fixture,
            interval_minutes: 60,
            next_at: Utc::now() + chrono::Duration::hours(1),
            enabled: true,
            missed: 0,
            resource_id: None,
        }))
        .await?;
    engine
        .execute(Command::StartRun {
            issue_id: issue,
            agent_id: fixture,
            prompt: "Demonstrate the local task loop".into(),
            resource_id: engine.snapshot().await?.projects[0]
                .resources
                .first()
                .map(|r| r.id),
        })
        .await?;
    loop {
        if engine
            .snapshot()
            .await?
            .runs
            .iter()
            .all(|r| r.state.terminal())
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let project_id = engine.snapshot().await?.projects[0].id;
    let mut settings = engine.snapshot().await?.settings;
    settings.labels = ["bug", "feature", "design", "docs", "urgent"]
        .map(String::from)
        .to_vec();
    engine.execute(Command::SaveSettings(settings)).await?;
    // A plain (non-Git) folder, kept away from the data folder: agents may edit it directly.
    let assets = root.join("campaign-assets");
    std::fs::create_dir_all(&assets)?;
    // A second plain folder, so a task can span two of them.
    let frontend = root.join("demo-frontend");
    std::fs::create_dir_all(&frontend)?;
    for (title, kind, location) in [
        (
            "Backend",
            ResourceKind::Folder,
            root.join("demo-repository").display().to_string(),
        ),
        (
            "Frontend",
            ResourceKind::Folder,
            frontend.display().to_string(),
        ),
        (
            "Campaign assets",
            ResourceKind::Folder,
            assets.display().to_string(),
        ),
        ("Source", ResourceKind::GitHub, "acme/wise-studio".into()),
        (
            "Pipelines",
            ResourceKind::GitLab,
            "https://gitlab.com/acme/platform/wise-ci".into(),
        ),
    ] {
        engine
            .execute(Command::AddResource {
                project_id,
                title: title.into(),
                kind,
                location,
            })
            .await?;
    }
    engine
        .execute(Command::SaveWorkflow(Workflow::engineering()))
        .await?;
    engine.shutdown().await?;
    let run = engine.snapshot().await?.runs[0].clone();
    std::fs::write(
        run.worktree.join("welcome.rs"),
        "fn main() {\n    println!(\"Welcome to Wise\");\n}\n",
    )?;
    drop(engine);
    let store = wise_storage::Store::open(&root.join("wise.db"))?;
    for index in 0..2500 {
        store.event(
            run.id,
            "progress",
            &format!("Verification event {index}: local transcript pagination remains responsive."),
        )?;
    }
    store.event(run.id,"assistant","# Ready for review\n\nThe local workflow is **complete**.\n\n```rust\nfn main() { println!(\"Welcome to Wise\"); }\n```\n\n- Isolated worktree\n- Persistent output\n- Explicit human review")?;
    // Inbox: a few already-read items, then fresh unread ones, so both tabs have content.
    for text in [
        "Schedule \"Nightly review\" ran on time",
        "Run 3f9a21c0: Completed",
        "Backup saved to ~/backups/wise-2026-12-12.db",
    ] {
        store.notice(text)?;
    }
    store.apply(Command::ReadNotices)?;
    for text in [
        "Run 7be4d1a2: Failed — the agent exited with status 1",
        "Scheduled run was not started: no agent assigned",
        "Scheduler: missed 2 occurrences while Wise was closed",
    ] {
        store.notice(text)?;
    }
    println!("Demo data ready: {}", root.display());
    Ok(())
}
