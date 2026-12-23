//! Wise's platform-independent records and application commands.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

pub mod board;
pub mod diff;
pub mod review;
pub mod workflow;
pub use board::{
    BoardConnection, BoardKind, ExternalRef, RemoteTask, SyncCounts, SyncOutcome, Tick, next_daily,
};
pub use workflow::{
    ConfirmView, Step, StepKind, StepState, Workflow, WorkflowRun, WorkflowRunState,
};

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Error(pub String);
impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self(value.to_string())
    }
}

/// Swatches offered for projects, in the order they are auto-assigned.
pub const PROJECT_COLORS: [&str; 8] = [
    "#5b8def", "#34c38f", "#f1b44c", "#f46a6a", "#a06cd5", "#2ab7ca", "#e8742a", "#8e99a8",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `#rrggbb`; empty for projects created before colors existed.
    #[serde(default)]
    pub color: String,
    /// Legacy: the single repository older versions kept here. Opening the store moves it into
    /// `resources`, so this is always `None` afterwards.
    #[serde(default)]
    pub repository: Option<PathBuf>,
    /// Everything this project works with, all optional: folders (Git repositories or not),
    /// GitHub/GitLab repositories, links and documents.
    #[serde(default)]
    pub resources: Vec<Resource>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResourceKind {
    /// A folder on this computer.
    Folder,
    GitHub,
    GitLab,
    /// Any https page, for context.
    Link,
    /// A file on this computer, for context.
    Document,
}
impl ResourceKind {
    pub const ALL: [Self; 5] = [
        Self::Folder,
        Self::GitHub,
        Self::GitLab,
        Self::Link,
        Self::Document,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Link => "Link",
            Self::Document => "Document",
        }
    }
}
impl std::fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// A titled path or repository address that belongs to a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    pub id: Uuid,
    pub title: String,
    pub kind: ResourceKind,
    /// An absolute folder path, or the repository's `https://host/owner/repo` address.
    pub location: String,
}

