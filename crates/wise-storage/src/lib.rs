//! SQLite persistence. The caller serializes access on a worker, never the UI thread.
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

use std::path::{Path, PathBuf};
use uuid::Uuid;
use wise_domain::*;

/// Adds a folder resource unless one already points there; returns its id. A taken title gets a number.
fn add_folder(project: &mut Project, title: &str, location: &str) -> Uuid {
    if let Some(r) = project
        .resources
        .iter()
        .find(|r| r.kind == ResourceKind::Folder && r.location == location)
    {
        return r.id;
    }
    let mut unique = title.to_owned();
    let mut n = 2;
    while project
        .resources
        .iter()
        .any(|r| r.title.eq_ignore_ascii_case(&unique))
    {
        unique = format!("{title} {n}");
        n += 1;
    }
    let id = Uuid::new_v4();
    project.resources.push(Resource {
        id,
        title: unique,
        kind: ResourceKind::Folder,
        location: location.to_owned(),
    });
    id
}
fn db_error(e: impl std::fmt::Display) -> Error {
    Error(e.to_string())
}
pub struct Store {
    conn: Connection,
    path: PathBuf,
}
impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path).map_err(db_error)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(db_error)?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS schema_migrations(version INTEGER PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS records(kind TEXT NOT NULL, id TEXT NOT NULL, data TEXT NOT NULL CHECK(json_valid(data)), PRIMARY KEY(kind,id));
            CREATE TABLE IF NOT EXISTS events(sequence INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL, at TEXT NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS events_run ON events(run_id,sequence);
            INSERT OR IGNORE INTO schema_migrations VALUES(1);").map_err(db_error)?;
        let store = Self {
            conn,
            path: path.to_owned(),
        };
        store.move_repositories_into_resources()?;
        Ok(store)
    }
    /// Older versions kept one repository per project outside its resources. Move it in once, and
    /// keep each of that project's schedules working in it.
    fn move_repositories_into_resources(&self) -> Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        for mut project in self.list::<Project>("project")? {
            let Some(path) = project.repository.take() else {
                continue;
            };
            let id = add_folder(&mut project, "Repository", &path.display().to_string());
            self.put("project", project.id, &project)?;
            let issues: Vec<Uuid> = self
                .list::<Issue>("issue")?
                .into_iter()
                .filter(|i| i.project_id == project.id)
                .map(|i| i.id)
                .collect();
            for mut schedule in self.list::<Schedule>("schedule")? {
                if schedule.resource_id.is_none() && issues.contains(&schedule.issue_id) {
                    schedule.resource_id = Some(id);
                    self.put("schedule", schedule.id, &schedule)?;
                }
            }
        }
        tx.commit().map_err(db_error)
    }
    pub fn put<T: serde::Serialize>(&self, kind: &str, id: Uuid, value: &T) -> Result<()> {
        let data = serde_json::to_string(value).map_err(db_error)?;
        self.conn.execute("INSERT INTO records(kind,id,data) VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data", params![kind, id.to_string(), data]).map_err(db_error)?;
        Ok(())
    }
    pub fn get<T: serde::de::DeserializeOwned>(&self, kind: &str, id: Uuid) -> Result<T> {
        let data: Option<String> = self
            .conn
            .query_row(
                "SELECT data FROM records WHERE kind=?1 AND id=?2",
                params![kind, id.to_string()],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        serde_json::from_str(&data.ok_or_else(|| Error(format!("{kind} no longer exists")))?)
            .map_err(db_error)
    }
    pub fn list<T: serde::de::DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>> {
        let mut stmt = self
            .conn
            .prepare("SELECT data FROM records WHERE kind=?1 ORDER BY rowid")
            .map_err(db_error)?;
        let rows = stmt
            .query_map([kind], |r| r.get::<_, String>(0))
            .map_err(db_error)?;
        rows.map(|r| serde_json::from_str(&r.map_err(db_error)?).map_err(db_error))
            .collect()
    }
    pub fn remove(&self, kind: &str, id: Uuid) -> Result<()> {
        self.conn
            .execute(
                "DELETE FROM records WHERE kind=?1 AND id=?2",
                params![kind, id.to_string()],
            )
            .map_err(db_error)?;
        Ok(())
    }
    /// Projects in the user's order; those never arranged keep creation order after the others.
    fn ordered_projects(&self, settings: &Settings) -> Result<Vec<Project>> {
        let mut projects = self.list::<Project>("project")?;
        projects.sort_by_key(|p| {
            settings
                .project_order
                .iter()
                .position(|id| *id == p.id)
                .unwrap_or(usize::MAX)
        });
        Ok(projects)
    }
    pub fn snapshot(&self) -> Result<Snapshot> {
        let settings: Settings = self.get("settings", Uuid::nil()).unwrap_or_default();
        Ok(Snapshot {
            projects: self.ordered_projects(&settings)?,
            issues: self.list("issue")?,
            agents: self.list("agent")?,
            runs: self.list("run")?,
            comments: self.list("comment")?,
            skills: self.list("skill")?,
            schedules: self.list("schedule")?,
            notices: self.list("notice")?,
            attachments: self.list("attachment")?,
            settings,
            permissions: self.list("permission")?,
            workflows: self.list("workflow")?,
            workflow_runs: self.list("workflow_run")?,
            boards: self.list("board")?,
        })
    }
    /// A new Backlog issue at the end of its lane, numbered after the existing ones.
    fn new_issue(
        &self,
        project_id: Uuid,
        title: &str,
        description: String,
        external: Option<ExternalRef>,
    ) -> Result<Issue> {
        let _: Project = self.get("project", project_id)?;
        nonempty(title, "Issue title")?;
        let issues = self.list::<Issue>("issue")?;
        let number = issues.iter().map(|i| i.number).max().unwrap_or(0) + 1;
        let position = issues
            .iter()
            .filter(|i| i.status == Status::Backlog)
            .map(|i| i.position)
            .fold(0.0, f64::max)
            + 1.0;
        Ok(Issue {
            id: Uuid::new_v4(),
            project_id,
            number,
            position,
            title: title.trim().into(),
            description,
            status: Status::Backlog,
            labels: vec![],
            agent_id: None,
            due_at: None,
            remind_at: None,
            created_at: Utc::now(),
            external,
            parent_id: None,
            resource_ids: vec![],
            scheduled: false,
        })
    }
    /// Imports the user's remote tasks. New ones go to the end of the target project's Backlog; an
    /// existing one has only its title and description replaced, and only when the remote text
    /// changed since the last import, so local edits stand until then. Status, labels, order and
    /// agent are never touched and nothing is deleted. A subtask is also linked to its parent
    /// issue when that parent was imported. All or nothing.
    pub fn apply_sync(&self, connection_id: Uuid, tasks: &[RemoteTask]) -> Result<SyncCounts> {
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        let connection: BoardConnection = self.get("board", connection_id)?;
        let mut counts = SyncCounts::default();
        for task in tasks {
            let hash = task.hash();
            let external = ExternalRef {
                source: connection.kind,
                id: task.id.clone(),
                url: task.url.clone(),
                remote_hash: hash.clone(),
                parent: task.parent.clone(),
            };
            let existing = self.list::<Issue>("issue")?.into_iter().find(|i| {
                i.external
                    .as_ref()
                    .is_some_and(|e| e.source == connection.kind && e.id == task.id)
            });
            match existing {
                None => {
                    let issue = self.new_issue(
                        connection.project_id,
                        &task.title,
                        task.description.clone(),
                        Some(external),
                    )?;
                    self.put("issue", issue.id, &issue)?;
                    counts.created += 1;
                }
                Some(mut issue)
                    if issue
                        .external
                        .as_ref()
                        .is_none_or(|e| e.remote_hash != hash) =>
                {
                    nonempty(&task.title, "Issue title")?;
                    issue.title = task.title.trim().into();
                    issue.description = task.description.clone();
                    issue.external = Some(external);
                    self.put("issue", issue.id, &issue)?;
                    counts.updated += 1;
                }
                Some(_) => counts.unchanged += 1,
            }
        }
        // Second pass, so a subtask is linked whether its parent came before it, after it, or in an
        // earlier sync. A parent that is not among the user's own tasks is never imported; its
        // subtask stays unlinked and only remembers the board's id of it.
        let issues = self.list::<Issue>("issue")?;
        let local = |remote: &str| {
            issues
                .iter()
                .find(|i| {
                    i.external
                        .as_ref()
                        .is_some_and(|e| e.source == connection.kind && e.id == remote)
                })
                .map(|i| i.id)
        };
        let mut parents: std::collections::HashMap<Uuid, Option<Uuid>> =
            issues.iter().map(|i| (i.id, i.parent_id)).collect();
        for task in tasks {
            let Some(id) = local(&task.id) else { continue };
            let mut issue: Issue = self.get("issue", id)?;
            let mut want = task.parent.as_deref().and_then(local).filter(|p| *p != id);
            // Never close a loop, whatever the board sends.
            let mut up = want;
            for _ in 0..=parents.len() {
                match up {
                    Some(x) if x == id => {
                        want = None;
                        break;
                    }
                    Some(x) => up = parents.get(&x).copied().flatten(),
                    None => break,
                }
            }
            let mut changed = issue.parent_id != want;
            issue.parent_id = want;
            parents.insert(id, want);
            if let Some(external) = issue.external.as_mut()
                && external.parent != task.parent
            {
                external.parent = task.parent.clone();
                changed = true;
            }
            if changed {
                self.put("issue", id, &issue)?;
            }
        }
        tx.commit().map_err(db_error)?;
        Ok(counts)
    }
    /// Remembers how the last sync went and, for a scheduled connection, when the next is due.
    pub fn record_sync(&self, connection_id: Uuid, outcome: SyncOutcome) -> Result<()> {
        let mut connection: BoardConnection = self.get("board", connection_id)?;
        connection.last = Some(outcome);
        self.put("board", connection.id, &connection)
    }
    pub fn event(&self, run_id: Uuid, kind: &str, text: &str) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO events(run_id,at,kind,text) VALUES(?1,?2,?3,?4)",
                params![run_id.to_string(), Utc::now().to_rfc3339(), kind, text],
            )
            .map_err(db_error)?;
        Ok(())
    }
    pub fn events(&self, run_id: Uuid, before: Option<u64>, limit: u32) -> Result<Vec<RunEvent>> {
        let mut stmt = self.conn.prepare("SELECT sequence,at,kind,text FROM events WHERE run_id=?1 AND sequence < ?2 ORDER BY sequence DESC LIMIT ?3").map_err(db_error)?;
        let rows = stmt
            .query_map(
                params![
                    run_id.to_string(),
                    before.unwrap_or(i64::MAX as u64).min(i64::MAX as u64) as i64,
                    limit.min(1000)
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .map_err(db_error)?;
        let mut events = Vec::new();
        for row in rows {
            let (sequence, at, kind, text) = row.map_err(db_error)?;
            events.push(RunEvent {
                run_id,
                sequence,
                at: at.parse().map_err(db_error)?,
                kind,
                text,
            });
        }
        events.reverse();
        Ok(events)
    }
    pub fn notice(&self, text: impl Into<String>) -> Result<()> {
        self.notice_about(None, text)
    }
    fn notice_about(&self, issue_id: Option<Uuid>, text: impl Into<String>) -> Result<()> {
        let n = Notice {
            issue_id,
            id: Uuid::new_v4(),
            text: text.into(),
            read: false,
            at: Utc::now(),
        };
        self.put("notice", n.id, &n)
    }
    /// Fires every reminder that has come due, once: each is cleared in the same transaction
    /// that writes its notice. A finished task is cleared silently. Returns the notice texts.
    pub fn fire_reminders(&self, now: DateTime<Utc>) -> Result<Vec<String>> {
        let due: Vec<Issue> = self
            .list::<Issue>("issue")?
            .into_iter()
            .filter(|i| i.remind_at.is_some_and(|at| at <= now))
            .collect();
        if due.is_empty() {
            return Ok(vec![]);
        }
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        let mut fired = vec![];
        for mut issue in due {
            issue.remind_at = None;
            self.put("issue", issue.id, &issue)?;
            if issue.status != Status::Done {
                let text = format!("Reminder: WISE-{} {}", issue.number, issue.title);
                self.notice_about(Some(issue.id), text.clone())?;
                fired.push(text);
            }
        }
        tx.commit().map_err(db_error)?;
        Ok(fired)
    }
    pub fn recover(&self) -> Result<usize> {
        let mut count = 0;
        for permission in self.list::<PermissionRequest>("permission")? {
            self.remove("permission", permission.id)?;
        }
        for mut run in self.list::<Run>("run")? {
            if !run.state.terminal() {
                run.state = RunState::Interrupted;
                run.finished_at = Some(Utc::now());
                run.error = Some("Wise stopped before this run finished. Inspect the retained worktree before retrying.".into());
                self.finish_run(&run)?;
                self.event(
                    run.id,
                    "interrupted",
                    run.error.as_deref().unwrap_or_default(),
                )?;
                count += 1;
            }
        }
        if count > 0 {
            self.notice(format!(
                "{count} unfinished run(s) interrupted. Worktrees were retained; no work was rerun."
            ))?;
        }
        let mut workflows = 0;
        for mut run in self.list::<WorkflowRun>("workflow_run")? {
            if !run.state.terminal() {
                run.interrupt();
                self.put("workflow_run", run.id, &run)?;
                workflows += 1;
            }
        }
        if workflows > 0 {
            self.notice(format!(
                "{workflows} unfinished workflow(s) interrupted. Their worktrees were kept; nothing was rerun."
            ))?;
        }
        Ok(count + workflows)
    }
    pub fn start_run(&self, run: &Run) -> Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        let mut issue: Issue = self.get("issue", run.issue_id)?;
        issue.status = Status::Running;
        issue.agent_id = Some(run.agent_id);
        self.put("run", run.id, run)?;
        self.put("issue", issue.id, &issue)?;
        tx.commit().map_err(db_error)
    }
    pub fn complete_run(&self, run: &Run, message: &str) -> Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        self.put("run", run.id, run)?;
        let mut issue: Issue = self.get("issue", run.issue_id)?;
        issue.status = Status::Review;
        self.put("issue", issue.id, &issue)?;
        self.event(run.id, "status", message)?;
        self.notice(message)?;
        tx.commit().map_err(db_error)
    }
    pub fn finish_run(&self, run: &Run) -> Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        self.put("run", run.id, run)?;
        let mut issue: Issue = self.get("issue", run.issue_id)?;
        issue.status = Status::Review;
        self.put("issue", issue.id, &issue)?;
        tx.commit().map_err(db_error)
    }
    pub fn apply(&self, command: Command) -> Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(db_error)?;
        match command {
            Command::CreateProject {
                name,
                description,
                color,
            } => {
                nonempty(&name, "Project title")?;
                let existing = self.list::<Project>("project")?.len();
                let project = Project {
                    id: Uuid::new_v4(),
                    name: name.trim().into(),
                    description: description.trim().into(),
                    color: if color.is_empty() {
                        PROJECT_COLORS[existing % PROJECT_COLORS.len()].into()
                    } else {
                        valid_color(&color)?
                    },
                    repository: None,
                    resources: vec![],
                    created_at: Utc::now(),
                };
                self.put("project", project.id, &project)?;
            }
            Command::UpdateProject {
                project_id,
                name,
                description,
            } => {
                nonempty(&name, "Project title")?;
                let mut project: Project = self.get("project", project_id)?;
                project.name = name.trim().into();
                project.description = description.trim().into();
                self.put("project", project.id, &project)?;
            }
            Command::MoveProject { project_id, up } => {
                let mut settings: Settings = self.get("settings", Uuid::nil()).unwrap_or_default();
                let mut ids: Vec<Uuid> = self
                    .ordered_projects(&settings)?
                    .into_iter()
                    .map(|p| p.id)
                    .collect();
                let at = ids
                    .iter()
                    .position(|id| *id == project_id)
                    .ok_or_else(|| Error("Project not found".into()))?;
                let to = if up { at.checked_sub(1) } else { Some(at + 1) };
                if let Some(to) = to.filter(|t| *t < ids.len()) {
                    ids.swap(at, to);
                }
                settings.project_order = ids;
                self.put("settings", Uuid::nil(), &settings)?;
            }
            Command::SetProjectColor { project_id, color } => {
                let mut project: Project = self.get("project", project_id)?;
                project.color = valid_color(&color)?;
                self.put("project", project.id, &project)?;
            }
            Command::SetRepository {
                project_id,
                repository,
            } => {
                let mut project: Project = self.get("project", project_id)?;
                let path = repository
                    .canonicalize()
                    .map_err(|e| Error(format!("Repository path: {e}")))?;
                add_folder(&mut project, "Repository", &path.display().to_string());
                self.put("project", project.id, &project)?;
            }
            Command::AddResource {
                project_id,
                title,
                kind,
                location,
            } => {
                let mut project: Project = self.get("project", project_id)?;
                nonempty(&title, "Resource title")?;
                let title = title.trim().to_owned();
                if project
                    .resources
                    .iter()
                    .any(|r| r.title.eq_ignore_ascii_case(&title))
                {
                    return Err(Error(format!(
                        "This project already has a resource named \"{title}\""
                    )));
                }
                let location = match kind {
                    ResourceKind::Folder | ResourceKind::Document => {
                        let what = if kind == ResourceKind::Folder {
                            "Folder"
                        } else {
                            "Document"
                        };
                        let path = std::path::Path::new(location.trim())
                            .canonicalize()
                            .map_err(|e| Error(format!("{what} path: {e}")))?;
                        if path.is_dir() != (kind == ResourceKind::Folder) {
                            return Err(Error(format!(
                                "{what} path: this is not a {}",
                                if kind == ResourceKind::Folder {
                                    "folder"
                                } else {
                                    "file"
                                }
                            )));
                        }
                        path.display().to_string()
                    }
                    ResourceKind::Link => normalize_link(&location)?,
                    _ => normalize_remote(kind, &location)?,
                };
                project.resources.push(Resource {
                    id: Uuid::new_v4(),
                    title,
                    kind,
                    location,
                });
                self.put("project", project.id, &project)?;
            }
            Command::RemoveResource {
                project_id,
                resource_id,
            } => {
                let mut project: Project = self.get("project", project_id)?;
                let before = project.resources.len();
                project.resources.retain(|r| r.id != resource_id);
                if project.resources.len() == before {
                    return Err(Error("Resource not found".into()));
                }
                self.put("project", project.id, &project)?;
            }
            Command::CreateIssue {
                project_id,
                title,
                description,
                labels,
                due_at,
                remind_at,
            } => {
                let mut issue = self.new_issue(project_id, &title, description, None)?;
                issue.labels = clean_labels(labels)?;
                issue.due_at = due_at;
                issue.remind_at = remind_at;
                self.put("issue", issue.id, &issue)?;
            }
            Command::SaveBoard(mut board) => {
                let _: Project = self.get("project", board.project_id)?;
                if board.daily_minutes.is_some_and(|m| m >= 1440) {
                    return Err(Error("The daily time must be within one day".into()));
                }
                if board.scope.chars().any(char::is_control) || board.scope.len() > 200 {
                    return Err(Error("The workspace or board id looks invalid".into()));
                }
                // One connection per board kind and project, so each project can follow its own
                // board; keep the history of the one being replaced.
                if let Some(old) = self
                    .list::<BoardConnection>("board")?
                    .into_iter()
                    .find(|b| {
                        b.kind == board.kind && b.project_id == board.project_id && b.id != board.id
                    })
                {
                    self.remove("board", old.id)?;
                }
                if let Ok(old) = self.get::<BoardConnection>("board", board.id) {
                    board.last = old.last;
                }
                board.schedule_after(Utc::now());
                self.put("board", board.id, &board)?;
            }
            Command::RemoveBoard(id) => self.remove("board", id)?,
            Command::MoveIssue { id, status, before } => {
                let issues = self.list::<Issue>("issue")?;
                if !issues.iter().any(|i| i.id == id) {
                    return Err(Error("Issue not found".into()));
                }
                for (moved, status, position) in place_issue(&issues, id, status, before) {
                    let mut issue: Issue = self.get("issue", moved)?;
                    issue.status = status;
                    issue.position = position;
                    self.put("issue", issue.id, &issue)?;
                }
            }
            Command::CreateSubtask {
                parent_id,
                title,
                description,
            } => {
                let parent: Issue = self.get("issue", parent_id)?;
                let mut issue = self.new_issue(parent.project_id, &title, description, None)?;
                issue.parent_id = Some(parent_id);
                self.put("issue", issue.id, &issue)?;
            }
            Command::SetReminder { issue_id, at } => {
                let mut issue: Issue = self.get("issue", issue_id)?;
                issue.remind_at = at;
                self.put("issue", issue.id, &issue)?;
            }
            Command::SaveIssue(issue) => {
                let old: Issue = self.get("issue", issue.id)?;
                if old.project_id != issue.project_id || old.number != issue.number {
                    return Err(Error("Issue identity cannot change".into()));
                }
                // Set once, so a parent chain can never loop. A stale copy (a sync linked the issue
                // meanwhile) keeps the stored parent instead of failing the save.
                let mut issue = issue;
                issue.parent_id = old.parent_id;
                // Likewise, a stale copy must not re-arm a reminder that has already fired.
                issue.remind_at = old.remind_at;
                nonempty(&issue.title, "Issue title")?;
                if let Some(id) = issue.agent_id {
                    let _: Agent = self.get("agent", id)?;
                }
                self.put("issue", issue.id, &issue)?;
            }
            Command::SaveAgent(agent) => {
                nonempty(&agent.name, "Agent name")?;
                if agent.provider != Provider::Fixture {
                    nonempty(&agent.executable, "Executable")?;
                }
                for id in &agent.skill_ids {
                    let _: Skill = self.get("skill", *id)?;
                }
                self.put("agent", agent.id, &agent)?;
            }
            Command::DeleteAgent(id) => {
                let _: Agent = self.get("agent", id)?;
                if self
                    .list::<Run>("run")?
                    .iter()
                    .any(|r| r.agent_id == id && !r.state.terminal())
                {
                    return Err(Error(
                        "This agent has a run in progress. Stop it first.".into(),
                    ));
                }
                // A schedule without its agent could only fail every time it fires.
                for schedule in self.list::<Schedule>("schedule")? {
                    if schedule.agent_id == id {
                        self.remove("schedule", schedule.id)?;
                    }
                }
                for mut issue in self.list::<Issue>("issue")? {
                    if issue.agent_id == Some(id) {
                        issue.agent_id = None;
                        self.put("issue", issue.id, &issue)?;
                    }
                }
                self.remove("agent", id)?;
            }
            Command::SaveWorkflow(workflow) => {
                nonempty(&workflow.name, "Workflow name")?;
                let mut seen = std::collections::HashSet::new();
                for step in &workflow.steps {
                    nonempty(&step.name, "Step name")?;
                    if !seen.insert(step.id) {
                        return Err(Error("Two steps share one identity".into()));
                    }
                    if step.kind == StepKind::Tool {
                        nonempty(&step.command, "A tool step's command")?;
                    }
                }
                self.put("workflow", workflow.id, &workflow)?;
            }
            Command::DeleteWorkflow(id) => {
                let _: Workflow = self.get("workflow", id)?;
                self.remove("workflow", id)?;
            }
            Command::SaveWorkflowRun(run) => {
                self.put("workflow_run", run.id, &run)?;
            }
            Command::SaveSkill(skill) => {
                nonempty(&skill.name, "Skill name")?;
                nonempty(&skill.instructions, "Instructions")?;
                self.put("skill", skill.id, &skill)?;
            }
            Command::Comment { issue_id, text } => {
                let _: Issue = self.get("issue", issue_id)?;
                nonempty(&text, "Comment")?;
                let c = Comment {
                    id: Uuid::new_v4(),
                    issue_id,
                    text,
                    at: Utc::now(),
                };
                self.put("comment", c.id, &c)?;
            }
            Command::SaveSchedule(s) => {
                let _: Issue = self.get("issue", s.issue_id)?;
                let _: Agent = self.get("agent", s.agent_id)?;
                if s.interval_minutes == 0 {
                    return Err(Error("Interval must be at least one minute".into()));
                }
                self.put("schedule", s.id, &s)?;
            }
            Command::CreateSchedule {
                project_id,
                title,
                description,
                agent_id,
                interval_minutes,
            } => {
                let _: Agent = self.get("agent", agent_id)?;
                if interval_minutes == 0 {
                    return Err(Error("Interval must be at least one minute".into()));
                }
                let mut issue = self.new_issue(project_id, &title, description, None)?;
                issue.agent_id = Some(agent_id);
                issue.scheduled = true;
                self.put("issue", issue.id, &issue)?;
                let schedule = Schedule {
                    id: Uuid::new_v4(),
                    issue_id: issue.id,
                    agent_id,
                    interval_minutes,
                    next_at: Utc::now() + chrono::Duration::minutes(i64::from(interval_minutes)),
                    enabled: true,
                    missed: 0,
                    // A scheduled task runs in a private scratch folder.
                    resource_id: None,
                };
                self.put("schedule", schedule.id, &schedule)?;
            }
            Command::ReadNotices => {
                for mut n in self.list::<Notice>("notice")? {
                    n.read = true;
                    self.put("notice", n.id, &n)?;
                }
            }
            Command::SaveSettings(mut s) => {
                if !(1..=16).contains(&s.max_parallel_runs) {
                    return Err(Error("Parallel runs must be between 1 and 16".into()));
                }
                s.labels = clean_labels(s.labels)?;
                self.put("settings", Uuid::nil(), &s)?;
            }
            _ => return Err(Error("This command requires the execution service".into())),
        }
        tx.commit().map_err(db_error)
    }
    pub fn backup(&self, destination: &Path) -> Result<()> {
        if destination.exists() {
            return Err(Error(
                "Backup destination already exists; choose a new file".into(),
            ));
        }
        if destination == self.path {
            return Err(Error("Backup must be a separate file".into()));
        }
        self.conn
            .backup(rusqlite::MAIN_DB, destination, None)
            .map_err(db_error)
    }
    pub fn validate_backup(path: &Path) -> Result<()> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_error)?;
        let check: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(db_error)?;
        if check != "ok" {
            return Err(Error(check));
        }
        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .map_err(db_error)?;
        if version != 1 {
            return Err(Error(format!("Unsupported schema version {version}")));
        }
        let store = Self {
            conn,
            path: path.into(),
        };
        store.snapshot()?;
        Ok(())
    }
    pub fn export_events(&self, run_id: Uuid, destination: &Path) -> Result<()> {
        use std::io::Write;
        let mut output = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(destination)?;
        let mut stmt = self
            .conn
            .prepare("SELECT at,kind,text FROM events WHERE run_id=?1 ORDER BY sequence")
            .map_err(db_error)?;
        let rows = stmt
            .query_map([run_id.to_string()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(db_error)?;
        for row in rows {
            let (at, kind, text) = row.map_err(db_error)?;
            writeln!(output, "[{at}] {kind}\n{text}\n")?;
        }
        Ok(())
    }
    pub fn raw_record_count(&self) -> Result<u64> {
        self.conn
            .query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
            .map_err(db_error)
    }
}
/// Accepts only `#rrggbb` so a stored color can never break rendering.
fn valid_color(color: &str) -> Result<String> {
    let ok = color.len() == 7
        && color.starts_with('#')
        && color[1..].chars().all(|c| c.is_ascii_hexdigit());
    if ok {
        Ok(color.to_ascii_lowercase())
    } else {
        Err(Error("Color must look like #5b8def".into()))
    }
}
fn nonempty(value: &str, field: &str) -> Result<()> {
    if value.trim().is_empty() {
        Err(Error(format!("{field} cannot be empty")))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persistence_backup_restore_and_validation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("wise.db");
        let store = Store::open(&path).unwrap();
        store
            .apply(Command::CreateProject {
                name: "Project".into(),
                description: String::new(),
                color: String::new(),
            })
            .unwrap();
        let project = store.snapshot().unwrap().projects.remove(0);
        store
            .apply(Command::CreateIssue {
                project_id: project.id,
                title: "Persist me".into(),
                description: "Body".into(),
                due_at: None,
                remind_at: None,
                labels: vec![],
            })
            .unwrap();
        assert!(
            store
                .apply(Command::CreateIssue {
                    project_id: Uuid::new_v4(),
                    title: "Bad".into(),
                    description: String::new(),
                    due_at: None,
                    remind_at: None,
                    labels: vec![],
                })
                .is_err()
        );
        let backup = temp.path().join("backup.db");
        store.backup(&backup).unwrap();
        assert!(store.backup(&backup).is_err());
        Store::validate_backup(&backup).unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(reopened.snapshot().unwrap().issues[0].title, "Persist me");
        assert_eq!(
            Store::open(&backup)
                .unwrap()
                .snapshot()
                .unwrap()
                .issues
                .len(),
            1
        );
    }
    #[test]
    fn events_are_isolated_and_paginated() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open(&tmp.path().join("db")).unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        for i in 0..2500 {
            s.event(a, "output", &i.to_string()).unwrap();
        }
        s.event(b, "output", "other run").unwrap();
        let last = s.events(a, None, 1000).unwrap();
        assert_eq!(last.len(), 1000);
        assert_eq!(last.last().unwrap().text, "2499");
        let prev = s.events(a, Some(last[0].sequence), 1000).unwrap();
        assert_eq!(prev.last().unwrap().text, "1499");
        assert_eq!(s.events(b, None, 20).unwrap()[0].text, "other run");
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Store, Run) {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open(&tmp.path().join("db")).unwrap();
        s.apply(Command::CreateProject {
            name: "Project".into(),
            description: String::new(),
            color: String::new(),
        })
        .unwrap();
        let p = s.snapshot().unwrap().projects[0].id;
        s.apply(Command::CreateIssue {
            project_id: p,
            title: "Task".into(),
            description: String::new(),
            due_at: None,
            remind_at: None,
            labels: vec![],
        })
        .unwrap();
        let issue = s.snapshot().unwrap().issues[0].id;
        let run = Run {
            id: Uuid::new_v4(),
            issue_id: issue,
            agent_id: Uuid::new_v4(),
            provider: Provider::Fixture,
            state: RunState::Queued,
            prompt: String::new(),
            worktree: tmp.path().join("worktree"),
            base_commit: String::new(),
            started_at: Utc::now(),
            finished_at: None,
            session_id: None,
            error: None,
            input_tokens: 0,
            output_tokens: 0,
            in_place: false,
            resource_id: None,
            workdir: None,
            extras: vec![],
        };
        (tmp, s, run)
    }
    #[test]
    fn failed_issue_update_rolls_back_run_creation() {
        let (_tmp, s, run) = fixture();
        s.conn.execute_batch("CREATE TRIGGER reject_issue BEFORE UPDATE ON records WHEN NEW.kind='issue' BEGIN SELECT RAISE(ABORT,'fixture fault'); END;").unwrap();
        assert!(s.start_run(&run).is_err());
        assert!(s.list::<Run>("run").unwrap().is_empty());
        assert_eq!(s.snapshot().unwrap().issues[0].status, Status::Backlog);
    }
    #[test]
    fn failed_completion_event_rolls_back_terminal_state() {
        let (_tmp, s, mut run) = fixture();
        s.start_run(&run).unwrap();
        s.conn.execute_batch("CREATE TRIGGER reject_event BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fixture fault'); END;").unwrap();
        run.state = RunState::Completed;
        assert!(s.complete_run(&run, "done").is_err());
        assert_eq!(s.get::<Run>("run", run.id).unwrap().state, RunState::Queued);
        assert_eq!(s.snapshot().unwrap().issues[0].status, Status::Running);
    }
    #[test]
    fn recovery_marks_unfinished_work_interrupted_without_rerun() {
        let (_tmp, s, run) = fixture();
        s.start_run(&run).unwrap();
        assert_eq!(s.recover().unwrap(), 1);
        assert_eq!(
            s.get::<Run>("run", run.id).unwrap().state,
            RunState::Interrupted
        );
        assert_eq!(s.recover().unwrap(), 0);
    }

    #[test]
    fn legacy_repository_becomes_a_folder_resource_and_schedules_keep_it() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("db");
        let (project, schedule) = (Uuid::new_v4(), Uuid::new_v4());
        {
            let s = Store::open(&db).unwrap();
            let insert = |kind: &str, id: Uuid, json: String| {
                s.conn
                    .execute(
                        "INSERT INTO records(kind,id,data) VALUES(?1,?2,?3)",
                        params![kind, id.to_string(), json],
                    )
                    .unwrap();
            };
            insert(
                "project",
                project,
                format!(
                    r#"{{"id":"{project}","name":"Old","repository":"/tmp/old","created_at":"2026-01-01T00:00:00Z"}}"#
                ),
            );
            s.apply(Command::CreateIssue {
                project_id: project,
                title: "t".into(),
                description: String::new(),
                due_at: None,
                remind_at: None,
                labels: vec![],
            })
            .unwrap();
            let issue = s.snapshot().unwrap().issues[0].id;
            let agent = Uuid::new_v4();
            s.apply(Command::SaveAgent(Agent {
                id: agent,
                name: "A".into(),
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
            }))
            .unwrap();
            s.apply(Command::SaveSchedule(Schedule {
                id: schedule,
                issue_id: issue,
                agent_id: agent,
                interval_minutes: 5,
                next_at: Utc::now(),
                enabled: true,
                missed: 0,
                resource_id: None,
            }))
            .unwrap();
        }
        // Opening again moves the old repository setting into the resource list, once.
        for _ in 0..2 {
            let s = Store::open(&db).unwrap();
            let snap = s.snapshot().unwrap();
            let p = &snap.projects[0];
            assert_eq!(p.description, "");
            assert!(p.repository.is_none());
            assert_eq!(p.resources.len(), 1);
            assert_eq!(p.resources[0].kind, ResourceKind::Folder);
            assert_eq!(p.resources[0].location, "/tmp/old");
            assert_eq!(snap.schedules[0].resource_id, Some(p.resources[0].id));
        }
    }

    #[test]
    fn link_and_document_resources_are_validated_and_need_no_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open(&tmp.path().join("db")).unwrap();
        s.apply(Command::CreateProject {
            name: "Marketing".into(),
            description: String::new(),
            color: String::new(),
        })
        .unwrap();
        let project_id = s.snapshot().unwrap().projects[0].id;
        let add = |title: &str, kind, location: &str| {
            s.apply(Command::AddResource {
                project_id,
                title: title.into(),
                kind,
                location: location.into(),
            })
        };
        add(
            "Brand guide",
            ResourceKind::Link,
            "https://example.com/brand",
        )
        .unwrap();
        for bad in [
            "http://example.com",
            "https://u:p@example.com",
            "not a link",
            "ftp://x",
        ] {
            assert!(add("Bad", ResourceKind::Link, bad).is_err(), "{bad}");
        }
        let doc = tmp.path().join("brief.md");
        assert!(add("Brief", ResourceKind::Document, doc.to_str().unwrap()).is_err());
        std::fs::write(&doc, "# brief").unwrap();
        add("Brief", ResourceKind::Document, doc.to_str().unwrap()).unwrap();
        assert!(
            add(
                "Folder as doc",
                ResourceKind::Document,
                tmp.path().to_str().unwrap()
            )
            .is_err()
        );
        let snap = s.snapshot().unwrap();
        assert_eq!(snap.projects[0].resources.len(), 2);
        assert!(snap.projects[0].repository.is_none());
    }

    #[test]
    fn project_colors_are_assigned_validated_and_changeable() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open(&tmp.path().join("db")).unwrap();
        let make = |name: &str, color: &str| {
            s.apply(Command::CreateProject {
                name: name.into(),
                description: String::new(),
                color: color.into(),
            })
        };
        make("First", "").unwrap();
        make("Second", "").unwrap();
        make("Custom", "#ABCDEF").unwrap();
        assert!(make("Bad", "red").is_err());
        assert!(make("Bad", "#12345").is_err());
        let projects = s.snapshot().unwrap().projects;
        assert_eq!(projects.len(), 3);
        assert_eq!(projects[0].color, PROJECT_COLORS[0]);
        assert_eq!(projects[1].color, PROJECT_COLORS[1]);
        assert_eq!(projects[2].color, "#abcdef");
        let id = projects[0].id;
        s.apply(Command::SetProjectColor {
            project_id: id,
            color: "#112233".into(),
        })
        .unwrap();
        assert!(
            s.apply(Command::SetProjectColor {
                project_id: id,
                color: "nope".into()
            })
            .is_err()
        );
        assert_eq!(s.get::<Project>("project", id).unwrap().color, "#112233");
    }

    #[test]
    fn move_issue_persists_lane_order_in_one_step() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open(&tmp.path().join("db")).unwrap();
        s.apply(Command::CreateProject {
            name: "P".into(),
            description: String::new(),
            color: String::new(),
        })
        .unwrap();
        let project = s.snapshot().unwrap().projects[0].id;
        for title in ["one", "two", "three"] {
            s.apply(Command::CreateIssue {
                project_id: project,
                title: title.into(),
                description: String::new(),
                due_at: None,
                remind_at: None,
                labels: vec![],
            })
            .unwrap();
        }
        let order = |s: &Store| {
            let mut issues = s.snapshot().unwrap().issues;
            issues.sort_by(|a, b| a.position.total_cmp(&b.position));
            issues.iter().map(|i| i.title.clone()).collect::<Vec<_>>()
        };
        assert_eq!(order(&s), ["one", "two", "three"], "new issues go last");
        let issues = s.snapshot().unwrap().issues;
        let id = |t: &str| issues.iter().find(|i| i.title == t).unwrap().id;
        s.apply(Command::MoveIssue {
            id: id("three"),
            status: Status::Backlog,
            before: Some(id("one")),
        })
        .unwrap();
        assert_eq!(order(&s), ["three", "one", "two"]);
        s.apply(Command::MoveIssue {
            id: id("one"),
            status: Status::Review,
            before: None,
        })
        .unwrap();
        let after = s.snapshot().unwrap().issues;
        assert_eq!(
            after.iter().find(|i| i.title == "one").unwrap().status,
            Status::Review
        );
        assert!(
            s.apply(Command::MoveIssue {
                id: Uuid::new_v4(),
                status: Status::Done,
                before: None
            })
            .is_err()
        );
    }

    #[test]
    fn workflows_save_validate_delete_and_open_runs_are_interrupted_on_recovery() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("wise.db")).unwrap();
        let flow = Workflow::engineering();
        store.apply(Command::SaveWorkflow(flow.clone())).unwrap();
        assert_eq!(
            store.snapshot().unwrap().workflows,
            std::slice::from_ref(&flow)
        );

        let mut nameless = flow.clone();
        nameless.steps[0].name = " ".into();
        assert!(store.apply(Command::SaveWorkflow(nameless)).is_err());
        let mut duplicate = flow.clone();
        duplicate.steps[1].id = duplicate.steps[0].id;
        assert!(store.apply(Command::SaveWorkflow(duplicate)).is_err());
        let mut empty_tool = flow.clone();
        empty_tool.steps[12].command.clear();
        assert!(store.apply(Command::SaveWorkflow(empty_tool)).is_err());

        let run = WorkflowRun::new(
            flow.clone(),
            Uuid::nil(),
            "task".into(),
            temp.path().join("run"),
            temp.path().join("wt"),
            "wise/wf-1".into(),
        );
        store.apply(Command::SaveWorkflowRun(run.clone())).unwrap();
        let mut done = run.clone();
        done.id = Uuid::new_v4();
        done.cancel();
        store.apply(Command::SaveWorkflowRun(done.clone())).unwrap();

        assert_eq!(
            store.recover().unwrap(),
            1,
            "only the open run is interrupted"
        );
        let runs = store.snapshot().unwrap().workflow_runs;
        let state = |id| runs.iter().find(|r| r.id == id).unwrap().state;
        assert_eq!(state(run.id), WorkflowRunState::Interrupted);
        assert_eq!(
            state(done.id),
            WorkflowRunState::Cancelled,
            "finished runs keep their outcome"
        );
        assert_eq!(store.recover().unwrap(), 0, "recovery is idempotent");

        store.apply(Command::DeleteWorkflow(flow.id)).unwrap();
        assert!(store.snapshot().unwrap().workflows.is_empty());
        assert_eq!(
            store.snapshot().unwrap().workflow_runs.len(),
            2,
            "runs keep their own copy"
        );
        assert!(store.apply(Command::DeleteWorkflow(flow.id)).is_err());
    }

    #[test]
    fn resources_are_added_validated_listed_and_removed_per_project() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(&tmp.path().join("wise.db")).unwrap();
        let create = |name: &str| {
            store
                .apply(Command::CreateProject {
                    name: name.into(),
                    description: String::new(),
                    color: String::new(),
                })
                .unwrap();
            store.snapshot().unwrap().projects.last().unwrap().id
        };
        let (shop, other) = (create("Shop"), create("Other"));
        let backend = tmp.path().join("backend");
        std::fs::create_dir(&backend).unwrap();
        let add = |project_id, title: &str, kind, location: &str| {
            store.apply(Command::AddResource {
                project_id,
                title: title.into(),
                kind,
                location: location.into(),
            })
        };

        add(
            shop,
            "Backend",
            ResourceKind::Folder,
            backend.to_str().unwrap(),
        )
        .unwrap();
        add(shop, " Repo ", ResourceKind::GitHub, "acme/shop").unwrap();
        add(
            shop,
            "CI",
            ResourceKind::GitLab,
            "https://gitlab.com/acme/shop.git",
        )
        .unwrap();
        let resources = &store.snapshot().unwrap().projects[0].resources;
        let shown: Vec<_> = resources
            .iter()
            .map(|r| (r.title.as_str(), r.location.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                ("Backend", backend.canonicalize().unwrap().to_str().unwrap()),
                ("Repo", "https://github.com/acme/shop"),
                ("CI", "https://gitlab.com/acme/shop"),
            ]
        );

        let err = |r: Result<()>| r.unwrap_err().0;
        assert!(err(add(shop, "backend", ResourceKind::Folder, "/tmp")).contains("already has"));
        assert!(err(add(shop, " ", ResourceKind::Folder, "/tmp")).contains("title"));
        assert!(
            err(add(
                shop,
                "Gone",
                ResourceKind::Folder,
                "/definitely/not/here"
            ))
            .contains("Folder path")
        );
        let file = tmp.path().join("file.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(
            err(add(
                shop,
                "File",
                ResourceKind::Folder,
                file.to_str().unwrap()
            ))
            .contains("not a folder")
        );
        assert!(err(add(shop, "Bad", ResourceKind::GitHub, "nope")).contains("owner/repo"));
        add(
            other,
            "Backend",
            ResourceKind::Folder,
            backend.to_str().unwrap(),
        )
        .unwrap();

        let id = store.snapshot().unwrap().projects[0].resources[1].id;
        store
            .apply(Command::RemoveResource {
                project_id: shop,
                resource_id: id,
            })
            .unwrap();
        assert!(
            store
                .apply(Command::RemoveResource {
                    project_id: shop,
                    resource_id: id
                })
                .is_err()
        );
        let snapshot = store.snapshot().unwrap();
        assert_eq!(snapshot.projects[0].resources.len(), 2);
        assert_eq!(
            snapshot.projects[1].resources.len(),
            1,
            "another project is untouched"
        );
    }

    fn board_store() -> (tempfile::TempDir, Store, Uuid, Uuid) {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(&temp.path().join("wise.db")).unwrap();
        store
            .apply(Command::CreateProject {
                name: "Marketing".into(),
                description: String::new(),
                color: String::new(),
            })
            .unwrap();
        let project = store.snapshot().unwrap().projects[0].id;
        let board = BoardConnection {
            id: Uuid::new_v4(),
            kind: BoardKind::ClickUp,
            project_id: project,
            scope: "9001".into(),
            daily_minutes: Some(540),
            enabled: true,
            next_at: None,
            last: None,
        };
        let id = board.id;
        store.apply(Command::SaveBoard(board)).unwrap();
        (temp, store, project, id)
    }

    fn task(id: &str, title: &str, description: &str) -> RemoteTask {
        RemoteTask {
            id: id.into(),
            title: title.into(),
            description: description.into(),
            url: format!("https://example.test/{id}"),
            parent: None,
        }
    }

    #[test]
    fn sync_creates_backlog_issues_once_and_repeats_change_nothing() {
        let (_t, store, project, board) = board_store();
        let tasks = [task("a", "First", "one"), task("b", "Second", "two")];
        let first = store.apply_sync(board, &tasks).unwrap();
        assert_eq!((first.created, first.updated, first.unchanged), (2, 0, 0));
        let issues = store.snapshot().unwrap().issues;
        assert_eq!(issues.len(), 2);
        assert!(
            issues
                .iter()
                .all(|i| i.status == Status::Backlog && i.project_id == project)
        );
        assert_eq!(issues.iter().map(|i| i.number).max(), Some(2));
        assert_eq!(
            issues[0].external.as_ref().unwrap().url,
            "https://example.test/a"
        );

        let again = store.apply_sync(board, &tasks).unwrap();
        assert_eq!((again.created, again.updated, again.unchanged), (0, 0, 2));
        assert_eq!(store.snapshot().unwrap().issues.len(), 2, "no duplicates");
    }

    #[test]
    fn a_remote_change_replaces_text_only_and_keeps_local_fields() {
        let (_t, store, _p, board) = board_store();
        store
            .apply_sync(board, &[task("a", "First", "one")])
            .unwrap();
        let mut issue = store.snapshot().unwrap().issues.remove(0);
        issue.status = Status::Review;
        issue.labels = vec!["mine".into()];
        issue.position = 7.5;
        store.apply(Command::SaveIssue(issue.clone())).unwrap();

        let counts = store
            .apply_sync(board, &[task("a", "First renamed", "one more")])
            .unwrap();
        assert_eq!((counts.updated, counts.created), (1, 0));
        let now = store.snapshot().unwrap().issues.remove(0);
        assert_eq!(
            (now.title.as_str(), now.description.as_str()),
            ("First renamed", "one more")
        );
        assert_eq!(now.status, Status::Review);
        assert_eq!(now.labels, ["mine"]);
        assert_eq!(now.position, 7.5);
        assert_eq!(now.id, issue.id);
    }

    #[test]
    fn a_reminder_fires_once_and_a_stale_save_cannot_bring_it_back() {
        let (_t, store, _p, board) = board_store();
        store
            .apply_sync(board, &[task("a", "First", "one")])
            .unwrap();
        let now = Utc::now();
        let issue = store.snapshot().unwrap().issues.remove(0);
        let at = Some(now);
        store
            .apply(Command::SetReminder {
                issue_id: issue.id,
                at,
            })
            .unwrap();
        let stale = store.snapshot().unwrap().issues.remove(0);
        let early = now - chrono::Duration::seconds(1);
        assert!(store.fire_reminders(early).unwrap().is_empty());
        // Long after it was due, as after a restart: still exactly once.
        let late = now + chrono::Duration::days(2);
        assert_eq!(
            store.fire_reminders(late).unwrap(),
            ["Reminder: WISE-1 First"]
        );
        assert!(store.fire_reminders(late).unwrap().is_empty());
        store.apply(Command::SaveIssue(stale)).unwrap();
        let saved = store.snapshot().unwrap();
        assert_eq!(saved.issues[0].remind_at, None);
        assert_eq!(saved.notices[0].issue_id, Some(issue.id));

        let mut done = saved.issues[0].clone();
        done.status = Status::Done;
        store.apply(Command::SaveIssue(done)).unwrap();
        store
            .apply(Command::SetReminder {
                issue_id: issue.id,
                at,
            })
            .unwrap();
        assert!(store.fire_reminders(late).unwrap().is_empty());
        assert_eq!(store.snapshot().unwrap().issues[0].remind_at, None);
    }

    #[test]
    fn a_local_edit_survives_until_the_remote_text_changes() {
        let (_t, store, _p, board) = board_store();
        store
            .apply_sync(board, &[task("a", "First", "one")])
            .unwrap();
        let mut issue = store.snapshot().unwrap().issues.remove(0);
        issue.description = "my own notes".into();
        store.apply(Command::SaveIssue(issue)).unwrap();

        store
            .apply_sync(board, &[task("a", "First", "one")])
            .unwrap();
        assert_eq!(
            store.snapshot().unwrap().issues[0].description,
            "my own notes"
        );
        store
            .apply_sync(board, &[task("a", "First", "two")])
            .unwrap();
        assert_eq!(store.snapshot().unwrap().issues[0].description, "two");
    }

    #[test]
    fn tasks_missing_from_a_sync_are_left_alone_and_a_bad_task_imports_nothing() {
        let (_t, store, _p, board) = board_store();
        store
            .apply_sync(board, &[task("a", "First", ""), task("b", "Second", "")])
            .unwrap();
        store.apply_sync(board, &[task("a", "First", "")]).unwrap();
        assert_eq!(
            store.snapshot().unwrap().issues.len(),
            2,
            "nothing is deleted"
        );

        let before = store.snapshot().unwrap().issues.len();
        let result = store.apply_sync(board, &[task("c", "Third", ""), task("d", "  ", "")]);
        assert!(result.is_err());
        assert_eq!(
            store.snapshot().unwrap().issues.len(),
            before,
            "all or nothing"
        );
    }

    #[test]
    fn board_connections_are_validated_one_per_kind_and_keep_their_history() {
        let (_t, store, project, board) = board_store();
        let saved = store.snapshot().unwrap().boards.remove(0);
        assert!(
            saved.next_at.is_some(),
            "a daily connection is scheduled when saved"
        );
        store
            .record_sync(
                board,
                SyncOutcome {
                    at: Utc::now(),
                    ok: true,
                    message: "ok".into(),
                },
            )
            .unwrap();

        let mut edited = saved.clone();
        edited.daily_minutes = None;
        store.apply(Command::SaveBoard(edited.clone())).unwrap();
        let after = store.snapshot().unwrap().boards.remove(0);
        assert!(after.next_at.is_none(), "manual only has no next time");
        assert_eq!(
            after.last.unwrap().message,
            "ok",
            "history survives an edit"
        );

        edited.daily_minutes = Some(1440);
        assert!(store.apply(Command::SaveBoard(edited.clone())).is_err());
        edited.daily_minutes = Some(60);
        edited.project_id = Uuid::new_v4();
        assert!(
            store.apply(Command::SaveBoard(edited)).is_err(),
            "unknown project"
        );

        let mut other = saved;
        other.id = Uuid::new_v4();
        other.project_id = project;
        store.apply(Command::SaveBoard(other.clone())).unwrap();
        assert_eq!(
            store.snapshot().unwrap().boards.len(),
            1,
            "one connection per kind and project"
        );
        store
            .apply(Command::CreateProject {
                name: "Second".into(),
                description: String::new(),
                color: String::new(),
            })
            .unwrap();
        let second = store.snapshot().unwrap().projects[1].id;
        let mut split = other.clone();
        split.id = Uuid::new_v4();
        split.project_id = second;
        split.scope = "other-board".into();
        store.apply(Command::SaveBoard(split)).unwrap();
        assert_eq!(
            store.snapshot().unwrap().boards.len(),
            2,
            "another project may follow its own board of the same kind"
        );
        let first_id = store.snapshot().unwrap().boards[0].id;
        store
            .apply(Command::RemoveBoard(store.snapshot().unwrap().boards[1].id))
            .unwrap();
        assert_eq!(store.snapshot().unwrap().boards[0].id, first_id);
        let id = store.snapshot().unwrap().boards[0].id;
        store.apply(Command::RemoveBoard(id)).unwrap();
        assert!(
            store.snapshot().unwrap().boards.is_empty(),
            "removing a connection stops its sync"
        );
    }

    #[test]
    fn issues_can_start_with_labels_and_a_due_date_and_settings_keep_a_clean_label_list() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Store::open(&tmp.path().join("db")).unwrap();
        s.apply(Command::CreateProject {
            name: "P".into(),
            description: String::new(),
            color: String::new(),
        })
        .unwrap();
        let project_id = s.snapshot().unwrap().projects[0].id;
        let due = Utc::now() + chrono::Duration::days(3);
        let create = |labels: Vec<String>| {
            s.apply(Command::CreateIssue {
                project_id,
                title: "T".into(),
                description: String::new(),
                labels,
                remind_at: None,
                due_at: Some(due),
            })
        };
        create(vec![" bug ".into(), "docs".into()]).unwrap();
        assert!(create(vec!["a,b".into()]).is_err());
        let issues = s.snapshot().unwrap().issues;
        assert_eq!(issues.len(), 1, "a bad label creates nothing");
        assert_eq!(issues[0].labels, ["bug", "docs"]);
        assert_eq!(issues[0].due_at, Some(due));

        let mut settings = s.snapshot().unwrap().settings;
        settings.labels = vec!["ops".into(), " Ops ".into()];
        assert!(s.apply(Command::SaveSettings(settings.clone())).is_err());
        settings.labels = vec![" ops ".into(), "design".into()];
        s.apply(Command::SaveSettings(settings)).unwrap();
        assert_eq!(s.snapshot().unwrap().settings.labels, ["ops", "design"]);
    }

    #[test]
    fn deleting_an_agent_removes_its_schedules_and_assignments_but_not_run_history() {
        let (_t, store, _p, _b) = board_store();
        let issue = store.snapshot().unwrap().issues.first().map(|i| i.id);
        let issue = issue.unwrap_or_else(|| {
            let project = store.snapshot().unwrap().projects[0].id;
            store
                .apply(Command::CreateIssue {
                    project_id: project,
                    title: "t".into(),
                    description: String::new(),
                    due_at: None,
                    remind_at: None,
                    labels: vec![],
                })
                .unwrap();
            store.snapshot().unwrap().issues[0].id
        });
        let agent = Uuid::new_v4();
        store
            .apply(Command::SaveAgent(Agent {
                id: agent,
                name: "A".into(),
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
            }))
            .unwrap();
        store
            .apply(Command::SaveSchedule(Schedule {
                id: Uuid::new_v4(),
                issue_id: issue,
                agent_id: agent,
                interval_minutes: 5,
                next_at: Utc::now(),
                enabled: true,
                missed: 0,
                resource_id: None,
            }))
            .unwrap();
        let project_id = store.snapshot().unwrap().projects[0].id;
        store
            .apply(Command::CreateSchedule {
                project_id,
                title: "Nightly".into(),
                description: "Check".into(),
                agent_id: agent,
                interval_minutes: 60,
            })
            .unwrap();
        let snapshot = store.snapshot().unwrap();
        let task = snapshot.issues.iter().find(|i| i.title == "Nightly").unwrap();
        assert!(task.scheduled, "it stays off the board");
        assert!(snapshot.schedules.iter().any(|s| s.issue_id == task.id));
        store.apply(Command::DeleteAgent(agent)).unwrap();
        let snapshot = store.snapshot().unwrap();
        assert!(snapshot.agents.is_empty() && snapshot.schedules.is_empty());
        assert!(
            store.apply(Command::DeleteAgent(agent)).is_err(),
            "already gone"
        );
    }

    #[test]
    fn a_project_can_be_renamed_but_not_left_without_a_title() {
        let (_t, store, project_id, _) = board_store();
        let update = |name: &str| Command::UpdateProject {
            project_id,
            name: name.into(),
            description: " New ".into(),
        };
        assert!(store.apply(update("  ")).is_err());
        store.apply(update(" Renamed ")).unwrap();
        let snapshot = store.snapshot().unwrap();
        let project = snapshot.projects.iter().find(|p| p.id == project_id).unwrap();
        assert_eq!(
            (project.name.as_str(), project.description.as_str()),
            ("Renamed", "New")
        );
    }

    #[test]
    fn projects_move_one_place_and_a_new_project_goes_last() {
        let (_t, store, first, _) = board_store();
        for name in ["B", "C"] {
            store
                .apply(Command::CreateProject {
                    name: name.into(),
                    description: String::new(),
                    color: String::new(),
                })
                .unwrap();
        }
        let names = |s: &Store| -> Vec<String> {
            s.snapshot()
                .unwrap()
                .projects
                .into_iter()
                .map(|p| p.name)
                .collect()
        };
        let c = store.snapshot().unwrap().projects[2].id;
        store
            .apply(Command::MoveProject {
                project_id: c,
                up: true,
            })
            .unwrap();
        assert_eq!(names(&store)[1], "C");
        // Already first or last: nothing moves, nothing fails.
        store
            .apply(Command::MoveProject {
                project_id: c,
                up: false,
            })
            .unwrap();
        store
            .apply(Command::MoveProject {
                project_id: first,
                up: true,
            })
            .unwrap();
        store
            .apply(Command::MoveProject {
                project_id: first,
                up: true,
            })
            .unwrap();
        assert_eq!(names(&store)[0], "Marketing");
        store
            .apply(Command::CreateProject {
                name: "D".into(),
                description: String::new(),
                color: String::new(),
            })
            .unwrap();
        assert_eq!(names(&store).last().unwrap(), "D");
        assert!(
            store
                .apply(Command::MoveProject {
                    project_id: Uuid::new_v4(),
                    up: true
                })
                .is_err()
        );
    }

    fn subtask(id: &str, parent: &str) -> RemoteTask {
        RemoteTask {
            parent: Some(parent.into()),
            ..task(id, &format!("Sub {id}"), "")
        }
    }
    fn parent_of(store: &Store, remote: &str) -> Option<String> {
        let issues = store.snapshot().unwrap().issues;
        let child = issues
            .iter()
            .find(|i| i.external.as_ref().is_some_and(|e| e.id == remote))?;
        let parent = issues.iter().find(|i| Some(i.id) == child.parent_id)?;
        parent.external.as_ref().map(|e| e.id.clone())
    }

    #[test]
    fn a_synced_subtask_is_linked_to_its_parent_whichever_comes_first_and_on_a_later_sync() {
        let (_t, store, _p, board) = board_store();
        // Child listed before its parent.
        store
            .apply_sync(board, &[subtask("c", "p"), task("p", "Parent", "")])
            .unwrap();
        assert_eq!(parent_of(&store, "c").as_deref(), Some("p"));

        // A parent that only arrives later links an already imported subtask.
        let (_t2, store2, _p2, board2) = board_store();
        store2.apply_sync(board2, &[subtask("c", "p")]).unwrap();
        assert_eq!(
            parent_of(&store2, "c"),
            None,
            "unlinked while the parent is not mine"
        );
        assert_eq!(
            store2.snapshot().unwrap().issues.len(),
            1,
            "the parent is not imported"
        );
        let kept = store2.snapshot().unwrap().issues[0]
            .external
            .clone()
            .unwrap();
        assert_eq!(
            kept.parent.as_deref(),
            Some("p"),
            "its board id is remembered"
        );
        store2
            .apply_sync(board2, &[subtask("c", "p"), task("p", "Parent", "")])
            .unwrap();
        assert_eq!(parent_of(&store2, "c").as_deref(), Some("p"));

        // Promoted to a top-level task on the board: the link goes away, local edits stay.
        store2
            .apply_sync(board2, &[task("c", "Sub c", ""), task("p", "Parent", "")])
            .unwrap();
        assert_eq!(parent_of(&store2, "c"), None);
    }

    #[test]
    fn a_board_that_sends_a_loop_cannot_make_the_parent_chain_loop() {
        let (_t, store, _p, board) = board_store();
        store
            .apply_sync(
                board,
                &[subtask("a", "b"), subtask("b", "a"), subtask("s", "s")],
            )
            .unwrap();
        let issues = store.snapshot().unwrap().issues;
        let linked = issues.iter().filter(|i| i.parent_id.is_some()).count();
        assert_eq!(
            linked, 1,
            "one of the pair links, the other would close the loop"
        );
        assert!(issues.iter().all(|i| i.parent_id != Some(i.id)));
    }

    #[test]
    fn a_subtask_takes_the_parents_project_and_the_parent_cannot_change() {
        let (_t, store, project, _b) = board_store();
        store
            .apply(Command::CreateIssue {
                project_id: project,
                title: "Parent".into(),
                description: String::new(),
                labels: vec![],
                due_at: None,
                remind_at: None,
            })
            .unwrap();
        let parent = store.snapshot().unwrap().issues[0].id;
        store
            .apply(Command::CreateSubtask {
                parent_id: parent,
                title: "  Child ".into(),
                description: "d".into(),
            })
            .unwrap();
        let child = store.snapshot().unwrap().issues.remove(1);
        assert_eq!(
            (child.parent_id, child.project_id, child.title.as_str()),
            (Some(parent), project, "Child")
        );
        assert!(
            store
                .apply(Command::CreateSubtask {
                    parent_id: Uuid::new_v4(),
                    title: "x".into(),
                    description: String::new()
                })
                .is_err(),
            "a missing parent is refused"
        );
        assert!(
            store
                .apply(Command::CreateSubtask {
                    parent_id: parent,
                    title: "  ".into(),
                    description: String::new()
                })
                .is_err()
        );
        let mut moved = child.clone();
        moved.parent_id = None;
        store.apply(Command::SaveIssue(moved)).unwrap();
        let kept = store.snapshot().unwrap().issues.remove(1);
        assert_eq!(
            kept.parent_id,
            Some(parent),
            "the stored parent wins over a stale copy"
        );
        let mut edited = child;
        edited.title = "Renamed".into();
        store.apply(Command::SaveIssue(edited)).unwrap();
    }

    #[test]
    fn an_issue_saved_before_subtasks_existed_still_loads_unlinked() {
        let (_t, store, project, _b) = board_store();
        store
            .apply(Command::CreateIssue {
                project_id: project,
                title: "Old".into(),
                description: String::new(),
                labels: vec![],
                due_at: None,
                remind_at: None,
            })
            .unwrap();
        let mut json = serde_json::to_value(&store.snapshot().unwrap().issues[0]).unwrap();
        json.as_object_mut().unwrap().remove("parent_id");
        let issue: Issue = serde_json::from_value(json).unwrap();
        assert_eq!(issue.parent_id, None);
    }
}
