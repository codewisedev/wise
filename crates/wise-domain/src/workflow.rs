//! Workflows: an ordered chain of agent, confirm and tool steps, and the state of one run of it.
//!
//! This module is pure state: it never starts a process. The desktop app owns the terminals and
//! reports what happened (an agent stopped, a tool exited); the run decides what comes next.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StepKind {
    /// A Claude Code session in a terminal.
    #[default]
    Agent,
    /// A gate: the run waits until the user approves or asks for changes.
    Confirm,
    /// A shell command in a terminal, such as `graphify update .`.
    Tool,
}

impl StepKind {
    pub const ALL: [Self; 3] = [Self::Agent, Self::Confirm, Self::Tool];
    pub fn label(self) -> &'static str {
        match self {
            Self::Agent => "Agent",
            Self::Confirm => "Confirm",
            Self::Tool => "Tool",
        }
    }
}

/// What a confirm step puts in front of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ConfirmView {
    /// The written result of the agent before it, as Markdown.
    #[default]
    Summary,
    /// The code the run changed: changed files on the left, their diff on the right.
    Diff,
    /// CodeRabbit's review comments, to choose which the next agent fixes.
    Findings,
}

impl ConfirmView {
    pub const ALL: [Self; 3] = [Self::Summary, Self::Diff, Self::Findings];
    pub fn label(self) -> &'static str {
        match self {
            Self::Summary => "Plan summary",
            Self::Diff => "Code changes",
            Self::Findings => "Review findings",
        }
    }
}

/// One node of a workflow. Agent options map directly onto `claude` command-line flags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Step {
    pub id: Uuid,
    pub kind: StepKind,
    pub name: String,
    /// Agent: a saved Claude Code agent whose executable, model, instructions, skills and MCP
    /// servers this step starts from; the step's own options add to or override them.
    pub agent_id: Option<Uuid>,
    /// Agent: what to do. Confirm: the question shown to the user.
    pub prompt: String,
    /// Tool: the shell command.
    pub command: String,
    /// Confirm: what the user reviews before approving.
    pub confirm: ConfirmView,
    /// `--model`; empty keeps Claude's default.
    pub model: String,
    /// `--permission-mode`; empty keeps Claude's default.
    pub permission_mode: String,
    /// `--allowed-tools`, space or comma separated.
    pub allowed_tools: String,
    /// `--disallowed-tools`, space or comma separated.
    pub disallowed_tools: String,
    /// `--append-system-prompt`.
    pub system_prompt: String,
    /// Wise skills whose instructions are appended to the system prompt.
    pub skill_ids: Vec<Uuid>,
    /// Names of Claude user-scope MCP servers; empty means Claude's own configuration.
    pub mcp_servers: Vec<String>,
    /// `--plugin-dir`, one per entry.
    pub plugin_dirs: Vec<String>,
    /// `--add-dir`, one per entry.
    pub add_dirs: Vec<String>,
    /// `--disable-slash-commands`: no skills or commands for this step.
    pub disable_skills: bool,
    /// `--setting-sources project`: skip user-level plugins, hooks and global instructions.
    pub lean_context: bool,
    /// Any other flags, split on whitespace.
    pub extra_args: String,
}

