//! Local application service and supervised agent execution. No network server.
mod acp;
pub mod catalog;
pub mod connect;
pub mod git;
pub mod hosting;
pub mod manage;
pub mod place;
pub mod prefs;
pub mod provider;
pub mod sync;
pub mod terminal;
pub mod usage;
pub mod workflow;

/// Restore a portable database/attachment backup into a fresh data root.
pub fn restore_backup(source: &Path, root: &Path) -> Result<()> {
    Store::validate_backup(source)?;
    if root.join("wise.db").exists() || root.join("attachments").exists() {
        return Err(Error("Restore requires a fresh data directory".into()));
    }
    std::fs::create_dir_all(root)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("wise.lock"))?;
    lock.try_lock_exclusive()
        .map_err(|_| Error("Wise is using this data directory".into()))?;
    let bundle = source.with_extension("attachments");
    if !bundle.is_dir() {
        return Err(Error("The backup attachments directory is missing".into()));
    }
    std::fs::copy(source, root.join("wise.db"))?;
    copy_tree(&bundle, &root.join("attachments"))?;
    let store = Store::open(&root.join("wise.db"))?;
    for mut attachment in store.list::<Attachment>("attachment")? {
        attachment.path = root.join("attachments").join(attachment.id.to_string());
        if !attachment.path.is_file() {
            return Err(Error(format!(
                "Backup missing attachment {}",
                attachment.name
            )));
        }
        store.put("attachment", attachment.id, &attachment)?;
    }
    store.recover()?;
    Ok(())
}

use chrono::Utc;
use directories::ProjectDirs;
use fs2::FileExt;
use std::{
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    runtime::Handle,
    sync::{Mutex as AsyncMutex, watch},
};
use uuid::Uuid;
use wise_domain::*;
use wise_storage::Store;