/// Turns what the user typed for a GitHub or GitLab resource into `https://host/path`.
/// Accepts `owner/repo`, an https address, or an `git@host:owner/repo.git` address; self-hosted
/// hosts are fine, credentials in the address are not.
pub fn normalize_remote(kind: ResourceKind, input: &str) -> Result<String> {
    let default_host = match kind {
        ResourceKind::GitHub => "github.com",
        ResourceKind::GitLab => "gitlab.com",
        _ => {
            return Err(Error(
                "Only GitHub and GitLab have repository addresses".into(),
            ));
        }
    };
    let text = input.trim();
    let bad = |why: &str| Error(format!("{} address: {why}", kind.label()));
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return Err(bad("enter owner/repo or an https:// address"));
    }
    let (host, path) = if let Some(rest) = text.strip_prefix("https://") {
        rest.split_once('/')
            .ok_or_else(|| bad("the repository path is missing"))?
    } else if let Some(rest) = text.strip_prefix("git@") {
        rest.split_once(':')
            .ok_or_else(|| bad("expected git@host:owner/repo"))?
    } else if text.contains("://") {
        return Err(bad("use an https:// address"));
    } else {
        (default_host, text)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !host_ok {
        return Err(bad("the host name is not valid (no credentials or ports)"));
    }
    let parts: Vec<&str> = path.split('/').collect();
    let part_ok = |p: &&str| {
        !p.is_empty()
            && *p != "."
            && *p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let wanted = if kind == ResourceKind::GitHub {
        parts.len() == 2
    } else {
        parts.len() >= 2 // GitLab allows nested groups
    };
    if !wanted || !parts.iter().all(part_ok) {
        return Err(bad(if kind == ResourceKind::GitHub {
            "GitHub repositories look like owner/repo"
        } else {
            "GitLab repositories look like group/project"
        }));
    }
    Ok(format!("https://{host}/{path}"))
}
/// An https address for a link resource: no credentials, no spaces.
pub fn normalize_link(input: &str) -> Result<String> {
    let text = input.trim();
    let bad = |why: &str| Error(format!("Link: {why}"));
    let rest = text
        .strip_prefix("https://")
        .ok_or_else(|| bad("use an https:// address"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if text.len() > 500
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
        || host.is_empty()
        || host.contains('@')
    {
        return Err(bad(
            "enter one https:// address without spaces or a sign-in",
        ));
    }
    Ok(text.to_owned())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Status {
    #[default]
    Backlog,
    Ready,
    Running,
    Review,
    Done,
}
impl Status {
    pub const ALL: [Self; 5] = [
        Self::Backlog,
        Self::Ready,
        Self::Running,
        Self::Review,
        Self::Done,
    ];
    pub fn next(self) -> Self {
        match self {
            Self::Backlog => Self::Ready,
            Self::Ready => Self::Running,
            Self::Running => Self::Review,
            Self::Review => Self::Done,
            Self::Done => Self::Backlog,
        }
    }
}
impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub id: Uuid,
    pub project_id: Uuid,
    pub number: u64,
    pub title: String,
    pub description: String,
    pub status: Status,
    pub labels: Vec<String>,
    pub agent_id: Option<Uuid>,
    pub due_at: Option<DateTime<Utc>>,
    /// When to alert the user about this task; cleared once the reminder has fired.
    #[serde(default)]
    pub remind_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Order inside its board lane, ascending. Old issues load as 0 and fall back to their number.
    #[serde(default)]
    pub position: f64,
    /// Set for issues imported from a task board.
    #[serde(default)]
    pub external: Option<ExternalRef>,
    /// The task this one is a subtask of. Set once, when the subtask is created or imported.
    #[serde(default)]
    pub parent_id: Option<Uuid>,
    /// The project folders this task works in, main one first (a full-stack task picks a backend
    /// and a frontend). Empty means the project's default; a nil id means no folder (scratch).
    #[serde(default)]
    pub resource_ids: Vec<Uuid>,
    /// Written on the Schedules page: it only feeds its schedule and stays off the board and lists.
    #[serde(default)]
    pub scheduled: bool,
}

/// What changes when `id` is dropped into lane `status` just before `before` (or last when `None`):
/// every issue whose status or position differs afterwards, as `(id, status, position)`.
/// Lane positions are renumbered 1, 2, 3… so they stay distinct.
pub fn place_issue(
    issues: &[Issue],
    id: Uuid,
    status: Status,
    before: Option<Uuid>,
) -> Vec<(Uuid, Status, f64)> {
    let mut lane: Vec<&Issue> = issues
        .iter()
        .filter(|i| i.status == status && i.id != id)
        .collect();
    lane.sort_by(|a, b| {
        a.position
            .total_cmp(&b.position)
            .then(a.number.cmp(&b.number))
    });
    let mut order: Vec<Uuid> = lane.iter().map(|i| i.id).collect();
    let index = before
        .and_then(|b| order.iter().position(|i| *i == b))
        .unwrap_or(order.len());
    order.insert(index, id);
    order
        .iter()
        .enumerate()
        .filter_map(|(n, uid)| {
            let position = (n + 1) as f64;
            let current = issues.iter().find(|i| i.id == *uid)?;
            (*uid == id || current.status != status || current.position != position)
                .then_some((*uid, status, position))
        })
        .collect()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    Fixture,
    Codex,
    Claude,
    Custom,
    Acp,
}
impl Provider {
    pub const ALL: [Self; 5] = [
        Self::Codex,
        Self::Claude,
        Self::Custom,
        Self::Acp,
        Self::Fixture,
    ];
    pub fn executable(self) -> &'static str {
        match self {
            Self::Fixture => "",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Custom | Self::Acp => "",
        }
    }
    pub fn capabilities(self) -> Capabilities {
        Capabilities {
            streaming: true,
            resume: matches!(self, Self::Codex | Self::Claude | Self::Acp),
            steering: false,
            usage: matches!(self, Self::Codex | Self::Claude),
        }
    }
}
impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Fixture => "Fixture",
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Custom => "Custom CLI",
            Self::Acp => "ACP CLI",
        })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Capabilities {
    pub streaming: bool,
    pub resume: bool,
    pub steering: bool,
    pub usage: bool,
}
/// The picture an agent is shown with: a built-in character on a colour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Avatar {
    /// Empty shows the agent's initials instead.
    pub character: String,
    /// `#rrggbb`.
    pub color: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: Uuid,
    pub name: String,
    pub provider: Provider,
    pub executable: String,
    /// A JSON array of argv entries, never evaluated by a shell.
    pub arguments: Vec<String>,
    pub model: String,
    /// Standing instructions put in front of every task this agent is given.
    #[serde(default)]
    pub prompt: String,
    /// Skills the provider CLI already has (its own folders and plugins), by name.
    #[serde(default)]
    pub service_skills: Vec<String>,
    /// MCP servers this agent may use, by name. Empty means all of the CLI's own servers.
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    /// Claude Code only: `--setting-sources project`, so a run reads the project's own settings and
    /// skips user-level plugins, hooks and global instructions (about a fifth of the input tokens).
    #[serde(default)]
    pub lean_context: bool,
    #[serde(default)]
    pub avatar: Avatar,
    pub skill_ids: Vec<Uuid>,
}
impl Agent {
    /// The program to start. A known service decides it: only a full path (a particular install)
    /// overrides it, so a stray word such as the agent's own name is ignored. Custom and ACP
    /// agents name their own program.
    pub fn program(&self) -> &str {
        let typed = self.executable.trim();
        match self.provider.executable() {
            "" => typed,
            _ if std::path::Path::new(typed).is_absolute() => typed,
            known => known,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}
impl RunState {
    pub fn terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Run {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub agent_id: Uuid,
    pub provider: Provider,
    pub state: RunState,
    pub prompt: String,
    /// The Git checkout the run works in, or the folder itself when `in_place`.
    pub worktree: PathBuf,
    pub base_commit: String,
    /// The folder resource chosen for this run; `None` is a private scratch folder.
    #[serde(default)]
    pub resource_id: Option<Uuid>,
    /// Where the agent starts when that is a subfolder of `worktree` (a folder inside a monorepo).
    #[serde(default)]
    pub workdir: Option<PathBuf>,
    /// The agent edits the chosen folder directly: it is not a Git repository, so there is no
    /// isolated copy and no diff.
    #[serde(default)]
    pub in_place: bool,
    /// The task's other folders, next to the main one.
    #[serde(default)]
    pub extras: Vec<RunExtra>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub session_id: Option<String>,
    pub error: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
}
/// Another folder a run works in next to its main one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunExtra {
    pub title: String,
    /// The top of the Git working copy, or the folder itself when it is edited directly.
    pub root: PathBuf,
    /// Where the agent works: `root`, or a folder inside it.
    pub path: PathBuf,
    /// The commit the copy started from; empty for a folder edited directly.
    pub base: String,
    pub in_place: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunEvent {
    pub run_id: Uuid,
    pub sequence: u64,
    pub at: DateTime<Utc>,
    pub kind: String,
    pub text: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comment {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub text: String,
    pub at: DateTime<Utc>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub name: String,
    pub path: PathBuf,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skill {
    pub id: Uuid,
    pub name: String,
    pub instructions: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schedule {
    pub id: Uuid,
    pub issue_id: Uuid,
    pub agent_id: Uuid,
    pub interval_minutes: u32,
    pub next_at: DateTime<Utc>,
    pub enabled: bool,
    pub missed: u64,
    /// The folder each run works in; `None` is a private scratch folder.
    #[serde(default)]
    pub resource_id: Option<Uuid>,
}
impl Schedule {
    /// A late tick never silently catches up missed work.
    pub fn tick(&mut self, now: DateTime<Utc>) -> bool {
        if !self.enabled || now < self.next_at {
            return false;
        }
        let seconds = i64::from(self.interval_minutes.max(1)) * 60;
        let late = (now - self.next_at).num_seconds();
        let occurrences = late / seconds + 1;
        self.next_at += chrono::Duration::seconds(occurrences * seconds);
        if late > 30 {
            self.missed += occurrences as u64;
            false
        } else {
            true
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Notice {
    pub id: Uuid,
    pub text: String,
    pub read: bool,
    pub at: DateTime<Utc>,
    /// The task this is about, when it is about one.
    #[serde(default)]
    pub issue_id: Option<Uuid>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorTheme {
    Wise,
    #[default]
    Turquoise,
    Persimmon,
    Butter,
    Pink,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub dark_mode: bool,
    /// The colours of the dark mode; the light theme is always Wise's own.
    #[serde(default)]
    pub color_theme: ColorTheme,
    pub notifications: bool,
    pub max_parallel_runs: usize,
    /// Project the user last filtered Work pages by; `None` means all projects (the default).
    #[serde(default)]
    pub project_filter: Option<Uuid>,
    /// The labels a task can carry, defined in Settings → Board.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Projects in the order the user arranged them; projects not listed follow in creation order.
    #[serde(default)]
    pub project_order: Vec<Uuid>,
    /// The robot on the desktop that acts out what Wise is doing.
    #[serde(default)]
    pub pet: bool,
    /// The pet stays on screen when there is nothing to tell.
    #[serde(default = "yes")]
    pub pet_stays: bool,
}
fn yes() -> bool {
    true
}
/// Trims and checks label names: not empty, at most 32 characters, no commas or control
/// characters, no duplicates (ignoring case), at most 100 in all.
pub fn clean_labels(input: Vec<String>) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for raw in input {
        let name = raw.trim();
        if name.is_empty() || name.chars().count() > 32 {
            return Err(Error("A label needs 1 to 32 characters".into()));
        }
        if name.contains(',') || name.chars().any(char::is_control) {
            return Err(Error(
                "A label cannot contain a comma or control characters".into(),
            ));
        }
        if out.iter().any(|l| l.to_lowercase() == name.to_lowercase()) {
            return Err(Error(format!("The label \"{name}\" already exists")));
        }
        out.push(name.to_owned());
    }
    if out.len() > 100 {
        return Err(Error("At most 100 labels".into()));
    }
    Ok(out)
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            dark_mode: true,
            color_theme: ColorTheme::default(),
            notifications: true,
            max_parallel_runs: 2,
            project_filter: None,
            labels: vec![],
            project_order: vec![],
            pet: false,
            pet_stays: true,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: Uuid,
    pub run_id: Uuid,
    pub title: String,
    pub details: String,
    pub options: Vec<PermissionOption>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub projects: Vec<Project>,
    pub issues: Vec<Issue>,
    pub agents: Vec<Agent>,
    pub runs: Vec<Run>,
    pub comments: Vec<Comment>,
    pub skills: Vec<Skill>,
    pub schedules: Vec<Schedule>,
    pub notices: Vec<Notice>,
    pub attachments: Vec<Attachment>,
    pub settings: Settings,
    pub permissions: Vec<PermissionRequest>,
    pub workflows: Vec<Workflow>,
    pub workflow_runs: Vec<WorkflowRun>,
    pub boards: Vec<BoardConnection>,
}
#[derive(Debug, Clone)]
pub enum Command {
    CreateProject {
        name: String,
        description: String,
        /// `#rrggbb`, or empty to pick the next palette color.
        color: String,
    },
    SetProjectColor {
        project_id: Uuid,
        color: String,
    },
    /// Moves a project one place up or down in the list.
    /// Changes a project's title and description; everything else stays.
    UpdateProject {
        project_id: Uuid,
        name: String,
        description: String,
    },
    MoveProject {
        project_id: Uuid,
        up: bool,
    },
    SetRepository {
        project_id: Uuid,
        repository: PathBuf,
    },
    AddResource {
        project_id: Uuid,
        title: String,
        kind: ResourceKind,
        location: String,
    },
    RemoveResource {
        project_id: Uuid,
        resource_id: Uuid,
    },
    CreateIssue {
        project_id: Uuid,
        title: String,
        description: String,
        labels: Vec<String>,
        due_at: Option<DateTime<Utc>>,
        remind_at: Option<DateTime<Utc>>,
    },
    /// Sets or clears a task's reminder. `SaveIssue` never changes it.
    SetReminder {
        issue_id: Uuid,
        at: Option<DateTime<Utc>>,
    },
    /// A subtask: its own issue in the parent's project, linked to the parent.
    CreateSubtask {
        parent_id: Uuid,
        title: String,
        description: String,
    },
    SaveIssue(Issue),
    /// A new recurring task with its own hidden issue; the first run is one interval from now.
    CreateSchedule {
        project_id: Uuid,
        title: String,
        description: String,
        agent_id: Uuid,
        interval_minutes: u32,
    },
    SaveAgent(Agent),
    /// Removes an agent, its schedules and its assignments; past runs keep their history.
    DeleteAgent(Uuid),
    SaveWorkflow(Workflow),
    DeleteWorkflow(Uuid),
    SaveWorkflowRun(WorkflowRun),
    SaveSkill(Skill),
    Comment {
        issue_id: Uuid,
        text: String,
    },
    Attach {
        issue_id: Uuid,
        source: PathBuf,
    },
    StartRun {
        issue_id: Uuid,
        agent_id: Uuid,
        prompt: String,
        /// A folder resource of the issue's project to work in; `None` is a private scratch folder.
        resource_id: Option<Uuid>,
    },
    RetryRun(Uuid),
    ResumeRun {
        run_id: Uuid,
        prompt: String,
    },
    CancelRun(Uuid),
    SaveSchedule(Schedule),
    SaveBoard(BoardConnection),
    RemoveBoard(Uuid),
    ResolvePermission {
        id: Uuid,
        option: Option<String>,
    },
    ReadNotices,
    SaveSettings(Settings),
    /// Drop an issue into a board lane, before another issue or at the end.
    MoveIssue {
        id: Uuid,
        status: Status,
        before: Option<Uuid>,
    },
    Backup(PathBuf),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedules_skip_downtime_and_advance_to_future() {
        let now = Utc::now();
        let mut s = Schedule {
            id: Uuid::new_v4(),
            issue_id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            interval_minutes: 5,
            next_at: now,
            enabled: true,
            missed: 0,
            resource_id: None,
        };
        assert!(s.tick(now));
        assert!(!s.tick(now + chrono::Duration::minutes(26)));
        assert_eq!(s.missed, 5);
        assert!(s.next_at > now + chrono::Duration::minutes(26));
        assert!(!s.tick(now + chrono::Duration::minutes(26)));
    }
}

#[cfg(test)]
mod resource_tests {
    use super::*;
    use ResourceKind::{GitHub, GitLab};

    fn ok(kind: ResourceKind, input: &str) -> String {
        normalize_remote(kind, input).unwrap_or_else(|e| panic!("{input}: {}", e.0))
    }

    #[test]
    fn github_addresses_become_one_https_form() {
        let want = "https://github.com/acme/api";
        for input in [
            "acme/api",
            " acme/api ",
            "https://github.com/acme/api",
            "https://github.com/acme/api/",
            "https://github.com/acme/api.git",
            "git@github.com:acme/api.git",
        ] {
            assert_eq!(ok(GitHub, input), want, "{input}");
        }
        assert_eq!(
            ok(GitHub, "https://ghe.example.com/acme/api"),
            "https://ghe.example.com/acme/api"
        );
    }

    #[test]
    fn gitlab_allows_nested_groups_and_self_hosted_hosts() {
        assert_eq!(ok(GitLab, "team/app"), "https://gitlab.com/team/app");
        assert_eq!(
            ok(GitLab, "group/sub/app"),
            "https://gitlab.com/group/sub/app"
        );
        assert_eq!(
            ok(GitLab, "git@git.corp.example:group/sub/app.git"),
            "https://git.corp.example/group/sub/app"
        );
    }

    #[test]
    fn unsafe_or_malformed_addresses_are_rejected() {
        for (kind, input) in [
            (GitHub, ""),
            (GitHub, "acme"),
            (GitHub, "acme/api/tree/main"),
            (GitHub, "http://github.com/acme/api"),
            (GitHub, "ssh://git@github.com/acme/api"),
            (GitHub, "https://user:secret@github.com/acme/api"),
            (GitHub, "https://github.com:8443/acme/api"),
            (GitHub, "https://github.com/acme/../api"),
            (GitHub, "acme/api name"),
            (GitHub, "acme//api"),
            (GitLab, "solo"),
            (GitLab, "https://gitlab.com/"),
            (ResourceKind::Folder, "/tmp"),
        ] {
            assert!(
                normalize_remote(kind, input).is_err(),
                "{kind} {input:?} must be rejected"
            );
        }
    }

    #[test]
    fn a_project_saved_before_resources_existed_still_loads() {
        let id = Uuid::new_v4();
        let old = format!(
            r#"{{"id":"{id}","name":"Old","repository":null,"created_at":"2026-01-01T00:00:00Z"}}"#
        );
        let project: Project = serde_json::from_str(&old).unwrap();
        assert!(project.resources.is_empty());
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;

    #[test]
    fn a_known_service_decides_the_program_unless_a_full_path_is_given() {
        let mut agent: Agent = serde_json::from_value(serde_json::json!({
            "id": Uuid::nil(), "name": "Planner", "provider": "Codex",
            "executable": "planner", "arguments": [], "model": "", "skill_ids": []
        }))
        .unwrap();
        assert_eq!(agent.program(), "codex");
        agent.executable = "/opt/codex".into();
        assert_eq!(agent.program(), "/opt/codex");
        agent.provider = Provider::Custom;
        agent.executable = "my-cli".into();
        assert_eq!(agent.program(), "my-cli");
    }

    fn issue(number: u64, status: Status, position: f64) -> Issue {
        Issue {
            id: Uuid::new_v4(),
            project_id: Uuid::nil(),
            number,
            title: String::new(),
            description: String::new(),
            status,
            labels: vec![],
            agent_id: None,
            due_at: None,
            remind_at: None,
            created_at: Utc::now(),
            position,
            external: None,
            scheduled: false,
            parent_id: None,
            resource_ids: vec![],
        }
    }

    #[test]
    fn dropping_before_a_card_renumbers_the_lane_and_end_appends() {
        let a = issue(1, Status::Backlog, 1.0);
        let b = issue(2, Status::Backlog, 2.0);
        let c = issue(3, Status::Backlog, 3.0);
        let all = [a.clone(), b.clone(), c.clone()];
        let moved: std::collections::HashMap<_, _> =
            place_issue(&all, c.id, Status::Backlog, Some(a.id))
                .into_iter()
                .map(|(id, _, p)| (id, p))
                .collect();
        assert_eq!((moved[&c.id], moved[&a.id], moved[&b.id]), (1.0, 2.0, 3.0));
        // Last: nothing but the moved card changes when it already is last.
        let end = place_issue(&all, c.id, Status::Backlog, None);
        assert_eq!(end, vec![(c.id, Status::Backlog, 3.0)]);
    }

    #[test]
    fn legacy_zero_positions_fall_back_to_issue_number_and_cross_lane_moves_work() {
        let a = issue(1, Status::Review, 0.0);
        let b = issue(2, Status::Review, 0.0);
        let x = issue(3, Status::Backlog, 1.0);
        let all = [a.clone(), b.clone(), x.clone()];
        let changes = place_issue(&all, x.id, Status::Review, Some(b.id));
        let get = |id: Uuid| changes.iter().find(|c| c.0 == id).map(|c| (c.1, c.2));
        assert_eq!(get(a.id), Some((Status::Review, 1.0)));
        assert_eq!(get(x.id), Some((Status::Review, 2.0)));
        assert_eq!(get(b.id), Some((Status::Review, 3.0)));
    }

    #[test]
    fn label_names_are_trimmed_and_must_be_unique_short_and_comma_free() {
        assert_eq!(
            clean_labels(vec!["  bug ".into(), "Feature".into()]).unwrap(),
            ["bug", "Feature"]
        );
        for bad in [
            vec!["".into()],
            vec!["   ".into()],
            vec!["a,b".into()],
            vec!["x".repeat(33)],
            vec!["Bug".into(), "bug".into()],
            vec!["tab\there".into()],
        ] {
            assert!(clean_labels(bad.clone()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn tasks_and_runs_saved_before_multi_folder_support_still_load() {
        let issue: Issue = serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "project_id": Uuid::new_v4(), "number": 1, "title": "T",
            "description": "", "status": "Backlog", "labels": [], "agent_id": null,
            "created_at": Utc::now(), "updated_at": Utc::now(),
        }))
        .unwrap();
        assert!(
            issue.resource_ids.is_empty(),
            "no choice means the project default"
        );
    }
}