impl Step {
    pub fn new(kind: StepKind, name: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            kind,
            name: name.to_owned(),
            ..Self::default()
        }
    }
    pub fn agent(name: &str, prompt: &str, permission_mode: &str) -> Self {
        Self {
            prompt: prompt.to_owned(),
            permission_mode: permission_mode.to_owned(),
            ..Self::new(StepKind::Agent, name)
        }
    }
    pub fn confirm(question: &str) -> Self {
        Self::confirm_of(ConfirmView::Summary, question)
    }
    pub fn confirm_of(view: ConfirmView, question: &str) -> Self {
        Self {
            prompt: question.to_owned(),
            confirm: view,
            ..Self::new(StepKind::Confirm, "Confirm")
        }
    }
    /// A CodeRabbit review of everything the run changed since it started. The tool step has
    /// `WISE_BASE` (the run's first commit) and `WISE_OUTPUT` (a file for the findings) in its
    /// environment; a following confirm of the `Findings` kind reads that file. `pipefail` keeps
    /// CodeRabbit's own exit code, and no `--gate` is passed so findings never fail the step.
    /// Ctrl+C is ignored: the step runs in a terminal, a stray one (copying text) used to end it
    /// with exit 130, and stopping a review early throws its result away. Use Stop workflow.
    pub fn coderabbit() -> Self {
        Self::tool(
            "CodeRabbit",
            "trap '' INT\nset -o pipefail\ncoderabbit review --agent --fresh --base-commit \"$WISE_BASE\" --include-untracked | tee \"$WISE_OUTPUT\" | { grep --line-buffered -v '\"type\":\"heartbeat\"' || true; }",
        )
    }
    /// Refreshes the code graph. `graphify update` exits 1 with "No code files found" when the run
    /// changed no code (a docs-only or empty run); that is nothing to do, not a failure, so only
    /// that case is turned into success and any other error still fails the step.
    pub fn graphify() -> Self {
        Self::tool(
            "Graphify",
            "out=$(graphify update . 2>&1)\ncode=$?\nprintf '%s\\n' \"$out\"\nif [ $code -ne 0 ] && printf '%s' \"$out\" | grep -q 'No code files found'; then\n  echo \"[wise] No code files in this run, so there is no graph to update.\"\n  code=0\nfi\nexit $code",
        )
    }
    pub fn tool(name: &str, command: &str) -> Self {
        Self {
            command: command.to_owned(),
            ..Self::new(StepKind::Tool, name)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workflow {
    pub id: Uuid,
    pub name: String,
    pub steps: Vec<Step>,
}

impl Workflow {
    pub fn new(name: &str) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            steps: vec![],
        }
    }

    /// Plan, implement, review, run CodeRabbit and fix the comments you choose, then open a pull
    /// request, each agent followed by a confirmation, and finally refresh the code graph.
    pub fn engineering() -> Self {
        let mut flow = Self::new("Engineering");
        flow.steps = vec![
            Step::agent(
                "Plan",
                "Analyze the current code for this task, then write a clear implementation plan. \
                 Do not change any project code: write the plan only to your notes file.",
                "acceptEdits",
            ),
            Step::confirm("Is the plan right? Approve to start implementing."),
            Step::agent(
                "Implement",
                "Implement the approved plan. Make the change, keep it focused, and run the \
                 project's tests.",
                "acceptEdits",
            ),
            Step::confirm_of(
                ConfirmView::Diff,
                "Do the code changes look right? Approve to start the review.",
            ),
            Step::agent(
                "Review",
                "Review the changes made for this task: correctness, security, tests and style. \
                 Fix real problems and list anything you left.",
                "acceptEdits",
            ),
            Step::confirm_of(
                ConfirmView::Diff,
                "Happy with the review changes? Approve to run CodeRabbit.",
            ),
            Step::coderabbit(),
            Step::confirm_of(
                ConfirmView::Findings,
                "Choose the review comments to fix. Approve sends only those to the next agent.",
            ),
            Step::agent(
                "Fix review comments",
                "Fix the review comments the user selected, and nothing else. Run the project's \
                 tests afterwards.",
                "acceptEdits",
            ),
            Step::confirm_of(
                ConfirmView::Diff,
                "Do the fixes look right? Approve to open the pull request.",
            ),
            Step::agent(
                "Pull request",
                "Commit the changes on the current branch, push it to the repository, and open a \
                 pull request. Write a clear title, summary and description of what changed and \
                 why.",
                "",
            ),
            Step::confirm("Is the pull request done? Approve to refresh the code graph."),
            Step::graphify(),
        ];
        flow
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepState {
    Pending,
    Running,
    /// A confirm step that is open and waiting for the user.
    Waiting,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkflowRunState {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl WorkflowRunState {
    pub fn terminal(self) -> bool {
        self != Self::Running
    }
}

/// One execution of a workflow. It carries a copy of the workflow, so editing the workflow later
/// never changes a run in progress.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: Uuid,
    pub workflow: Workflow,
    pub project_id: Uuid,
    pub task: String,
    /// Holds each step's marker files and hand-off notes.
    pub dir: PathBuf,
    /// The isolated Git checkout every step runs in, or the folder itself when `in_place`.
    pub worktree: PathBuf,
    /// Empty when the run edits a folder directly.
    pub branch: String,
    /// The folder resource chosen for this run; `None` is a private scratch folder.
    #[serde(default)]
    pub resource_id: Option<Uuid>,
    #[serde(default)]
    pub workdir: Option<PathBuf>,
    #[serde(default)]
    pub in_place: bool,
    /// The commit the run started from: what "changed by this run" is measured against. Empty
    /// when the steps edit a folder that has no Git history.
    #[serde(default)]
    pub base: String,
    /// The title of the main folder, for telling its files from the extras' in a diff.
    #[serde(default)]
    pub main_title: String,
    /// The task's other folders, next to the main one.
    #[serde(default)]
    pub extras: Vec<crate::RunExtra>,
    pub states: Vec<StepState>,
    pub current: usize,
    pub state: WorkflowRunState,
    pub error: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl WorkflowRun {
    /// Starts a run at its first step. An empty workflow completes at once.
    pub fn new(
        workflow: Workflow,
        project_id: Uuid,
        task: String,
        dir: PathBuf,
        worktree: PathBuf,
        branch: String,
    ) -> Self {
        let mut run = Self {
            id: Uuid::new_v4(),
            states: vec![StepState::Pending; workflow.steps.len()],
            workflow,
            project_id,
            task,
            dir,
            worktree,
            branch,
            resource_id: None,
            workdir: None,
            in_place: false,
            base: String::new(),
            main_title: String::new(),
            extras: vec![],
            current: 0,
            state: WorkflowRunState::Running,
            error: None,
            started_at: Utc::now(),
            finished_at: None,
        };
        run.enter(0);
        run
    }

    pub fn current_step(&self) -> Option<&Step> {
        self.workflow.steps.get(self.current)
    }

    fn enter(&mut self, index: usize) {
        self.current = index;
        match self.workflow.steps.get(index) {
            None => {
                self.state = WorkflowRunState::Completed;
                self.finished_at = Some(Utc::now());
            }
            Some(step) => {
                self.states[index] = match step.kind {
                    StepKind::Confirm => StepState::Waiting,
                    StepKind::Agent | StepKind::Tool => StepState::Running,
                };
            }
        }
    }

    fn open(&self) -> bool {
        self.state == WorkflowRunState::Running
    }

    /// The current agent or tool step ended successfully (the agent stopped, or the tool exited
    /// with code 0). Moves on to the next step, which may be a confirmation gate.
    pub fn step_succeeded(&mut self) -> bool {
        let running = self.states.get(self.current) == Some(&StepState::Running);
        if !self.open() || !running {
            return false;
        }
        self.states[self.current] = StepState::Done;
        self.enter(self.current + 1);
        true
    }

    /// The user approved the open confirmation gate.
    pub fn approve(&mut self) -> bool {
        if !self.open() || self.states.get(self.current) != Some(&StepState::Waiting) {
            return false;
        }
        self.states[self.current] = StepState::Done;
        self.enter(self.current + 1);
        true
    }

    /// Skips what a gate made pointless: the agent step now open (if it is one) and the confirm
    /// right after it, as when there are no review comments to fix. Marked done, so the run reads
    /// as having passed them.
    pub fn skip_agent_and_gate(&mut self) {
        for kind in [StepKind::Agent, StepKind::Confirm] {
            if self.open() && self.current_step().is_some_and(|s| s.kind == kind) {
                self.states[self.current] = StepState::Done;
                self.enter(self.current + 1);
            }
        }
    }

    /// The user wants changes: reopens the closest earlier agent step so they can keep talking to
    /// it. Returns that step's index, or `None` when there is nothing to go back to.
    pub fn request_changes(&mut self) -> Option<usize> {
        if !self.open() || self.states.get(self.current) != Some(&StepState::Waiting) {
            return None;
        }
        let back = (0..self.current)
            .rev()
            .find(|&i| self.workflow.steps[i].kind == StepKind::Agent)?;
        self.states[self.current] = StepState::Pending;
        self.states[back] = StepState::Running;
        self.current = back;
        Some(back)
    }

    /// The current step failed (a tool exited non-zero, or an agent could not start).
    pub fn fail(&mut self, error: impl Into<String>) {
        if !self.open() {
            return;
        }
        if let Some(state) = self.states.get_mut(self.current) {
            *state = StepState::Failed;
        }
        self.state = WorkflowRunState::Failed;
        self.error = Some(error.into());
        self.finished_at = Some(Utc::now());
    }

    /// Tries the failed step again.
    pub fn retry(&mut self) -> bool {
        if self.state != WorkflowRunState::Failed
            || self.states.get(self.current) != Some(&StepState::Failed)
        {
            return false;
        }
        self.state = WorkflowRunState::Running;
        self.error = None;
        self.finished_at = None;
        self.states[self.current] = StepState::Running;
        true
    }

    /// Gives up on the failed step and carries on with the next one.
    pub fn skip_failed(&mut self) -> bool {
        if !self.retry() {
            return false;
        }
        self.states[self.current] = StepState::Done;
        self.enter(self.current + 1);
        true
    }

    pub fn cancel(&mut self) {
        self.end(WorkflowRunState::Cancelled, None);
    }

    /// Wise stopped while this run was open. Nothing is rerun.
    pub fn interrupt(&mut self) {
        self.end(
            WorkflowRunState::Interrupted,
            Some("Wise stopped before this workflow finished. Nothing was rerun.".into()),
        );
    }

    fn end(&mut self, state: WorkflowRunState, error: Option<String>) {
        if self.state.terminal() {
            return;
        }
        self.state = state;
        self.error = error;
        self.finished_at = Some(Utc::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(workflow: Workflow) -> WorkflowRun {
        WorkflowRun::new(
            workflow,
            Uuid::nil(),
            "task".into(),
            PathBuf::from("/run"),
            PathBuf::from("/wt"),
            "wise/wf-1".into(),
        )
    }

    #[test]
    fn engineering_template_alternates_agents_and_confirmations_and_ends_with_graphify() {
        let flow = Workflow::engineering();
        let kinds: Vec<_> = flow.steps.iter().map(|s| s.kind).collect();
        use StepKind::{Agent, Confirm, Tool};
        assert_eq!(
            kinds,
            [
                Agent, Confirm, Agent, Confirm, Agent, Confirm, Tool, Confirm, Agent, Confirm,
                Agent, Confirm, Tool
            ]
        );
        assert_eq!(flow.steps[0].permission_mode, "acceptEdits");
        assert!(flow.steps[12].command.contains("graphify update ."));
        assert!(flow.steps[12].command.contains("No code files found"));
        let views: Vec<_> = flow
            .steps
            .iter()
            .filter(|s| s.kind == Confirm)
            .map(|s| s.confirm)
            .collect();
        use ConfirmView::{Diff, Findings, Summary};
        assert_eq!(views, [Summary, Diff, Diff, Findings, Diff, Summary]);
        assert!(flow.steps[6].command.contains("coderabbit review --agent"));
        assert!(
            flow.steps[6].command.starts_with("trap '' INT"),
            "a stray Ctrl+C in the terminal must not kill the review"
        );
        assert!(
            !flow.steps[6].command.contains("--gate"),
            "findings never fail the step"
        );
        let ids: std::collections::HashSet<_> = flow.steps.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), 13, "every step has its own id");
    }

    #[test]
    fn a_run_walks_agent_confirm_agent_then_completes() {
        let mut flow = Workflow::new("t");
        flow.steps = vec![
            Step::agent("A", "p", ""),
            Step::confirm("ok?"),
            Step::tool("T", "true"),
        ];
        let mut run = run(flow);
        assert_eq!(run.states[0], StepState::Running);
        assert!(!run.approve(), "no gate is open yet");
        assert!(run.step_succeeded());
        assert_eq!(run.states[..2], [StepState::Done, StepState::Waiting]);
        assert!(!run.step_succeeded(), "a gate is not finished by a process");
        assert!(run.approve());
        assert_eq!(run.current, 2);
        assert!(run.step_succeeded());
        assert_eq!(run.state, WorkflowRunState::Completed);
        assert!(run.finished_at.is_some());
        assert!(!run.step_succeeded(), "a finished run ignores events");
    }

    #[test]
    fn requesting_changes_reopens_the_previous_agent_and_a_later_stop_returns_to_the_gate() {
        let mut flow = Workflow::new("t");
        flow.steps = vec![
            Step::agent("A", "p", ""),
            Step::tool("T", "true"),
            Step::confirm("ok?"),
        ];
        let mut run = run(flow);
        assert!(run.step_succeeded() && run.step_succeeded());
        assert_eq!(run.states[2], StepState::Waiting);
        assert_eq!(run.request_changes(), Some(0), "closest earlier agent");
        assert_eq!(
            run.states,
            [StepState::Running, StepState::Done, StepState::Pending]
        );
        assert_eq!(run.current, 0);
        assert!(run.step_succeeded(), "the agent stops again");
        assert_eq!(run.current, 1, "the tool runs again before the gate");
    }

    #[test]
    fn requesting_changes_with_no_earlier_agent_does_nothing() {
        let mut flow = Workflow::new("t");
        flow.steps = vec![Step::confirm("first?"), Step::agent("A", "p", "")];
        let mut run = run(flow);
        assert_eq!(run.request_changes(), None);
        assert_eq!(run.states[0], StepState::Waiting);
    }

    #[test]
    fn a_failed_step_can_be_retried_or_skipped_but_only_once_failed() {
        let mut flow = Workflow::new("t");
        flow.steps = vec![Step::tool("T", "false"), Step::tool("U", "true")];
        let mut run = run(flow.clone());
        assert!(!run.retry() && !run.skip_failed(), "nothing failed yet");
        run.fail("exit 1");
        assert_eq!(run.state, WorkflowRunState::Failed);
        assert_eq!(run.error.as_deref(), Some("exit 1"));
        assert!(run.retry());
        assert_eq!(
            (run.state, run.states[0]),
            (WorkflowRunState::Running, StepState::Running)
        );
        run.fail("exit 1");
        assert!(run.skip_failed());
        assert_eq!((run.current, run.states[1]), (1, StepState::Running));
        assert_eq!(run.states[0], StepState::Done);
        assert!(run.error.is_none());
    }

    #[test]
    fn cancel_and_interrupt_end_an_open_run_once_and_keep_the_first_outcome() {
        let mut flow = Workflow::new("t");
        flow.steps = vec![Step::agent("A", "p", "")];
        let mut cancelled = run(flow.clone());
        cancelled.cancel();
        cancelled.interrupt();
        assert_eq!(cancelled.state, WorkflowRunState::Cancelled);
        let mut interrupted = run(flow);
        interrupted.interrupt();
        interrupted.cancel();
        assert_eq!(interrupted.state, WorkflowRunState::Interrupted);
        assert!(
            interrupted
                .error
                .as_deref()
                .unwrap()
                .contains("Nothing was rerun")
        );
        assert!(!interrupted.step_succeeded());
    }

    #[test]
    fn skipping_passes_the_open_agent_and_the_gate_after_it_and_stops_at_the_next_step() {
        let mut flow = Workflow::new("t");
        flow.steps = vec![
            Step::confirm("pick"),
            Step::agent("Fix", "p", ""),
            Step::confirm("ok?"),
            Step::tool("T", "true"),
        ];
        let mut run = run(flow);
        assert!(run.approve());
        run.skip_agent_and_gate();
        assert_eq!(run.current, 3);
        assert_eq!(run.states[1..3], [StepState::Done, StepState::Done]);
        assert_eq!(run.states[3], StepState::Running);
        run.skip_agent_and_gate();
        assert_eq!(run.current, 3, "a tool step is never skipped");
    }

    #[test]
    fn an_empty_workflow_completes_immediately() {
        let run = run(Workflow::new("empty"));
        assert_eq!(run.state, WorkflowRunState::Completed);
    }

    #[test]
    fn old_records_missing_new_fields_still_load() {
        let json = r#"{"id":"00000000-0000-0000-0000-000000000000","kind":"Agent","name":"A"}"#;
        let step: Step = serde_json::from_str(json).unwrap();
        assert_eq!(step.name, "A");
        assert!(step.mcp_servers.is_empty() && !step.disable_skills);
    }

    #[test]
    fn workflows_saved_before_confirm_views_still_load_as_summaries() {
        let old = r#"{"id":"00000000-0000-0000-0000-000000000001","name":"Old","steps":[{"id":"00000000-0000-0000-0000-000000000002","kind":"Confirm","name":"Confirm","prompt":"ok?"}]}"#;
        let flow: Workflow = serde_json::from_str(old).unwrap();
        assert_eq!(flow.steps[0].confirm, ConfirmView::Summary);
        let record = serde_json::to_value(run(flow)).unwrap();
        let mut no_base = record.clone();
        no_base.as_object_mut().unwrap().remove("base");
        let loaded: WorkflowRun = serde_json::from_value(no_base).unwrap();
        assert!(loaded.base.is_empty());
    }
}