#[derive(Clone)]
pub struct Engine(Arc<Inner>);
struct Inner {
    root: PathBuf,
    store: Arc<Mutex<Store>>,
    active: Mutex<HashMap<Uuid, watch::Sender<bool>>>,
    gate: AsyncMutex<()>,
    schedule_gate: AsyncMutex<()>,
    syncing: Mutex<std::collections::HashSet<Uuid>>,
    shutting_down: AtomicBool,
    runtime: Handle,
    _lock: File,
    health: Mutex<HashMap<Uuid, String>>,
    approvals: Mutex<HashMap<Uuid, tokio::sync::oneshot::Sender<Option<String>>>>,
}
fn error(e: impl std::fmt::Display) -> Error {
    Error(e.to_string())
}
pub fn data_directory() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("WISE_DATA_DIR") {
        return Ok(PathBuf::from(path));
    }
    ProjectDirs::from("app", "Wise", "Wise")
        .map(|d| d.data_local_dir().to_owned())
        .ok_or_else(|| Error("Cannot find an application data directory; set WISE_DATA_DIR".into()))
}
impl Engine {
    pub fn open(root: PathBuf, runtime: Handle) -> Result<Self> {
        std::fs::create_dir_all(&root)?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join("wise.lock"))?;
        lock.try_lock_exclusive()
            .map_err(|_| Error("Wise is already running with this data directory".into()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        }
        std::fs::create_dir_all(root.join("worktrees"))?;
        std::fs::create_dir_all(root.join("attachments"))?;
        // Per-run MCP configs hold credentials and are only needed while a run lives.
        let _ = std::fs::remove_dir_all(root.join("mcp"));
        let store = Store::open(&root.join("wise.db"))?;
        store.recover()?;
        if store.list::<Agent>("agent")?.is_empty() {
            for provider in [Provider::Codex, Provider::Claude, Provider::Fixture] {
                let a = Agent {
                    id: Uuid::new_v4(),
                    name: provider.to_string(),
                    provider,
                    executable: provider.executable().into(),
                    arguments: vec![],
                    model: String::new(),
                    prompt: String::new(),
                    service_skills: vec![],
                    mcp_servers: vec![],
                    lean_context: false,
                    avatar: Default::default(),
                    skill_ids: vec![],
                };
                store.put("agent", a.id, &a)?;
            }
        }
        Ok(Self(Arc::new(Inner {
            root,
            store: Arc::new(Mutex::new(store)),
            active: Mutex::new(HashMap::new()),
            gate: AsyncMutex::new(()),
            schedule_gate: AsyncMutex::new(()),
            syncing: Mutex::new(Default::default()),
            shutting_down: AtomicBool::new(false),
            runtime,
            _lock: lock,
            health: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
        })))
    }
    pub fn root(&self) -> &Path {
        &self.0.root
    }
    async fn db<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = self.0.store.clone();
        tokio::task::spawn_blocking(move || {
            let guard = store.lock().map_err(error)?;
            f(&guard)
        })
        .await
        .map_err(error)?
    }
    pub async fn snapshot(&self) -> Result<Snapshot> {
        if let Some(message) = self
            .0
            .health
            .lock()
            .map_err(error)?
            .values()
            .next()
            .cloned()
        {
            return Err(Error(message));
        }
        self.db(Store::snapshot).await
    }
    pub async fn events(&self, id: Uuid, before: Option<u64>) -> Result<Vec<RunEvent>> {
        self.db(move |s| s.events(id, before, 200)).await
    }
    pub async fn export(&self, id: Uuid, path: PathBuf) -> Result<()> {
        self.db(move |s| s.export_events(id, &path)).await
    }
    pub async fn diff(&self, id: Uuid) -> Result<String> {
        let run: Run = self.db(move |s| s.get("run", id)).await?;
        let mut text = if run.in_place {
            format!(
                "This run worked directly in {}, which is not a Git repository, so there is no isolated copy to compare.\n",
                run.worktree.display()
            )
        } else {
            git::diff(&run.worktree, &run.base_commit).await?
        };
        // The task's other folders follow, each under its own heading.
        for extra in run.extras.iter().filter(|e| !e.in_place) {
            text.push_str(&format!("\n=== {} ===\n", extra.title));
            text.push_str(&git::diff(&extra.root, &extra.base).await?);
        }
        Ok(text)
    }
    pub async fn execute(&self, command: Command) -> Result<()> {
        if self.0.shutting_down.load(Ordering::SeqCst) {
            return Err(Error("Wise is shutting down".into()));
        }
        match command {
            Command::SetRepository {
                project_id,
                repository,
            } => {
                let repository = git::verify(&repository).await?;
                self.db(move |s| {
                    s.apply(Command::SetRepository {
                        project_id,
                        repository,
                    })
                })
                .await
            }
            Command::StartRun {
                issue_id,
                agent_id,
                prompt,
                resource_id,
            } => self
                .start(issue_id, agent_id, prompt, resource_id, None, false)
                .await
                .map(|_| ()),
            Command::RetryRun(id) => {
                let run: Run = self.db(move |s| s.get("run", id)).await?;
                if !run.state.terminal() {
                    return Err(Error("Run is still active".into()));
                }
                self.start(
                    run.issue_id,
                    run.agent_id,
                    run.prompt,
                    run.resource_id,
                    None,
                    false,
                )
                .await
                .map(|_| ())
            }
            Command::ResumeRun { run_id, prompt } => {
                let run: Run = self.db(move |s| s.get("run", run_id)).await?;
                if !run.state.terminal() {
                    return Err(Error("Stop the current run before resuming".into()));
                }
                let session = run
                    .session_id
                    .clone()
                    .ok_or_else(|| Error("This run has no provider session to resume".into()))?;
                let agent: Agent = self.db(move |s| s.get("agent", run.agent_id)).await?;
                if agent.provider != run.provider {
                    return Err(Error("Agent provider changed since this run; restore its original provider before resuming".into()));
                }
                if !agent.provider.capabilities().resume {
                    return Err(Error("This provider cannot resume".into()));
                }
                self.start(
                    run.issue_id,
                    run.agent_id,
                    prompt,
                    run.resource_id,
                    Some((session, run)),
                    false,
                )
                .await
                .map(|_| ())
            }
            Command::ResolvePermission { id, option } => {
                let requested: PermissionRequest =
                    self.db(move |s| s.get("permission", id)).await?;
                if let Some(ref choice) = option
                    && !requested.options.iter().any(|o| o.id == *choice)
                {
                    return Err(Error("Unknown permission option".into()));
                }
                self.db(move |s| s.remove("permission", id)).await?;
                self.0
                    .approvals
                    .lock()
                    .map_err(error)?
                    .remove(&id)
                    .ok_or_else(|| Error("Permission request is no longer active".into()))?
                    .send(option)
                    .map_err(|_| Error("Agent stopped waiting for this permission".into()))
            }
            Command::CancelRun(id) => {
                let active = self.0.active.lock().map_err(error)?;
                let cancel = active
                    .get(&id)
                    .ok_or_else(|| Error("Run is no longer active".into()))?;
                cancel.send(true).map_err(error)
            }
            Command::Attach { issue_id, source } => {
                let _: Issue = self.db(move |s| s.get("issue", issue_id)).await?;
                let id = Uuid::new_v4();
                let name = source
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| Error("Choose a file".into()))?
                    .to_owned();
                let path = self.0.root.join("attachments").join(id.to_string());
                let copy_path = path.clone();
                tokio::task::spawn_blocking(move || std::fs::copy(source, copy_path))
                    .await
                    .map_err(error)??;
                let attachment = Attachment {
                    id,
                    issue_id,
                    name,
                    path,
                };
                self.db(move |s| s.put("attachment", id, &attachment)).await
            }
            Command::SaveSchedule(schedule) => {
                let _guard = self.0.schedule_gate.lock().await;
                self.db(move |s| s.apply(Command::SaveSchedule(schedule)))
                    .await
            }
            Command::Backup(destination) => {
                let engine = self.clone();
                self.db(move |s| {
                    s.backup(&destination)?;
                    let bundle = destination.with_extension("attachments");
                    if let Err(e) = copy_tree(&engine.0.root.join("attachments"), &bundle) {
                        return Err(Error(format!(
                            "Database backed up, but attachments failed: {e}"
                        )));
                    }
                    Ok(())
                })
                .await
            }
            command => self.db(move |s| s.apply(command)).await,
        }
    }
    async fn start(
        &self,
        issue_id: Uuid,
        agent_id: Uuid,
        prompt: String,
        resource_id: Option<Uuid>,
        resume: Option<(String, Run)>,
        interactive: bool,
    ) -> Result<Uuid> {
        let _gate = self.0.gate.lock().await;
        if self.0.shutting_down.load(Ordering::SeqCst) {
            return Err(Error("Wise is shutting down".into()));
        }
        let snapshot = self.snapshot().await?;
        if self.0.active.lock().map_err(error)?.len() >= snapshot.settings.max_parallel_runs {
            return Err(Error(
                "Parallel run limit reached; wait or cancel a run".into(),
            ));
        }
        if snapshot
            .runs
            .iter()
            .any(|r| r.issue_id == issue_id && !r.state.terminal())
        {
            return Err(Error("This issue already has an active run".into()));
        }
        let issue = snapshot
            .issues
            .iter()
            .find(|i| i.id == issue_id)
            .cloned()
            .ok_or_else(|| Error("Issue not found".into()))?;
        let agent = snapshot
            .agents
            .iter()
            .find(|a| a.id == agent_id)
            .cloned()
            .ok_or_else(|| Error("Agent not found".into()))?;
        let project = snapshot
            .projects
            .iter()
            .find(|p| p.id == issue.project_id)
            .cloned()
            .ok_or_else(|| Error("Project not found".into()))?;
        // A resumed run keeps the place it already has; a new one resolves the choice now.
        let place = match resume {
            Some(_) => None,
            None => Some(place::resolve(&project, resource_id, &self.0.root)?),
        };
        // Two runs must not edit the same plain folder at once; that includes a task's extra
        // folders, when the run is one that opens them.
        let mut direct: Vec<PathBuf> = match (&place, &resume) {
            (Some(place::Place::InPlace(path)), _) => vec![path.clone()],
            (_, Some((_, old))) if old.in_place => vec![old.worktree.clone()],
            _ => vec![],
        };
        if interactive && resume.is_none() {
            direct.extend(
                place::resolve_extras(&project, &issue.resource_ids, resource_id, &self.0.root)?
                    .into_iter()
                    .filter_map(|e| match e.place {
                        place::Place::InPlace(path) => Some(path),
                        _ => None,
                    }),
            );
        }
        if let Some(path) = direct.iter().find(|path| {
            snapshot.runs.iter().any(|r| {
                !r.state.terminal()
                    && ((r.in_place && &r.worktree == *path)
                        || r.extras.iter().any(|e| e.in_place && &e.root == *path))
            })
        }) {
            return Err(Error(format!(
                "Another run is already editing that folder directly ({}); wait for it or cancel it",
                path.display()
            )));
        }
        let mut prompt = if interactive {
            // The agent is working the issue, so it always gets the whole issue; a typed run
            // prompt is added to it.
            let task = format!("{}\n\n{}", issue.title, issue.description);
            match prompt.trim() {
                "" => task,
                extra => format!("{task}\n\nAdditional instructions for this run:\n{extra}"),
            }
        } else if prompt.trim().is_empty() {
            format!("{}\n\n{}", issue.title, issue.description)
        } else {
            prompt
        };
        // A resumed session already has them; only a fresh run is given the standing text.
        if resume.is_none() && !agent.prompt.trim().is_empty() {
            prompt = format!("{}\n\n{prompt}", agent.prompt.trim());
        }
        if resume.is_none() && !agent.service_skills.is_empty() {
            prompt.push_str(&format!(
                "\n\nUse these installed skills where they apply: {}.",
                agent.service_skills.join(", ")
            ));
        }
        for skill in snapshot
            .skills
            .iter()
            .filter(|s| agent.skill_ids.contains(&s.id))
        {
            prompt.push_str(&format!(
                "\n\nSkill: {}\n{}",
                skill.name, skill.instructions
            ));
        }
        if resume.is_none() {
            prompt.push_str(&resources_note(&project, resource_id));
        }
        let id = Uuid::new_v4();
        let (session, worktree, base, workdir, in_place) = match (&resume, &place) {
            (Some((session, old)), _) => (
                Some(session.clone()),
                old.worktree.clone(),
                old.base_commit.clone(),
                old.workdir.clone(),
                old.in_place,
            ),
            (None, Some(place::Place::InPlace(path))) => {
                (None, path.clone(), String::new(), None, true)
            }
            (None, Some(place::Place::Isolated { inside, .. })) => {
                let tree = self.0.root.join("worktrees").join(id.to_string());
                let workdir = (!inside.as_os_str().is_empty()).then(|| tree.join(inside));
                (None, tree, String::new(), workdir, false)
            }
            (None, _) => (
                None,
                self.0.root.join("workspaces").join(id.to_string()),
                String::new(),
                None,
                false,
            ),
        };
        let run = Run {
            id,
            issue_id,
            agent_id,
            provider: agent.provider,
            state: RunState::Queued,
            prompt,
            worktree,
            base_commit: base,
            resource_id,
            workdir,
            in_place,
            extras: vec![],
            started_at: Utc::now(),
            finished_at: None,
            session_id: session,
            error: None,
            input_tokens: 0,
            output_tokens: 0,
        };
        let saved = run.clone();
        self.db(move |s| s.start_run(&saved)).await?;
        let (cancel, rx) = watch::channel(false);
        self.0.active.lock().map_err(error)?.insert(id, cancel);
        let engine = self.clone();
        if interactive {
            self.watch_terminal(id, rx);
            return Ok(id);
        }
        self.0.runtime.spawn(async move {
            engine.supervise(run, agent, place, rx).await;
            if let Ok(mut active) = engine.0.active.lock() {
                active.remove(&id);
            }
        });
        Ok(id)
    }
    async fn supervise(
        &self,
        mut run: Run,
        agent: Agent,
        place: Option<place::Place>,
        mut cancel: watch::Receiver<bool>,
    ) {
        let result = self.perform(&mut run, &agent, place, &mut cancel).await;
        let _ = std::fs::remove_file(self.0.root.join("mcp").join(format!("{}.json", run.id)));
        run.finished_at = Some(Utc::now());
        match result {
            Ok(state) => run.state = state,
            Err(e) => {
                run.state = RunState::Failed;
                run.error = Some(provider::redact(&e.0));
            }
        }
        let message = format!(
            "Run {}: {:?}{}",
            &run.id.to_string()[..8],
            run.state,
            run.error
                .as_ref()
                .map(|s| format!(" — {s}"))
                .unwrap_or_default()
        );
        loop {
            let saved = run.clone();
            let message = message.clone();
            match self.db(move |s| s.complete_run(&saved, &message)).await {
                Ok(()) => {
                    if let Ok(mut health) = self.0.health.lock() {
                        health.remove(&run.id);
                    }
                    break;
                }
                Err(e) => {
                    eprintln!("Wise could not save terminal run state: {e}");
                    if let Ok(mut health) = self.0.health.lock() {
                        health.insert(
                            run.id,
                            format!("Unable to save run state: {e}. Retrying; do not quit Wise."),
                        );
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
            }
        }
        if let Ok(snapshot) = self.db(Store::snapshot).await
            && snapshot.settings.notifications
        {
            let _ = tokio::time::timeout(Duration::from_secs(3), notify(&message)).await;
        }
    }
    async fn persist(&self, run: &Run) -> Result<()> {
        let run = run.clone();
        self.db(move |s| s.put("run", run.id, &run)).await
    }
    async fn emit(&self, id: Uuid, kind: &str, text: &str) -> Result<()> {
        let kind = kind.to_owned();
        let text = provider::redact(text);
        self.db(move |s| s.event(id, &kind, &text)).await
    }
    async fn perform(
        &self,
        run: &mut Run,
        agent: &Agent,
        place: Option<place::Place>,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<RunState> {
        if *cancel.borrow() {
            return Ok(RunState::Cancelled);
        }
        if run.base_commit.is_empty() && !run.in_place {
            let tree = run.worktree.clone();
            let prepared = async {
                match place {
                    Some(place::Place::Isolated { top, .. }) => git::prepare(&top, &tree).await,
                    _ => git::scratch(&tree, None).await,
                }
            };
            run.base_commit = tokio::select! {biased;
                _ = cancel.changed() => return Ok(RunState::Cancelled),
                result = tokio::time::timeout(Duration::from_secs(60), prepared) => result.map_err(|_| Error("Preparing the working folder timed out; inspect the retained directory".into()))??
            };
        }

        run.state = RunState::Running;
        self.persist(run).await?;
        if *cancel.borrow() {
            return Ok(RunState::Cancelled);
        }
        if agent.provider == Provider::Fixture {
            for line in [
                "# Wise fixture run",
                "Preparing an isolated worktree…",
                "```rust\nfn main() { println!(\"Wise\"); }\n```",
                "Completed without contacting a provider.",
            ] {
                tokio::select! { biased; _=cancel.changed()=>return Ok(RunState::Cancelled), _=tokio::time::sleep(Duration::from_millis(150))=>{} }
                self.emit(run.id, "output", line).await?;
            }
            return Ok(RunState::Completed);
        }
        if agent.provider == Provider::Acp {
            return self.perform_acp(run, agent, cancel).await;
        }
        let extra = manage::mcp_launch_args(agent, &self.0.root.join("mcp"), run.id)
            .await
            .map_err(Error)?;
        let mut command =
            provider::invocation_in(agent, run.session_id.as_deref(), &extra, run.in_place)?;
        command.current_dir(run.workdir.as_ref().unwrap_or(&run.worktree));
        let mut child = command.spawn().map_err(|e| {
            Error(format!(
                "Cannot launch {}: {e}. Install and authenticate the CLI outside Wise.",
                agent.program()
            ))
        })?;
        let pid = child
            .id()
            .ok_or_else(|| Error("Missing process ID".into()))?;
        let mut guard = ProcessGuard::new(pid);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| Error("Missing agent stdin".into()))?;
        let prompt = run.prompt.clone();
        let mut writer = AbortOnDrop(tokio::spawn(async move {
            let mut stdin = stdin;
            stdin.write_all(prompt.as_bytes()).await?;
            stdin.shutdown().await
        }));
        let out = child
            .stdout
            .take()
            .ok_or_else(|| Error("Missing stdout".into()))?;
        let err = child
            .stderr
            .take()
            .ok_or_else(|| Error("Missing stderr".into()))?;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(bool, String)>(128);
        let stdout = AbortOnDrop(tokio::spawn(read_output(out, false, tx.clone())));
        let stderr = AbortOnDrop(tokio::spawn(read_output(err, true, tx.clone())));
        drop(tx);
        let mut failed = false;
        let mut cancelled = false;
        let mut output_open = true;
        let mut heartbeat = tokio::time::interval(Duration::from_millis(100));
        let status = loop {
            tokio::select! {
                biased;
                _=cancel.changed()=>{cancelled=true;guard.terminate();break child.wait().await?;},
                event=rx.recv(),if output_open=>match event {Some((is_err,line))=>{
                    if is_err {self.emit(run.id,"stderr",&line).await?;} else {
                        let parsed=provider::parse(&provider::redact(&line));
                        if let Some(session)=parsed.session {run.session_id=Some(session);}
                        run.input_tokens=run.input_tokens.max(parsed.input);run.output_tokens=run.output_tokens.max(parsed.output);failed|=parsed.failed;
                        self.emit(run.id,&parsed.kind,&parsed.text).await?;self.persist(run).await?;
                    }
                },None=>output_open=false},
                _=heartbeat.tick()=> {guard.observe();if let Some(status)=child.try_wait()? {break status;}}
            }
        };
        guard.terminate();
        // Bounded readers cannot hang forever on a detached descendant retaining a pipe.
        let drain = async {
            while let Some((is_err, line)) = rx.recv().await {
                if is_err {
                    self.emit(run.id, "stderr", &line).await?;
                } else {
                    let parsed = provider::parse(&provider::redact(&line));
                    if let Some(session) = parsed.session {
                        run.session_id = Some(session);
                    }
                    run.input_tokens = run.input_tokens.max(parsed.input);
                    run.output_tokens = run.output_tokens.max(parsed.output);
                    failed |= parsed.failed;
                    self.emit(run.id, &parsed.kind, &parsed.text).await?;
                }
            }
            Result::<()>::Ok(())
        };
        if let Ok(result) = tokio::time::timeout(Duration::from_secs(3), drain).await {
            result?;
        } else {
            self.emit(
                run.id,
                "warning",
                "Output drain timed out; transcript may be incomplete",
            )
            .await?;
            failed = true;
        }
        for mut reader in [stdout, stderr] {
            match tokio::time::timeout(Duration::from_secs(1), &mut reader.0).await {
                Ok(Ok(Ok(()))) => {}
                _ => {
                    failed = true;
                    self.emit(
                        run.id,
                        "warning",
                        "Output reader failed; transcript may be incomplete",
                    )
                    .await?;
                }
            }
        }
        match tokio::time::timeout(Duration::from_secs(1), &mut writer.0).await {
            Ok(Ok(Ok(()))) => {}
            _ => {
                if !cancelled {
                    failed = true;
                    self.emit(run.id, "warning", "Agent did not consume the full prompt")
                        .await?;
                }
            }
        }
        if cancelled {
            return Ok(RunState::Cancelled);
        }
        if !status.success() || failed {
            return Err(Error(format!(
                "Agent failed ({status}). Review the transcript for provider or permission errors."
            )));
        }
        Ok(RunState::Completed)
    }
    pub fn start_scheduler(&self) {
        let engine = self.clone();
        self.0.runtime.spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(5));
            loop {
                interval.tick().await;
                if engine.0.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                if let Err(e) = engine.tick_schedules().await {
                    let _ = engine
                        .db(move |s| s.notice(format!("Scheduler: {e}")))
                        .await;
                }
                // Printed, not noticed: a failure every few seconds would flood the Inbox.
                if let Err(e) = engine.tick_reminders().await {
                    eprintln!("Wise could not check reminders: {e}");
                }
                if let Err(e) = engine.tick_boards().await {
                    let _ = engine
                        .db(move |s| s.notice(format!("Board sync scheduler: {e}")))
                        .await;
                }
            }
        });
    }
    async fn tick_reminders(&self) -> Result<()> {
        let fired = self.db(|s| s.fire_reminders(Utc::now())).await?;
        if !fired.is_empty() && self.snapshot().await?.settings.notifications {
            for message in fired {
                let _ = tokio::time::timeout(Duration::from_secs(3), notify(&message)).await;
            }
        }
        Ok(())
    }
    pub async fn tick_schedules(&self) -> Result<()> {
        let _guard = self.0.schedule_gate.lock().await;
        let now = Utc::now();
        let snapshot = self.snapshot().await?;
        for mut schedule in snapshot.schedules {
            let old = schedule.next_at;
            let old_missed = schedule.missed;
            let due = schedule.tick(now);
            if schedule.next_at == old {
                continue;
            }
            let saved = schedule.clone();
            self.db(move |s| s.put("schedule", saved.id, &saved))
                .await?;
            if schedule.missed > old_missed {
                let n = schedule.missed - old_missed;
                self.db(move |s| {
                    s.notice(format!(
                        "Skipped {n} missed schedule occurrence(s); next run remains in the future."
                    ))
                })
                .await?;
            }
            if due
                && let Err(e) = self
                    .start(
                        schedule.issue_id,
                        schedule.agent_id,
                        String::new(),
                        schedule.resource_id,
                        None,
                        false,
                    )
                    .await
            {
                self.db(move |s| s.notice(format!("Scheduled run was not started: {e}")))
                    .await?;
            }
        }
        Ok(())
    }
    /// Prepares an agent run whose process the desktop starts in a terminal: the same place,
    /// prompt, MCP selection and run record as a background run, plus the issue's attached files.
    /// The caller must call `finish_terminal` when the terminal's process ends.
    pub async fn start_terminal(
        &self,
        issue_id: Uuid,
        agent_id: Uuid,
        prompt: String,
        resource_id: Option<Uuid>,
    ) -> Result<(Uuid, workflow::Launch)> {
        let id = self
            .start(issue_id, agent_id, prompt, resource_id, None, true)
            .await?;
        match self.prepare_terminal(id, resource_id).await {
            Ok(launch) => Ok((id, launch)),
            Err(e) => {
                let _ = self
                    .finish_terminal(id, RunState::Failed, Some(e.0.clone()))
                    .await;
                Err(e)
            }
        }
    }
    async fn prepare_terminal(
        &self,
        id: Uuid,
        resource_id: Option<Uuid>,
    ) -> Result<workflow::Launch> {
        let snapshot = self.snapshot().await?;
        let mut run: Run = self.db(move |s| s.get("run", id)).await?;
        let agent = snapshot
            .agents
            .iter()
            .find(|a| a.id == run.agent_id)
            .cloned()
            .ok_or_else(|| Error("Agent not found".into()))?;
        if !matches!(agent.provider, Provider::Codex | Provider::Claude) {
            return Err(Error(
                "Only Codex and Claude Code agents can open in a terminal".into(),
            ));
        }
        let project = snapshot
            .issues
            .iter()
            .find(|i| i.id == run.issue_id)
            .and_then(|i| snapshot.projects.iter().find(|p| p.id == i.project_id))
            .cloned()
            .ok_or_else(|| Error("Project not found".into()))?;
        if !run.in_place {
            let tree = run.worktree.clone();
            let place = place::resolve(&project, resource_id, &self.0.root)?;
            let prepared = async {
                match place {
                    place::Place::Isolated { top, .. } => git::prepare(&top, &tree).await,
                    _ => git::scratch(&tree, None).await,
                }
            };
            run.base_commit = tokio::time::timeout(Duration::from_secs(60), prepared)
                .await
                .map_err(|_| {
                    Error(
                        "Preparing the working folder timed out; inspect the retained directory"
                            .into(),
                    )
                })??;
        }
        // The task's other folders: an isolated copy of each Git one, the plain ones as they are.
        if run.extras.is_empty() {
            let chosen = snapshot
                .issues
                .iter()
                .find(|i| i.id == run.issue_id)
                .map(|i| i.resource_ids.clone())
                .unwrap_or_default();
            let places = place::resolve_extras(&project, &chosen, resource_id, &self.0.root)?;
            run.extras = place::prepare_extras(
                &places,
                &self.0.root.join("worktrees").join(format!("{id}-extra")),
                None,
            )
            .await?;
            let main_title = project
                .resources
                .iter()
                .find(|r| Some(r.id) == resource_id)
                .map(|r| r.title.clone())
                .unwrap_or_default();
            run.prompt
                .push_str(&place::extras_note(&main_title, &run.extras));
        }
        // Wise-owned copies of the attached files, so the agent never touches the originals.
        let brief = self.0.root.join("briefs").join(id.to_string());
        std::fs::create_dir_all(&brief)?;
        let mut copied = vec![];
        for file in snapshot
            .attachments
            .iter()
            .filter(|a| a.issue_id == run.issue_id)
        {
            let name = std::path::Path::new(&file.name)
                .file_name()
                .map_or_else(|| file.id.to_string(), |n| n.to_string_lossy().into_owned());
            let mut target = brief.join(&name);
            if target.exists() {
                target = brief.join(format!("{}-{name}", file.id));
            }
            std::fs::copy(&file.path, &target)?;
            copied.push(target);
        }
        if !copied.is_empty() {
            run.prompt
                .push_str("\n\nFiles attached to this issue (read-only copies):\n");
            for path in &copied {
                run.prompt.push_str(&format!("- {}\n", path.display()));
            }
        }
        if run.prompt.len() > terminal::MAX_PROMPT_BYTES {
            let file = brief.join("task.md");
            std::fs::write(&file, &run.prompt)?;
            run.prompt = format!("Read the full task in {} and carry it out.", file.display());
        }
        let mcp = manage::mcp_launch_args(&agent, &self.0.root.join("mcp"), id)
            .await
            .map_err(Error)?;
        let launch = terminal::launch(
            &agent,
            &run.prompt,
            run.workdir.as_ref().unwrap_or(&run.worktree),
            &mcp,
            &std::iter::once(brief.clone())
                .chain(run.extras.iter().map(|e| e.path.clone()))
                .collect::<Vec<_>>(),
            // Claude Code can be given its session id up front, so the chat can be reopened.
            (agent.provider == Provider::Claude)
                .then(|| id.to_string())
                .as_deref(),
        )?;
        if agent.provider == Provider::Claude {
            run.session_id = Some(id.to_string());
        }
        run.state = RunState::Running;
        self.persist(&run).await?;
        Ok(launch)
    }
    /// The user's terminal does the work; only a Quit (cancel) has to end the run from here.
    fn watch_terminal(&self, id: Uuid, mut rx: watch::Receiver<bool>) {
        let engine = self.clone();
        self.0.runtime.spawn(async move {
            if rx.changed().await.is_ok() {
                let _ = engine
                    .finish_terminal(id, RunState::Interrupted, None)
                    .await;
            }
        });
    }
    /// Opens a finished agent run's chat again in the same folder, as the same run record.
    pub async fn reopen_terminal(&self, run_id: Uuid) -> Result<workflow::Launch> {
        let _gate = self.0.gate.lock().await;
        if self.0.shutting_down.load(Ordering::SeqCst) {
            return Err(Error("Wise is shutting down".into()));
        }
        let snapshot = self.snapshot().await?;
        let mut run: Run = self.db(move |s| s.get("run", run_id)).await?;
        if !run.state.terminal() {
            return Err(Error("This run is still active".into()));
        }
        if snapshot
            .runs
            .iter()
            .any(|r| r.issue_id == run.issue_id && !r.state.terminal())
        {
            return Err(Error("This issue already has an active run".into()));
        }
        if self.0.active.lock().map_err(error)?.len() >= snapshot.settings.max_parallel_runs {
            return Err(Error(
                "Parallel run limit reached; wait or cancel a run".into(),
            ));
        }
        let cwd = run.workdir.clone().unwrap_or_else(|| run.worktree.clone());
        if !cwd.is_dir() {
            return Err(Error(format!(
                "The run's folder is gone, so its chat cannot be reopened: {}",
                cwd.display()
            )));
        }
        let held = |path: &Path| {
            snapshot.runs.iter().any(|r| {
                r.id != run.id
                    && !r.state.terminal()
                    && ((r.in_place && r.worktree == path)
                        || r.extras.iter().any(|e| e.in_place && e.root == path))
            })
        };
        if (run.in_place && held(&run.worktree))
            || run.extras.iter().any(|e| e.in_place && held(&e.root))
        {
            return Err(Error(
                "Another run is already editing that folder directly; wait for it or cancel it"
                    .into(),
            ));
        }
        let agent = snapshot
            .agents
            .iter()
            .find(|a| a.id == run.agent_id)
            .cloned()
            .ok_or_else(|| Error("This run's agent no longer exists".into()))?;
        if agent.provider != run.provider {
            return Err(Error("The agent's provider changed since this run".into()));
        }
        let mcp = manage::mcp_launch_args(&agent, &self.0.root.join("mcp"), run_id)
            .await
            .map_err(Error)?;
        let brief = self.0.root.join("briefs").join(run_id.to_string());
        // The attachments folder and the task's other folders, as the first launch gave them.
        let dirs: Vec<std::path::PathBuf> = brief
            .is_dir()
            .then_some(brief)
            .into_iter()
            .chain(
                run.extras
                    .iter()
                    .map(|e| e.path.clone())
                    .filter(|p| p.is_dir()),
            )
            .collect();
        let mut session = run.session_id.clone();
        if session.is_none() && agent.provider == Provider::Codex {
            // Terminal Codex runs do not know their session id; find the one started in this
            // run's own folder.
            let home = std::env::var_os("CODEX_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".codex"))
                });
            let folder = cwd.clone();
            session = tokio::task::spawn_blocking(move || {
                home.and_then(|h| terminal::codex_session_in(&h, &folder))
            })
            .await
            .map_err(error)?;
            if session.is_none() {
                return Err(Error("No Codex chat was recorded for this run.".into()));
            }
        }
        let launch = terminal::resume(&agent, session.as_deref(), &cwd, &mcp, &dirs)?;
        run.session_id = session;
        run.state = RunState::Running;
        run.finished_at = None;
        run.error = None;
        let saved = run.clone();
        self.db(move |s| s.start_run(&saved)).await?;
        let (cancel, rx) = watch::channel(false);
        self.0.active.lock().map_err(error)?.insert(run_id, cancel);
        self.watch_terminal(run_id, rx);
        Ok(launch)
    }
    /// Ends a terminal run (idempotent: only the first call for a run acts).
    pub async fn finish_terminal(
        &self,
        id: Uuid,
        state: RunState,
        error_text: Option<String>,
    ) -> Result<()> {
        if self.0.active.lock().map_err(error)?.remove(&id).is_none() {
            return Ok(());
        }
        let _ = std::fs::remove_file(self.0.root.join("mcp").join(format!("{id}.json")));
        let mut run: Run = self.db(move |s| s.get("run", id)).await?;
        run.state = state;
        run.finished_at = Some(Utc::now());
        run.error = error_text.map(|e| provider::redact(&e));
        let message = format!("Terminal run {}: {:?}", &id.to_string()[..8], run.state);
        self.db(move |s| s.complete_run(&run, &message)).await
    }
    pub async fn shutdown(&self) -> Result<()> {
        self.0.shutting_down.store(true, Ordering::SeqCst);
        let _gate = self.0.gate.lock().await;
        for cancel in self.0.active.lock().map_err(error)?.values() {
            let _ = cancel.send(true);
        }
        for _ in 0..200 {
            if self.0.active.lock().map_err(error)?.is_empty() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(Error(
            "Waiting for owned runs to stop. Keep Wise open and try Quit again.".into(),
        ))
    }
}
/// What the agent is told about the project's other resources: links, documents, remote
/// repositories and folders it is not working in. It can read about them but is not given access.
fn resources_note(project: &Project, working_in: Option<Uuid>) -> String {
    let others: Vec<String> = project
        .resources
        .iter()
        .filter(|r| Some(r.id) != working_in)
        .map(|r| format!("- {} ({}): {}", r.title, r.kind.label(), r.location))
        .collect();
    if others.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nOther resources of this project, for context:\n{}",
            others.join("\n")
        )
    }
}
async fn read_output(
    reader: impl tokio::io::AsyncRead + Unpin,
    is_err: bool,
    tx: tokio::sync::mpsc::Sender<(bool, String)>,
) -> std::io::Result<()> {
    // Limit a single event to 1 MiB, including malformed output with no newline.
    let mut reader = BufReader::new(reader);
    let mut buffer = Vec::new();
    loop {
        use tokio::io::AsyncReadExt;
        buffer.clear();
        let mut limited = (&mut reader).take(1024 * 1024);
        match limited.read_until(b'\n', &mut buffer).await {
            Ok(0) => break,
            Err(e) => return Err(e),
            Ok(_) => {
                let text = String::from_utf8_lossy(&buffer).trim_end().to_owned();
                if tx.send((is_err, text)).await.is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}
struct ProcessGuard {
    pid: u32,
    terminated: bool,
    #[cfg(target_os = "linux")]
    descendants: HashMap<i32, u64>,
}
impl ProcessGuard {
    fn new(pid: u32) -> Self {
        Self {
            pid,
            terminated: false,
            #[cfg(target_os = "linux")]
            descendants: HashMap::new(),
        }
    }
    fn observe(&mut self) {
        #[cfg(target_os = "linux")]
        {
            let mut processes = Vec::new();
            if let Ok(entries) = std::fs::read_dir("/proc") {
                for entry in entries.flatten() {
                    if let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>()
                        && let Some((ppid, start)) = proc_identity(pid)
                    {
                        processes.push((pid, ppid, start));
                    }
                }
            }
            for _ in 0..16 {
                let mut added = false;
                for &(pid, ppid, start) in &processes {
                    if (ppid == self.pid as i32 || self.descendants.contains_key(&ppid))
                        && !self.descendants.contains_key(&pid)
                    {
                        self.descendants.insert(pid, start);
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }
        }
    }
    fn terminate(&mut self) {
        if self.terminated {
            return;
        }
        self.terminated = true;
        self.observe();
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
        #[cfg(target_os = "linux")]
        for (&pid, &identity) in &self.descendants {
            if proc_identity(pid).is_some_and(|(_, start)| start == identity) {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &self.pid.to_string(), "/T", "/F"])
                .status();
        }
    }
}
impl Drop for ProcessGuard {
    fn drop(&mut self) {
        self.terminate();
    }
}
#[cfg(target_os = "linux")]
fn proc_identity(pid: i32) -> Option<(i32, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some((fields.get(1)?.parse().ok()?, fields.get(19)?.parse().ok()?))
}
fn copy_tree(source: &Path, destination: &Path) -> Result<()> {
    std::fs::create_dir(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            std::fs::copy(entry.path(), destination.join(entry.file_name()))?;
        }
    }
    Ok(())
}

async fn notify(message: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = tokio::process::Command::new("notify-send")
            .args(["--app-name=Wise", "Wise", message])
            .kill_on_drop(true)
            .status()
            .await;
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = message;
    }
}

struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);
impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
