//! The Workflows page: edit a chain of agent, confirm and tool steps, and run it with every agent
//! and tool in a real terminal. This file holds the state and behavior; drawing is in
//! `workflows_view.rs`.
//!
//! Wise only orchestrates. Each agent step is the real interactive `claude` in a terminal, and the
//! flags, MCP servers, skills and plugins it gets come from the step's configuration. A Stop hook
//! tells Wise when Claude has finished a turn (see `wise_runtime::workflow`).
use super::{Message, Page, Wise};
use iced::{
    Subscription, Task,
    widget::{markdown, text_editor},
};
use iced_term::{BackendCommand, Command as TermCommand, Terminal, TerminalView};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;
use wise_domain::{
    Command, ConfirmView, RunExtra, Step, StepKind, StepState, Workflow, WorkflowRun,
    WorkflowRunState,
    diff::{self, FileDiff},
    review::{self, Review},
};
use wise_runtime::{git, place, workflow as launcher};

/// Creates what the run works in: a branch checkout of the repository, a private repository for
/// scratch work, or nothing for a folder the steps edit directly.
async fn prepare_place(
    place: &place::Place,
    worktree: &std::path::Path,
    branch: &str,
) -> Result<String, String> {
    match place {
        place::Place::Isolated { top, .. } => git::prepare_branch(top, worktree, branch)
            .await
            .map_err(|e| e.0),
        place::Place::Scratch => git::scratch(worktree, Some(branch)).await.map_err(|e| e.0),
        // A folder with no Git history has nothing to compare the run's changes against.
        place::Place::InPlace(_) => Ok(String::new()),
    }
}

/// How often a running workflow looks for its step's marker file.
const POLL: Duration = Duration::from_millis(400);

/// What `claude --permission-mode` accepts. "default" is Claude's own default.
pub const PERMISSION_MODES: [&str; 6] = [
    "default",
    "acceptEdits",
    "auto",
    "manual",
    "dontAsk",
    "plan",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Prompt,
    Command,
    Model,
    PermissionMode,
    AllowedTools,
    DisallowedTools,
    PluginDirs,
    AddDirs,
    ExtraArgs,
}

#[derive(Debug, Clone)]
pub enum Msg {
    // Choosing and managing workflows.
    Select(Uuid),
    New,
    FromTemplate,
    Save,
    Revert,
    Delete,
    Name(String),
    // Editing the chain.
    SelectStep(usize),
    AddStep(StepKind),
    RemoveStep,
    MoveStep(i32),
    Field(Field, String),
    PromptEdit(text_editor::Action),
    SystemEdit(text_editor::Action),
    ToggleSkill(Uuid),
    /// The saved agent a step starts from; `None` clears it.
    StepAgent(Option<Uuid>),
    ToggleMcp(String),
    DisableSkills(bool),
    LeanContext(bool),
    // Running.
    Start,
    Started(Box<WorkflowRun>, Result<(String, Vec<RunExtra>), String>),
    Term(iced_term::Event),
    Poll,
    ShowStep(usize),
    /// Open a past run from the history list, read-only.
    OpenHistory(Uuid),
    /// Show another step of the run open in history.
    HistoryStep(usize),
    Approve,
    Changes,
    Retry,
    Skip,
    Stop,
    Close,
    /// At a gate: look at the earlier agent's chat (true) or at its written result (false).
    Peek(bool),
    /// A Diff gate's changes arrived (or could not be read).
    DiffLoaded(usize, Result<LoadedDiff, String>),
    SelectFile(usize),
    SummaryEdit(text_editor::Action),
    SummaryPreview(bool),
    FindingEdit(usize, text_editor::Action),
    /// Open a changed file (or, with `None`, the run's folder) in VS Code.
    OpenInEditor(Option<usize>),
    ToggleFinding(usize),
    SelectFindings(bool),
    /// What a Confirm step shows.
    ConfirmView(ConfirmView),
    /// Insert a CodeRabbit review step after the selected one.
    AddCodeRabbit,
}

/// What a confirm gate asks the user to review.
pub struct Gate {
    /// The confirm step this belongs to.
    pub step: usize,
    /// The step whose work is reviewed: the agent before the gate, or the CodeRabbit tool.
    pub name: String,
    pub body: GateBody,
}

pub enum GateBody {
    /// The agent's notes file, editable here; `text` is `None` when it wrote nothing.
    Summary(SummaryState),
    /// What the run changed, file by file.
    Diff(DiffState),
    /// CodeRabbit's comments, to choose which the next agent fixes.
    Findings(FindingsState),
}

pub struct SummaryState {
    /// The notes file the next agent reads; an edit is written back to it.
    pub path: PathBuf,
    /// What the agent wrote, for telling whether the user changed it.
    pub text: Option<String>,
    pub editor: text_editor::Content,
    pub preview: bool,
    pub items: Vec<markdown::Item>,
}

impl SummaryState {
    fn edited(&self) -> String {
        self.editor.text().trim_end_matches('\n').to_owned()
    }
}

pub enum DiffStatus {
    Loading,
    Ready,
    Failed(String),
}

pub struct DiffState {
    pub status: DiffStatus,
    pub files: Vec<FileDiff>,
    /// For each file: the folder it is in and its full path, for opening it in an editor.
    pub places: Vec<(PathBuf, PathBuf)>,
    pub selected: usize,
}

pub struct FindingsState {
    pub review: Review,
    /// One editor per finding: the comment as it will be sent to the next agent.
    pub edits: Vec<text_editor::Content>,
    /// One flag per finding: send it to the next agent.
    pub checked: Vec<bool>,
    /// No output file from a CodeRabbit step was found.
    pub missing: bool,
}

impl FindingsState {
    pub fn count(&self) -> usize {
        self.checked.iter().filter(|c| **c).count()
    }
}

/// Asks for a diff to be loaded for the gate at `step`.
struct DiffRequest {
    step: usize,
    worktree: PathBuf,
    base: String,
    /// The task's other folders and the main one's title (files are headed by their folder when
    /// there is more than one).
    extras: Vec<RunExtra>,
    main_title: String,
}

/// What a diff gate loaded: the files and where each one is on disk.
#[derive(Debug, Clone)]
pub struct LoadedDiff {
    pub files: Vec<FileDiff>,
    pub places: Vec<(PathBuf, PathBuf)>,
}

/// A past run opened from the history list, or a finished step of the live run: read-only, built
/// from the saved record and the files the steps left behind.
pub struct History {
    pub record: WorkflowRun,
    pub shown: usize,
    pub body: HistoryBody,
    /// This is the live run's own record: offer a way back to it.
    pub live: bool,
}

pub enum HistoryBody {
    /// What an agent step wrote, as Markdown.
    Note(Vec<markdown::Item>),
    /// A tool's output, or the review comments chosen at a gate, as saved.
    Output(String),
    Diff(DiffState),
    /// Nothing was kept for this step, and why.
    Empty(String),
}

/// A run in progress, or one that just ended and is still on screen.
pub struct ActiveRun {
    pub record: WorkflowRun,
    /// One terminal per agent or tool step, kept after the step ends so its output stays readable.
    pub terminals: HashMap<usize, Terminal>,
    /// Steps whose process has exited.
    pub ended: HashSet<usize>,
    /// Steps that were asked to `/exit` because the workflow moved on.
    pub closing: HashSet<usize>,
    /// Whose terminal is on screen.
    pub shown: usize,
    /// The Claude conversation each agent step last started, so a step can be reopened.
    pub sessions: HashMap<usize, Uuid>,
    /// The open confirm gate's review material.
    pub gate: Option<Gate>,
    /// At a gate, show the earlier agent's chat instead of its result.
    pub peek: bool,
}

#[derive(Default)]
pub struct State {
    pub history: Option<History>,
    pub draft: Option<Workflow>,
    pub dirty: bool,
    pub step: Option<usize>,
    pub prompt_ed: text_editor::Content,
    pub system_ed: text_editor::Content,
    pub task: String,
    /// The task this run is for: its project and folders are where the workflow works.
    pub issue: Option<Uuid>,
    /// The task's other folders, resolved by `begin_run` and prepared by the start that follows.
    pub extra_places: Vec<place::ExtraPlace>,
    /// The task's attached files as (original, copy inside the run's notes folder), copied once
    /// the working copy exists.
    pub brief_files: Vec<(PathBuf, PathBuf)>,
    /// Claude user-scope MCP server names a step can pick from.
    pub mcp_names: Vec<String>,
    /// The `claude` to run; tests point this at a stand-in.
    pub claude: Option<String>,
    pub run: Option<ActiveRun>,
    pub starting: bool,
    pub error: String,
    next_terminal: u64,
}

impl State {
    /// The record of the workflow that is running now.
    pub fn live_record(&self) -> Option<&WorkflowRun> {
        self.run
            .as_ref()
            .map(|r| &r.record)
            .filter(|r| r.state == WorkflowRunState::Running)
    }
    /// A workflow that is still running: closing the window must not end it.
    pub fn has_live_run(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|r| r.record.state == WorkflowRunState::Running)
    }
    /// On Quit: closes every terminal, which hangs up the processes in them, and returns the run
    /// to store as interrupted if it was still going.
    pub fn interrupt_for_quit(&mut self) -> Option<WorkflowRun> {
        let run = self.run.as_mut()?;
        run.terminals.clear();
        if run.record.state != WorkflowRunState::Running {
            return None;
        }
        run.record.interrupt();
        Some(run.record.clone())
    }
    /// A live workflow chat is on screen and takes the keyboard. At a gate the result is on screen
    /// instead, so Tab and the shortcuts must reach Wise's own buttons.
    pub fn chat_has_keyboard(&self) -> bool {
        // History on screen means no terminal is: keys belong to Wise.
        self.history.is_none()
            && self.has_live_run()
            && self
                .run
                .as_ref()
                .is_some_and(|r| r.gate.is_none() || r.peek)
    }
    pub fn selected_step(&self) -> Option<&Step> {
        self.draft.as_ref()?.steps.get(self.step?)
    }
    fn step_mut(&mut self) -> Option<&mut Step> {
        let index = self.step?;
        self.draft.as_mut()?.steps.get_mut(index)
    }
    fn load_editors(&mut self) {
        let (prompt, system) = self
            .selected_step()
            .map(|s| (s.prompt.clone(), s.system_prompt.clone()))
            .unwrap_or_default();
        self.prompt_ed = text_editor::Content::with_text(&prompt);
        self.system_ed = text_editor::Content::with_text(&system);
    }
    pub(crate) fn open(&mut self, workflow: Workflow) {
        self.step = (!workflow.steps.is_empty()).then_some(0);
        self.draft = Some(workflow);
        self.dirty = false;
        self.error.clear();
        self.load_editors();
    }
    /// Subscriptions that feed every live terminal's output to the app, and the marker poll.
    pub fn subscription(&self) -> Subscription<Message> {
        let Some(run) = &self.run else {
            return Subscription::none();
        };
        let mut subs: Vec<_> = run
            .terminals
            .values()
            .map(|t| t.subscription().map(|e| Message::Workflow(Msg::Term(e))))
            .collect();
        if run.record.state == WorkflowRunState::Running {
            subs.push(iced::time::every(POLL).map(|_| Message::Workflow(Msg::Poll)));
        }
        Subscription::batch(subs)
    }
    pub fn terminal_view(&self, index: usize) -> Option<iced::Element<'_, Message>> {
        let term = self.run.as_ref()?.terminals.get(&index)?;
        Some(TerminalView::show(term).map(|e| Message::Workflow(Msg::Term(e))))
    }
}

/// The `claude` executable; tests point `WISE_CLAUDE_BIN` at a stand-in.
fn claude_executable() -> String {
    std::env::var("WISE_CLAUDE_BIN").unwrap_or_else(|_| "claude".into())
}

/// `~/.claude.json`, where Claude Code keeps its user-scope MCP servers.
fn read_claude_config() -> Option<serde_json::Value> {
    let home = std::env::var_os("HOME")?;
    let text = std::fs::read_to_string(std::path::Path::new(&home).join(".claude.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn mcp_names(config: Option<&serde_json::Value>) -> Vec<String> {
    let mut names: Vec<String> = config
        .and_then(|c| c["mcpServers"].as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

fn toggle<T: PartialEq + Clone>(list: &mut Vec<T>, item: &T) {
    if let Some(at) = list.iter().position(|x| x == item) {
        list.remove(at);
    } else {
        list.push(item.clone());
    }
}

impl Wise {
    /// Persists without the single-flight rule of `apply`, which would drop a save issued while
    /// another is still running. Run state must never be lost that way.
    fn save_quietly(&self, command: Command) -> Task<Message> {
        let engine = self.engine.clone();
        Task::perform(
            async move { engine.execute(command).await.map_err(|e| e.0) },
            Message::Applied,
        )
    }

    /// Called when the page opens.
    pub fn workflows_opened(&mut self) -> Task<Message> {
        self.wf.mcp_names = mcp_names(read_claude_config().as_ref());
        if self.wf.draft.is_none()
            && self.wf.run.is_none()
            && let Some(first) = self.snapshot.workflows.first().cloned()
        {
            self.wf.open(first);
        }
        Task::none()
    }

    pub fn workflow_update(&mut self, message: Msg) -> Task<Message> {
        match message {
            Msg::Term(event) => self.on_terminal_event(event),
            Msg::Poll => self.poll_run(),
            Msg::Started(run, result) => self.on_started(*run, result),
            Msg::Start => self.start_run(),
            Msg::Approve | Msg::Changes | Msg::Retry | Msg::Skip | Msg::Stop | Msg::Close => {
                self.control_run(message)
            }
            Msg::DiffLoaded(step, result) => {
                if let Some(History {
                    shown,
                    body: HistoryBody::Diff(state),
                    ..
                }) = self.wf.history.as_mut()
                    && *shown == step
                {
                    match result {
                        Ok(loaded) => {
                            state.files = loaded.files;
                            state.places = loaded.places;
                            state.status = DiffStatus::Ready;
                        }
                        Err(error) => state.status = DiffStatus::Failed(error),
                    }
                    return Task::none();
                }
                let gate = self.wf.run.as_mut().and_then(|r| r.gate.as_mut());
                if let Some(Gate {
                    step: open,
                    body: GateBody::Diff(state),
                    ..
                }) = gate
                    && *open == step
                {
                    match result {
                        Ok(loaded) => {
                            state.files = loaded.files;
                            state.places = loaded.places;
                            state.status = DiffStatus::Ready;
                        }
                        Err(error) => state.status = DiffStatus::Failed(error),
                    }
                }
                Task::none()
            }
            Msg::SummaryEdit(action) => {
                if let Some(GateBody::Summary(state)) = self.gate_body_mut() {
                    state.editor.perform(action);
                }
                Task::none()
            }
            Msg::SummaryPreview(on) => {
                if let Some(GateBody::Summary(state)) = self.gate_body_mut() {
                    state.preview = on;
                    if on {
                        state.items = markdown::parse(&state.editor.text()).collect();
                    }
                }
                Task::none()
            }
            Msg::FindingEdit(index, action) => {
                if let Some(GateBody::Findings(state)) = self.gate_body_mut()
                    && let Some(edit) = state.edits.get_mut(index)
                {
                    edit.perform(action);
                }
                Task::none()
            }
            Msg::OpenInEditor(index) => {
                if let Some(History {
                    record,
                    body: HistoryBody::Diff(state),
                    ..
                }) = self.wf.history.as_ref()
                {
                    let main = record
                        .workdir
                        .clone()
                        .unwrap_or_else(|| record.worktree.clone());
                    let picked = index.and_then(|i| state.files.get(i).zip(state.places.get(i)));
                    let folder = picked.map_or(main, |(_, (root, _))| root.clone());
                    let file = picked
                        .filter(|(f, _)| f.status != wise_domain::diff::FileStatus::Deleted)
                        .map(|(_, (_, abs))| abs.clone());
                    let opened = match index {
                        Some(_) => {
                            open_in_editor(&folder, file.as_deref(), self.prefs.path("code"))
                        }
                        None => open_folder(&folder),
                    };
                    if let Err(error) = opened {
                        self.wf.error = error;
                    }
                    return Task::none();
                }
                let Some(run) = self.wf.run.as_ref() else {
                    return Task::none();
                };
                let main = run
                    .record
                    .workdir
                    .clone()
                    .unwrap_or_else(|| run.record.worktree.clone());
                let picked = index.and_then(|i| match run.gate.as_ref().map(|g| &g.body) {
                    Some(GateBody::Diff(state)) => state.files.get(i).zip(state.places.get(i)),
                    _ => None,
                });
                // A file of an extra folder opens in that folder; a deleted file is not on disk,
                // so only its folder opens.
                let folder = picked.map_or(main, |(_, (root, _))| root.clone());
                let file = picked
                    .filter(|(f, _)| f.status != wise_domain::diff::FileStatus::Deleted)
                    .map(|(_, (_, abs))| abs.clone());
                let opened = match index {
                    Some(_) => open_in_editor(&folder, file.as_deref(), self.prefs.path("code")),
                    None => open_folder(&folder),
                };
                if let Err(error) = opened {
                    self.wf.error = error;
                }
                Task::none()
            }
            Msg::SelectFile(index) => {
                if let Some(History {
                    body: HistoryBody::Diff(state),
                    ..
                }) = self.wf.history.as_mut()
                {
                    if index < state.files.len() {
                        state.selected = index;
                    }
                    return Task::none();
                }
                if let Some(GateBody::Diff(state)) = self
                    .wf
                    .run
                    .as_mut()
                    .and_then(|r| r.gate.as_mut())
                    .map(|g| &mut g.body)
                    && index < state.files.len()
                {
                    state.selected = index;
                }
                Task::none()
            }
            Msg::ToggleFinding(index) => {
                if let Some(GateBody::Findings(state)) = self
                    .wf
                    .run
                    .as_mut()
                    .and_then(|r| r.gate.as_mut())
                    .map(|g| &mut g.body)
                    && let Some(on) = state.checked.get_mut(index)
                {
                    *on = !*on;
                }
                Task::none()
            }
            Msg::SelectFindings(all) => {
                if let Some(GateBody::Findings(state)) = self
                    .wf
                    .run
                    .as_mut()
                    .and_then(|r| r.gate.as_mut())
                    .map(|g| &mut g.body)
                {
                    state.checked.iter_mut().for_each(|c| *c = all);
                }
                Task::none()
            }
            Msg::Peek(on) => {
                let Some(run) = self.wf.run.as_mut() else {
                    return Task::none();
                };
                run.peek = on;
                let shown = run.terminals.get(&run.shown).map(|t| t.widget_id().clone());
                match (on, shown) {
                    (true, Some(id)) => TerminalView::focus(id),
                    _ => Task::none(),
                }
            }
            other => self.edit(other),
        }
    }

    fn edit(&mut self, message: Msg) -> Task<Message> {
        let guard_dirty = |wf: &mut State| {
            if wf.dirty {
                wf.error = "Save or revert your changes first.".into();
            }
            wf.dirty
        };
        match message {
            Msg::Select(id) => {
                if !guard_dirty(&mut self.wf)
                    && let Some(w) = self.snapshot.workflows.iter().find(|w| w.id == id).cloned()
                {
                    self.wf.open(w);
                }
            }
            Msg::New | Msg::FromTemplate => {
                if guard_dirty(&mut self.wf) {
                    return Task::none();
                }
                let mut flow = if matches!(message, Msg::New) {
                    let mut flow = Workflow::new("New workflow");
                    flow.steps.push(Step::agent("Agent", "", ""));
                    flow
                } else {
                    Workflow::engineering()
                };
                flow.name = unique_name(&flow.name, &self.snapshot.workflows);
                self.wf.open(flow.clone());
                return self.apply(Command::SaveWorkflow(flow));
            }
            Msg::Save => {
                if let Some(flow) = self.wf.draft.clone() {
                    self.wf.dirty = false;
                    return self.apply(Command::SaveWorkflow(flow));
                }
            }
            Msg::Revert => {
                if let Some(id) = self.wf.draft.as_ref().map(|w| w.id)
                    && let Some(saved) = self.snapshot.workflows.iter().find(|w| w.id == id)
                {
                    self.wf.open(saved.clone());
                }
            }
            Msg::Delete => {
                if let Some(flow) = self.wf.draft.take() {
                    self.wf.step = None;
                    self.wf.dirty = false;
                    return self.apply(Command::DeleteWorkflow(flow.id));
                }
            }
            Msg::Name(name) => {
                if let Some(flow) = self.wf.draft.as_mut() {
                    flow.name = name;
                    self.wf.dirty = true;
                }
            }
            Msg::SelectStep(index) => {
                if self
                    .wf
                    .draft
                    .as_ref()
                    .is_some_and(|w| index < w.steps.len())
                {
                    self.wf.step = Some(index);
                    self.wf.load_editors();
                }
            }
            Msg::AddStep(kind) => {
                let Some(flow) = self.wf.draft.as_mut() else {
                    return Task::none();
                };
                let step = match kind {
                    StepKind::Agent => Step::agent("Agent", "", ""),
                    StepKind::Confirm => {
                        // After a CodeRabbit step the natural thing to review is its findings.
                        let after_review = self
                            .wf
                            .step
                            .and_then(|i| flow.steps.get(i))
                            .is_some_and(|s| s.kind == StepKind::Tool && s.name == "CodeRabbit");
                        Step::confirm_of(
                            if after_review {
                                ConfirmView::Findings
                            } else {
                                ConfirmView::Summary
                            },
                            "Continue to the next step?",
                        )
                    }
                    StepKind::Tool => Step::tool("Tool", ""),
                };
                let at = self.wf.step.map_or(flow.steps.len(), |i| i + 1);
                flow.steps.insert(at, step);
                self.wf.step = Some(at);
                self.wf.dirty = true;
                self.wf.load_editors();
            }
            Msg::AddCodeRabbit => {
                let Some(flow) = self.wf.draft.as_mut() else {
                    return Task::none();
                };
                let at = self.wf.step.map_or(flow.steps.len(), |i| i + 1);
                flow.steps.insert(at, Step::coderabbit());
                self.wf.step = Some(at);
                self.wf.dirty = true;
                self.wf.load_editors();
            }
            Msg::ConfirmView(view) => self.edit_step(|step| step.confirm = view),
            Msg::RemoveStep => {
                if let (Some(flow), Some(at)) = (self.wf.draft.as_mut(), self.wf.step) {
                    flow.steps.remove(at);
                    self.wf.step = flow.steps.len().checked_sub(1).map(|last| at.min(last));
                    self.wf.dirty = true;
                    self.wf.load_editors();
                }
            }
            Msg::MoveStep(by) => {
                if let (Some(flow), Some(at)) = (self.wf.draft.as_mut(), self.wf.step) {
                    let to = at as i32 + by;
                    if (0..flow.steps.len() as i32).contains(&to) {
                        flow.steps.swap(at, to as usize);
                        self.wf.step = Some(to as usize);
                        self.wf.dirty = true;
                    }
                }
            }
            Msg::Field(field, value) => self.set_field(field, value),
            Msg::PromptEdit(action) => {
                let edit = action.is_edit();
                self.wf.prompt_ed.perform(action);
                if edit {
                    let text = self.wf.prompt_ed.text().trim_end_matches('\n').to_owned();
                    self.set_field(Field::Prompt, text);
                }
            }
            Msg::SystemEdit(action) => {
                let edit = action.is_edit();
                self.wf.system_ed.perform(action);
                if edit {
                    let text = self.wf.system_ed.text().trim_end_matches('\n').to_owned();
                    if let Some(step) = self.wf.step_mut() {
                        step.system_prompt = text;
                        self.wf.dirty = true;
                    }
                }
            }
            Msg::ToggleSkill(id) => self.edit_step(|s| toggle(&mut s.skill_ids, &id)),
            Msg::StepAgent(id) => self.edit_step(|s| s.agent_id = id),
            Msg::ToggleMcp(name) => self.edit_step(|s| toggle(&mut s.mcp_servers, &name)),
            Msg::DisableSkills(on) => self.edit_step(|s| s.disable_skills = on),
            Msg::LeanContext(on) => self.edit_step(|s| s.lean_context = on),
            Msg::OpenHistory(id) => {
                let Some(record) = self
                    .snapshot
                    .workflow_runs
                    .iter()
                    .find(|r| r.id == id)
                    .cloned()
                else {
                    return Task::none();
                };
                let first = (0..record.states.len())
                    .rev()
                    .find(|&i| record.states[i] != StepState::Pending)
                    .unwrap_or(0);
                return self.open_history(record, first, false);
            }
            Msg::HistoryStep(index) => {
                let Some(h) = self.wf.history.as_ref() else {
                    return Task::none();
                };
                if index < h.record.workflow.steps.len() {
                    let (record, live) = (h.record.clone(), h.live);
                    return self.open_history(record, index, live);
                }
            }
            Msg::ShowStep(index) => {
                // A finished step whose terminal is gone (a gate, or after a restart) shows what
                // it saved.
                if let Some(run) = self.wf.run.as_ref()
                    && !run.terminals.contains_key(&index)
                    && run.record.states.get(index) == Some(&StepState::Done)
                {
                    let record = run.record.clone();
                    return self.open_history(record, index, true);
                }
                if let Some(run) = self.wf.run.as_mut()
                    && run.terminals.contains_key(&index)
                {
                    run.shown = index;
                    // At a gate, picking a step's tab means looking at its chat.
                    run.peek = run.gate.is_some();
                    let id = run.terminals[&index].widget_id().clone();
                    return TerminalView::focus(id);
                }
                if self.wf.run.is_none() {
                    return self.edit(Msg::SelectStep(index));
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn edit_step(&mut self, change: impl FnOnce(&mut Step)) {
        if let Some(step) = self.wf.step_mut() {
            change(step);
            self.wf.dirty = true;
        }
    }

    fn set_field(&mut self, field: Field, value: String) {
        self.edit_step(|step| match field {
            Field::Name => step.name = value,
            Field::Prompt => step.prompt = value,
            Field::Command => step.command = value,
            Field::Model => step.model = value,
            Field::PermissionMode => {
                step.permission_mode = if value == "default" {
                    String::new()
                } else {
                    value
                };
            }
            Field::AllowedTools => step.allowed_tools = value,
            Field::DisallowedTools => step.disallowed_tools = value,
            Field::PluginDirs => step.plugin_dirs = launcher::split_list(&value),
            Field::AddDirs => step.add_dirs = launcher::split_list(&value),
            Field::ExtraArgs => step.extra_args = value,
        });
    }

    fn gate_body_mut(&mut self) -> Option<&mut GateBody> {
        self.wf
            .run
            .as_mut()
            .and_then(|r| r.gate.as_mut())
            .map(|g| &mut g.body)
    }

    // ---- running ----

    fn start_run(&mut self) -> Task<Message> {
        let Some((record, place)) = self.begin_run() else {
            return Task::none();
        };
        // The run is followed on the Runs page; a start that cannot begin stays here with its error.
        self.page = Page::Runs;
        self.wf.history = None;
        self.show_workflow = true;
        let (dir, worktree, branch) = (
            record.dir.clone(),
            record.worktree.clone(),
            record.branch.clone(),
        );
        let extra_places = std::mem::take(&mut self.wf.extra_places);
        let brief_files = std::mem::take(&mut self.wf.brief_files);
        let (cwd, in_place) = (
            record.workdir.clone().unwrap_or_else(|| worktree.clone()),
            record.in_place,
        );
        Task::perform(
            async move {
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
                let prepared =
                    prepare_with_extras(&place, &extra_places, &worktree, &branch, &dir).await?;
                copy_briefs(&brief_files, &cwd, in_place)?;
                Ok(prepared)
            },
            move |result| Message::Workflow(Msg::Started(Box::new(record.clone()), result)),
        )
    }

    /// Checks everything a run needs and builds its record and the place it will work in. The
    /// working copy itself is created next, asynchronously.
    pub(crate) fn begin_run(&mut self) -> Option<(WorkflowRun, place::Place)> {
        if self.wf.run.is_some() || self.wf.starting {
            return None;
        }
        let flow = self.wf.draft.clone()?;
        let problem = if self.wf.dirty {
            Some("Save your changes before running.")
        } else if flow.steps.is_empty() {
            Some("This workflow has no steps.")
        } else if self.wf.task.trim().is_empty() {
            Some("Describe what the workflow should work on.")
        } else {
            None
        };
        if let Some(problem) = problem {
            self.wf.error = problem.into();
            return None;
        }
        let issue = self
            .wf
            .issue
            .and_then(|id| self.snapshot.issues.iter().find(|i| i.id == id))
            .cloned();
        let project = issue
            .as_ref()
            .map(|i| i.project_id)
            .or(self.project)
            .and_then(|id| self.snapshot.projects.iter().find(|p| p.id == id))
            .or_else(|| self.snapshot.projects.first());
        let Some(project) = project else {
            self.wf.error = "Create a project first (Projects page).".into();
            return None;
        };
        // A task names its own folders; a run with no task works where the project defaults to.
        let (resource_id, extra_ids) = match &issue {
            Some(issue) => self.issue_places(issue),
            None => (self.default_place(project.id), vec![]),
        };
        let project_id = project.id;
        let main_title = project
            .resources
            .iter()
            .find(|r| Some(r.id) == resource_id)
            .map(|r| r.title.clone())
            .unwrap_or_default();
        let place = match place::resolve(project, resource_id, self.engine.root()) {
            Ok(place) => place,
            Err(error) => {
                self.wf.error = error.0;
                return None;
            }
        };
        let extra_places =
            match place::resolve_extras(project, &extra_ids, resource_id, self.engine.root()) {
                Ok(places) => places,
                Err(error) => {
                    self.wf.error = error.0;
                    return None;
                }
            };
        let direct = std::iter::once(&place).chain(extra_places.iter().map(|e| &e.place));
        for place in direct {
            if let place::Place::InPlace(path) = place
                && self.folder_busy(path)
            {
                self.wf.error = format!(
                    "Another run is already editing that folder directly ({}); wait for it or stop it.",
                    path.display()
                );
                return None;
            }
        }
        let mut record = WorkflowRun::new(
            flow,
            project_id,
            self.wf.task.trim().to_owned(),
            PathBuf::new(),
            PathBuf::new(),
            String::new(),
        );
        let root = self
            .engine
            .root()
            .join("workflow-runs")
            .join(record.id.to_string());
        record.worktree = root.join("worktree");
        record.dir = root;
        record.branch = format!("wise/wf-{}", &record.id.to_string()[..8]);
        record.resource_id = resource_id;
        record.main_title = main_title;
        match &place {
            place::Place::Isolated { inside, .. } if !inside.as_os_str().is_empty() => {
                record.workdir = Some(record.worktree.join(inside));
            }
            place::Place::InPlace(path) => {
                record.worktree = path.clone();
                record.branch.clear();
                record.in_place = true;
            }
            _ => {}
        }
        // Attached files are copied beside the notes, where the agents can read them.
        let target = notes_dir_of(&record).join("attachments");
        let attached = self
            .snapshot
            .attachments
            .iter()
            .filter(|a| Some(a.issue_id) == issue.as_ref().map(|i| i.id));
        self.wf.brief_files = vec![];
        for file in attached {
            let name = Path::new(&file.name)
                .file_name()
                .map_or_else(|| file.id.to_string(), |n| n.to_string_lossy().into_owned());
            let mut to = target.join(&name);
            if self.wf.brief_files.iter().any(|(_, t)| *t == to) {
                to = target.join(format!("{}-{name}", file.id));
            }
            self.wf.brief_files.push((file.path.clone(), to));
        }
        if !self.wf.brief_files.is_empty() {
            record
                .task
                .push_str("\n\nFiles attached to this task (read-only copies):\n");
            for (_, to) in &self.wf.brief_files {
                record.task.push_str(&format!("- {}\n", to.display()));
            }
        }
        self.wf.starting = true;
        self.wf.error.clear();
        self.wf.extra_places = extra_places;
        Some((record, place))
    }

    fn on_started(
        &mut self,
        mut record: WorkflowRun,
        result: Result<(String, Vec<RunExtra>), String>,
    ) -> Task<Message> {
        self.wf.starting = false;
        match result {
            Ok((base, extras)) => {
                record.base = base;
                record.extras = extras;
            }
            Err(error) => {
                self.wf.error = format!("Could not prepare the working folder: {error}");
                // Back where the error is shown.
                self.show_workflow = false;
                self.page = Page::Workflows;
                return Task::none();
            }
        }
        self.wf.run = Some(ActiveRun {
            record: record.clone(),
            terminals: HashMap::new(),
            ended: HashSet::new(),
            closing: HashSet::new(),
            shown: 0,
            sessions: HashMap::new(),
            gate: None,
            peek: false,
        });
        self.after_change()
    }

    /// Starts the terminal for the run's current step, if it is an agent or a tool.
    fn launch_current(&mut self, resume: bool) -> Task<Message> {
        let Some(run) = self.wf.run.as_ref() else {
            return Task::none();
        };
        let index = run.record.current;
        let Some(mut step) = run.record.current_step().cloned() else {
            return Task::none();
        };
        if step.kind == StepKind::Confirm || run.record.state != WorkflowRunState::Running {
            return Task::none();
        }
        let config = read_claude_config();
        let mut claude = self.wf.claude.clone().unwrap_or_else(claude_executable);
        // Set when the step's agent is a Codex one: the program to start in place of `claude`.
        let mut codex: Option<String> = None;
        if let (StepKind::Agent, Some(id)) = (step.kind, step.agent_id) {
            let Some(agent) = self.snapshot.agents.iter().find(|a| a.id == id) else {
                return self.fail_current(format!(
                    "The agent chosen for \"{}\" no longer exists. Pick another in the workflow editor.",
                    step.name
                ));
            };
            step = launcher::with_agent(&step, agent);
            match (agent.provider, agent.program()) {
                (wise_domain::Provider::Codex, exe) => codex = Some(exe.to_owned()),
                // The bare name keeps the program already chosen above.
                (_, "" | "claude") => {}
                (_, exe) => claude = exe.to_owned(),
            }
        }
        // Reopen the step's earlier conversation when there is one; otherwise start a new one.
        let earlier = run.sessions.get(&index).copied();
        let resume = resume && earlier.is_some();
        let session = if resume {
            earlier
        } else {
            Some(Uuid::new_v4())
        };
        let launch = {
            let run = &run.record;
            let cwd = run.workdir.clone().unwrap_or_else(|| run.worktree.clone());
            let notes = notes_dir_of(run);
            // A skipped agent left no notes, so it is not the result to build on.
            let previous = (0..index).rev().find(|&i| {
                run.workflow.steps[i].kind == StepKind::Agent
                    && run.states[i] == StepState::Done
                    && launcher::notes_file(&notes, i, &run.workflow.steps[i].name).exists()
            });
            // The comments chosen at the closest Findings gate the user approved.
            // Only the agent right after that gate gets it: stop at the first earlier agent, or a
            // later step (such as the pull request) would be told to fix only those comments.
            let review = (0..index)
                .rev()
                .take_while(|&i| run.workflow.steps[i].kind != StepKind::Agent)
                .find(|&i| {
                    run.workflow.steps[i].kind == StepKind::Confirm
                        && run.workflow.steps[i].confirm == ConfirmView::Findings
                        && run.states[i] == StepState::Done
                })
                .map(|i| selection_file(run, i))
                .filter(|path| path.exists());
            let approved = |from: usize| {
                (from + 1..index).any(|i| {
                    run.workflow.steps[i].kind == StepKind::Confirm
                        && run.states[i] == StepState::Done
                })
            };
            if step.kind == StepKind::Agent {
                let prepared = if run.in_place {
                    std::fs::create_dir_all(&notes)
                } else {
                    launcher::prepare_notes_dir(&cwd)
                };
                if let Err(error) = prepared {
                    return self
                        .fail_current(format!("Could not prepare the notes folder: {error}"));
                }
            }
            launcher::clear_markers(&run.dir, index);
            let context = launcher::Context {
                claude: &claude,
                run_dir: &run.dir,
                worktree: &cwd,
                branch: &run.branch,
                in_place: run.in_place,
                notes: &notes,
                index,
                task: &run.task,
                skills: &self.snapshot.skills,
                claude_config: config.as_ref(),
                session,
                resume,
                base: &run.base,
                extras: &run.extras,
                main_title: &run.main_title,
                review: review.as_deref(),
                previous: previous.map(|i| (i, run.workflow.steps[i].name.as_str(), approved(i))),
            };
            match step.kind {
                StepKind::Agent => match &codex {
                    Some(program) => {
                        let home = std::env::var_os("CODEX_HOME")
                            .map(PathBuf::from)
                            .or_else(|| {
                                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex"))
                            })
                            .unwrap_or_default();
                        launcher::codex_launch(&step, &context, program, &home)
                    }
                    None => launcher::claude_launch(&step, &context),
                },
                _ => Ok(launcher::tool_launch(&step, &context)),
            }
        };
        let terminal = launch
            .map_err(|e| e.0)
            .and_then(|launch| self.new_terminal(&launch));
        let Some(run) = self.wf.run.as_mut() else {
            return Task::none();
        };
        match terminal {
            Ok(term) => {
                let focus = TerminalView::focus(term.widget_id().clone());
                run.ended.remove(&index);
                run.closing.remove(&index);
                run.terminals.insert(index, term);
                if let (StepKind::Agent, Some(id)) = (step.kind, session) {
                    run.sessions.insert(index, id);
                }
                run.shown = index;
                run.peek = false;
                focus
            }
            Err(error) => {
                run.record
                    .fail(format!("Could not start \"{}\": {error}", step.name));
                Task::none()
            }
        }
    }

    fn fail_current(&mut self, message: String) -> Task<Message> {
        if let Some(run) = self.wf.run.as_mut() {
            run.record.fail(message);
        }
        Task::none()
    }

    fn new_terminal(&mut self, launch: &launcher::Launch) -> Result<Terminal, String> {
        self.wf.next_terminal += 1;
        crate::sessions::spawn_terminal(self.wf.next_terminal, launch)
    }

    fn on_terminal_event(&mut self, event: iced_term::Event) -> Task<Message> {
        let iced_term::Event::BackendCall(id, command) = event;
        let Some(run) = self.wf.run.as_mut() else {
            return Task::none();
        };
        let Some(index) = run
            .terminals
            .iter()
            .find_map(|(i, t)| (t.id == id).then_some(*i))
        else {
            return Task::none();
        };
        let action = run
            .terminals
            .get_mut(&index)
            .map(|t| t.handle(TermCommand::ProxyToBackend(command)));
        if action == Some(iced_term::actions::Action::Shutdown) {
            run.ended.insert(index);
            // A process that ends while its step is still open, without leaving its marker, died.
            let open = run.record.state == WorkflowRunState::Running
                && run.record.current == index
                && run.record.states[index] == StepState::Running
                && !run.closing.contains(&index);
            if open && !finished_marker(&run.record, index) {
                let name = run.record.workflow.steps[index].name.clone();
                run.record
                    .fail(format!("\"{name}\" exited before it finished."));
                let record = run.record.clone();
                return self.save_quietly(Command::SaveWorkflowRun(record));
            }
        }
        Task::none()
    }

    /// Looks for the marker the current step leaves when it finishes.
    fn poll_run(&mut self) -> Task<Message> {
        let Some(run) = self.wf.run.as_mut() else {
            return Task::none();
        };
        let record = &mut run.record;
        if record.state != WorkflowRunState::Running
            || record.states.get(record.current) != Some(&StepState::Running)
        {
            return Task::none();
        }
        let index = record.current;
        let kind = record.workflow.steps[index].kind;
        let changed = match kind {
            StepKind::Agent if launcher::stop_marker(&record.dir, index).exists() => {
                record.step_succeeded()
            }
            StepKind::Tool => match launcher::exit_code(&record.dir, index) {
                Some(0) => record.step_succeeded(),
                Some(code) => {
                    let name = record.workflow.steps[index].name.clone();
                    record.fail(format!("\"{name}\" exited with code {code}."));
                    true
                }
                None => false,
            },
            _ => false,
        };
        if changed {
            return self.after_change();
        }
        Task::none()
    }

    fn control_run(&mut self, message: Msg) -> Task<Message> {
        let Some(run) = self.wf.run.as_mut() else {
            return Task::none();
        };
        let mut relaunch = false;
        let mut resume = false;
        let changed = match message {
            Msg::Approve => match save_edits(run) {
                Ok(()) => {
                    let nothing = nothing_to_fix(run);
                    let approved = run.record.approve();
                    if approved && nothing {
                        run.record.skip_agent_and_gate();
                    }
                    approved
                }
                Err(error) => {
                    self.wf.error = error;
                    false
                }
            },
            Msg::Changes => match save_edits(run).map(|()| run.record.request_changes()) {
                Err(error) => {
                    self.wf.error = error;
                    false
                }
                Ok(Some(back)) => {
                    launcher::clear_markers(&run.record.dir, back);
                    run.closing.remove(&back);
                    run.shown = back;
                    run.peek = false;
                    // Its terminal is gone: reopen the same conversation rather than leave a dead tab.
                    relaunch = run.ended.contains(&back) || !run.terminals.contains_key(&back);
                    resume = relaunch;
                    true
                }
                Ok(None) => {
                    self.wf.error = "There is no earlier agent step to send back.".into();
                    false
                }
            },
            Msg::Retry => {
                relaunch = true;
                run.record.retry()
            }
            Msg::Skip => run.record.skip_failed(),
            Msg::Stop => {
                run.record.cancel();
                run.terminals.clear();
                true
            }
            Msg::Close => {
                if run.record.state.terminal() {
                    self.wf.run = None;
                    self.show_workflow = false;
                }
                false
            }
            _ => false,
        };
        if !changed {
            return Task::none();
        }
        let launched = if relaunch {
            self.launch_current(resume)
        } else {
            Task::none()
        };
        Task::batch([launched, self.after_change()])
    }

    /// True when the run moved to an agent or tool step that has no terminal yet.
    fn needs_terminal(&self) -> bool {
        self.wf.run.as_ref().is_some_and(|run| {
            let r = &run.record;
            r.state == WorkflowRunState::Running
                && r.states.get(r.current) == Some(&StepState::Running)
                && !run.terminals.contains_key(&r.current)
        })
    }

    /// After any change of the run: start a terminal if the new step needs one, tidy finished
    /// agents, show the right terminal, and persist.
    fn after_change(&mut self) -> Task<Message> {
        if let Some(run) = self.wf.run.as_mut() {
            skip_empty_review(run);
        }
        let launched = if self.needs_terminal() {
            self.launch_current(false)
        } else {
            Task::none()
        };
        let Some(run) = self.wf.run.as_mut() else {
            return launched;
        };
        close_finished_agents(run);
        let diff_request = refresh_gate(run);
        let current = run.record.current;
        let on_screen = run
            .record
            .current_step()
            .is_some_and(|step| step.kind != StepKind::Confirm);
        if on_screen && run.terminals.contains_key(&current) {
            run.shown = current;
        }
        let record = run.record.clone();
        let diff = diff_request.map_or_else(Task::none, |request| {
            Task::perform(load_diff(request), |(step, result)| {
                Message::Workflow(Msg::DiffLoaded(step, result))
            })
        });
        Task::batch([
            launched,
            diff,
            self.save_quietly(Command::SaveWorkflowRun(record)),
        ])
    }
}

/// True at a Findings gate where no review comment is ticked, so the fix step has nothing to do.
fn nothing_to_fix(run: &ActiveRun) -> bool {
    match run.gate.as_ref().map(|g| &g.body) {
        Some(GateBody::Findings(state)) => !state.checked.iter().any(|on| *on),
        _ => false,
    }
}

/// A review that found nothing needs no choosing and no fixing: passes its Findings gate and the
/// fix step after it. A review whose output is missing is left for the user.
fn skip_empty_review(run: &mut ActiveRun) {
    let record = &run.record;
    let current = record.current;
    let at_findings = record.state == WorkflowRunState::Running
        && record.states.get(current) == Some(&StepState::Waiting)
        && record.workflow.steps[current].confirm == ConfirmView::Findings;
    if !at_findings {
        return;
    }
    let (_, body) = findings_body(record, current);
    if matches!(&body, GateBody::Findings(f) if !f.missing && f.review.findings.is_empty())
        && run.record.approve()
    {
        run.record.skip_agent_and_gate();
    }
}

/// The most a gate shows of an agent's written result.
const SUMMARY_LIMIT: u64 = 200_000;

/// Where a run's agents leave their hand-off notes: inside the working copy, or beside the run
/// when the steps edit the user's own folder.
fn notes_dir_of(run: &WorkflowRun) -> PathBuf {
    if run.in_place {
        run.dir.join("notes")
    } else {
        launcher::notes_dir(run.workdir.as_ref().unwrap_or(&run.worktree))
    }
}

fn read_summary(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(SUMMARY_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if bytes.len() as u64 >= SUMMARY_LIMIT {
        text.push_str("\n\n*[Shortened: the file is longer than this view shows.]*");
    }
    (!text.trim().is_empty()).then_some(text)
}

/// The most a findings file is read from.
const REVIEW_LIMIT: u64 = 4_000_000;

fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// Where the user's chosen review comments are written for the next agent.
fn selection_file(record: &WorkflowRun, gate_step: usize) -> PathBuf {
    launcher::notes_file(&notes_dir_of(record), gate_step, "review-selection")
}

fn summary_body(record: &WorkflowRun, from: usize) -> GateBody {
    let name = &record.workflow.steps[from].name;
    let path = launcher::notes_file(&notes_dir_of(record), from, name);
    let text = read_summary(&path);
    GateBody::Summary(SummaryState {
        editor: text_editor::Content::with_text(text.as_deref().unwrap_or("")),
        items: vec![],
        preview: false,
        path,
        text,
    })
}

fn findings_body(record: &WorkflowRun, gate: usize) -> (String, GateBody) {
    let source = (0..gate)
        .rev()
        .find(|&i| record.workflow.steps[i].kind == StepKind::Tool);
    let output =
        source.and_then(|i| read_limited(&launcher::output_file(&record.dir, i), REVIEW_LIMIT));
    let name = source.map_or("CodeRabbit".to_owned(), |i| {
        record.workflow.steps[i].name.clone()
    });
    let review = output
        .as_deref()
        .map(|bytes| review::parse(&String::from_utf8_lossy(bytes)))
        .unwrap_or_default();
    let checked = vec![true; review.findings.len()];
    let edits = review
        .findings
        .iter()
        .map(|f| text_editor::Content::with_text(&f.comment))
        .collect();
    let missing = output.is_none();
    (
        name,
        GateBody::Findings(FindingsState {
            review,
            edits,
            checked,
            missing,
        }),
    )
}

/// Copies the task's attached files into the run's notes folder.
fn copy_briefs(files: &[(PathBuf, PathBuf)], cwd: &Path, in_place: bool) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    if !in_place {
        launcher::prepare_notes_dir(cwd).map_err(|e| e.to_string())?;
    }
    for (from, to) in files {
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::copy(from, to)
            .map_err(|e| format!("Could not copy the attached file {}: {e}", from.display()))?;
    }
    Ok(())
}

/// Makes the main working copy and each extra folder's, and returns the main one's starting commit
/// and the extras.
async fn prepare_with_extras(
    place: &place::Place,
    extra_places: &[place::ExtraPlace],
    worktree: &std::path::Path,
    branch: &str,
    dir: &std::path::Path,
) -> Result<(String, Vec<RunExtra>), String> {
    let base = prepare_place(place, worktree, branch).await?;
    let extras = place::prepare_extras(
        extra_places,
        &dir.join("extras"),
        (!branch.is_empty()).then_some(branch),
    )
    .await
    .map_err(|e| e.0)?;
    Ok((base, extras))
}

/// Loads what an open confirm gate shows, and forgets it once the gate is no longer open. A Diff
/// gate also returns the request to read the changes, which the caller runs.
fn refresh_gate(run: &mut ActiveRun) -> Option<DiffRequest> {
    let record = &run.record;
    let current = record.current;
    let open = record.state == WorkflowRunState::Running
        && record.states.get(current) == Some(&StepState::Waiting);
    if !open {
        run.gate = None;
        run.peek = false;
        return None;
    }
    if run.gate.as_ref().is_some_and(|g| g.step == current) {
        return None;
    }
    run.peek = false;
    let view = record.workflow.steps[current].confirm;
    let agent = (0..current)
        .rev()
        .find(|&i| record.workflow.steps[i].kind == StepKind::Agent);
    let mut request = None;
    run.gate = match (view, agent) {
        (ConfirmView::Findings, _) => {
            let (name, body) = findings_body(record, current);
            Some(Gate {
                step: current,
                name,
                body,
            })
        }
        (ConfirmView::Diff, _) => {
            let has_copy = !record.base.is_empty() || record.extras.iter().any(|e| !e.in_place);
            let status = if !has_copy {
                DiffStatus::Failed(
                    "This folder has no Git history, so there is no diff to show.".into(),
                )
            } else {
                request = Some(DiffRequest {
                    step: current,
                    worktree: record.worktree.clone(),
                    base: record.base.clone(),
                    extras: record.extras.clone(),
                    main_title: record.main_title.clone(),
                });
                DiffStatus::Loading
            };
            Some(Gate {
                step: current,
                name: agent.map_or("the run".into(), |i| record.workflow.steps[i].name.clone()),
                body: GateBody::Diff(DiffState {
                    status,
                    files: vec![],
                    places: vec![],
                    selected: 0,
                }),
            })
        }
        (ConfirmView::Summary, Some(from)) => Some(Gate {
            step: current,
            name: record.workflow.steps[from].name.clone(),
            body: summary_body(record, from),
        }),
        (ConfirmView::Summary, None) => None,
    };
    request
}

/// What step `step` of a past run left behind, and the diff to load when it is a Diff gate.
fn history_body(record: &WorkflowRun, step: usize) -> (HistoryBody, Option<DiffRequest>) {
    let steps = &record.workflow.steps;
    let note = |from: usize| {
        let path = launcher::notes_file(&notes_dir_of(record), from, &steps[from].name);
        read_summary(&path).map_or_else(
            || HistoryBody::Empty(format!("\"{}\" saved no written result.", steps[from].name)),
            |t| HistoryBody::Note(markdown::parse(&t).collect()),
        )
    };
    let saved = |path: PathBuf, none: &str| {
        read_summary(&path).map_or_else(|| HistoryBody::Empty(none.into()), HistoryBody::Output)
    };
    match steps[step].kind {
        StepKind::Agent => (note(step), None),
        StepKind::Tool => {
            // What the command saved itself, or else the copy of its terminal output.
            let own = launcher::output_file(&record.dir, step);
            let path = if own.exists() {
                own
            } else {
                own.with_extension("log")
            };
            let body = match saved(path, "This step saved no output.") {
                HistoryBody::Output(text) => {
                    HistoryBody::Output(wise_domain::review::readable(&text).unwrap_or(text))
                }
                other => other,
            };
            (body, None)
        }
        StepKind::Confirm => match steps[step].confirm {
            ConfirmView::Summary => {
                let agent = (0..step).rev().find(|&i| steps[i].kind == StepKind::Agent);
                (
                    agent.map_or_else(
                        || HistoryBody::Empty("There is no agent step before this gate.".into()),
                        note,
                    ),
                    None,
                )
            }
            ConfirmView::Findings => (
                saved(
                    selection_file(record, step),
                    "No review comments were chosen at this gate.",
                ),
                None,
            ),
            ConfirmView::Diff => {
                let copied = !record.base.is_empty() || record.extras.iter().any(|e| !e.in_place);
                if copied && record.worktree.is_dir() {
                    (
                        HistoryBody::Diff(DiffState {
                            status: DiffStatus::Loading,
                            files: vec![],
                            places: vec![],
                            selected: 0,
                        }),
                        Some(DiffRequest {
                            step,
                            worktree: record.worktree.clone(),
                            base: record.base.clone(),
                            extras: record.extras.clone(),
                            main_title: record.main_title.clone(),
                        }),
                    )
                } else {
                    (
                        HistoryBody::Empty(
                            "The working copy is gone, or the folder had no Git history, so there is no diff to show."
                                .into(),
                        ),
                        None,
                    )
                }
            }
        },
    }
}

impl Wise {
    /// Opens `record` read-only at `step`; the live run, if any, is left untouched.
    fn open_history(&mut self, record: WorkflowRun, step: usize, live: bool) -> Task<Message> {
        let (body, request) = history_body(&record, step);
        self.wf.history = Some(History {
            record,
            shown: step,
            body,
            live,
        });
        self.show_workflow = true;
        self.page = crate::Page::Runs;
        request.map_or_else(Task::none, |request| {
            Task::perform(load_diff(request), |(step, result)| {
                Message::Workflow(Msg::DiffLoaded(step, result))
            })
        })
    }
}

/// Reads and parses the changes a Diff gate shows: the main folder's, then each extra folder's
/// that was copied (one edited directly has no starting commit to compare with).
async fn load_diff(request: DiffRequest) -> (usize, Result<LoadedDiff, String>) {
    async fn one(
        root: &Path,
        base: &str,
        prefix: Option<&str>,
        out: &mut LoadedDiff,
    ) -> Result<(), String> {
        let text = git::diff(root, base).await.map_err(|e| e.0)?;
        for mut file in diff::parse(&text) {
            out.places.push((root.to_path_buf(), root.join(&file.path)));
            if let Some(prefix) = prefix {
                file.path = format!("{prefix}/{}", file.path);
            }
            out.files.push(file);
        }
        Ok(())
    }
    let mut out = LoadedDiff {
        files: vec![],
        places: vec![],
    };
    let several = request.extras.iter().any(|e| !e.in_place);
    let main_title = if request.main_title.is_empty() {
        "main"
    } else {
        request.main_title.as_str()
    };
    let result = async {
        // A plain main folder has no starting commit, so only the copied folders show.
        if !request.base.is_empty() {
            one(
                &request.worktree,
                &request.base,
                several.then_some(main_title),
                &mut out,
            )
            .await?;
        }
        for extra in request.extras.iter().filter(|e| !e.in_place) {
            one(&extra.root, &extra.base, Some(&extra.title), &mut out).await?;
        }
        Ok(())
    }
    .await;
    (request.step, result.map(|()| out))
}

/// Saves what the user edited at the open gate, for the next agent: an edited summary goes back
/// to its notes file, and the ticked (and possibly reworded) review comments go to a selection
/// file. A code diff is read-only, so nothing happens at a diff gate.
fn save_edits(run: &ActiveRun) -> Result<(), String> {
    let Some(gate) = &run.gate else {
        return Ok(());
    };
    match &gate.body {
        GateBody::Summary(state) => {
            let now = state.edited();
            let changed = match &state.text {
                Some(before) => before.trim_end_matches('\n') != now,
                None => !now.is_empty(),
            };
            if !changed {
                return Ok(());
            }
            let dir = state.path.parent().ok_or("No notes folder")?;
            std::fs::create_dir_all(dir)
                .and_then(|()| std::fs::write(&state.path, format!("{now}\n")))
                .map_err(|e| format!("Could not save your edits: {e}"))
        }
        GateBody::Findings(state) => {
            let chosen: Vec<_> = state
                .review
                .findings
                .iter()
                .zip(&state.edits)
                .zip(&state.checked)
                .filter(|(_, on)| **on)
                .map(|((finding, edit), _)| {
                    let mut finding = finding.clone();
                    finding.comment = edit.text().trim().to_owned();
                    finding
                })
                .collect();
            let chosen: Vec<_> = chosen.iter().collect();
            let file = selection_file(&run.record, gate.step);
            let dir = file.parent().ok_or("No notes folder")?;
            if run.record.in_place {
                std::fs::create_dir_all(dir)
            } else {
                launcher::prepare_notes_dir(
                    run.record.workdir.as_ref().unwrap_or(&run.record.worktree),
                )
            }
            .and_then(|()| std::fs::write(&file, review::selection_text(&chosen)))
            .map_err(|e| format!("Could not save the chosen review comments: {e}"))
        }
        GateBody::Diff(_) => Ok(()),
    }
}

/// Shows `folder` in the desktop's file manager.
fn open_folder(folder: &Path) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    let mut child = std::process::Command::new(program)
        .arg(folder)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not open the folder with {program}: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Opens `file` (inside `folder`) in VS Code, or just the folder. `WISE_EDITOR` names another
/// program, which tests use.
pub(crate) fn open_in_editor(
    folder: &Path,
    file: Option<&Path>,
    custom: Option<&str>,
) -> Result<(), String> {
    // The path saved in Settings → Services, when there is one.
    let program = std::env::var_os("WISE_EDITOR")
        .unwrap_or_else(|| wise_runtime::connect::executable_for("code", custom).into());
    open_with(&program, folder, file)
}

fn open_with(program: &std::ffi::OsStr, folder: &Path, file: Option<&Path>) -> Result<(), String> {
    let mut command = std::process::Command::new(program);
    command.arg(folder);
    if let Some(file) = file {
        command.arg(file);
    }
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| {
            format!(
                "Could not start VS Code ({}): {e}. Install its `code` command, or set WISE_EDITOR.",
                program.to_string_lossy()
            )
        })?;
    // The launcher exits at once; reap it so it does not linger.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Did this step already finish? (A tool that exited, or an agent whose Stop hook fired.)
fn finished_marker(record: &WorkflowRun, index: usize) -> bool {
    match record.workflow.steps[index].kind {
        StepKind::Agent => launcher::stop_marker(&record.dir, index).exists(),
        StepKind::Tool => launcher::exit_code(&record.dir, index).is_some(),
        StepKind::Confirm => true,
    }
}

/// Asks `claude` to `/exit` once its step is done and the confirmation after it (if any) is
/// approved, so idle sessions do not pile up. Their output stays on screen.
fn close_finished_agents(run: &mut ActiveRun) {
    let steps = &run.record.workflow.steps;
    for index in 0..steps.len() {
        let done = run.record.states[index] == StepState::Done;
        let gate_open = steps.get(index + 1).is_some_and(|next| {
            next.kind == StepKind::Confirm && run.record.states[index + 1] != StepState::Done
        });
        if steps[index].kind != StepKind::Agent
            || !done
            || gate_open
            || run.ended.contains(&index)
            || !run.closing.insert(index)
        {
            continue;
        }
        if let Some(term) = run.terminals.get_mut(&index) {
            let _ = term.handle(TermCommand::ProxyToBackend(BackendCommand::Write(
                b"/exit\r".to_vec(),
            )));
        }
    }
}

fn unique_name(base: &str, existing: &[Workflow]) -> String {
    let taken = |name: &str| existing.iter().any(|w| w.name == name);
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| base.to_owned())
}

/// A list shown in a single text field.
pub fn list_text(items: &[String]) -> String {
    items.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray::TrayState;
    use crate::{Choice, Page};
    use wise_domain::{Resource, ResourceKind};

    /// A stand-in for the interactive `claude`: prints, runs its Stop hook, stays open.
    fn fake_claude() -> String {
        format!(
            "{}/../wise-runtime/tests/fixtures/fake-claude.sh",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A Wise with one project whose repository has a commit, and the stand-in `claude`.
    async fn harness() -> (tempfile::TempDir, Wise) {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init"]);
        std::fs::write(repo.join("readme.md"), "hi\n").unwrap();
        git(&repo, &["add", "."]);
        git(
            &repo,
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
        let engine =
            wise_runtime::Engine::open(tmp.path().join("data"), tokio::runtime::Handle::current())
                .unwrap();
        engine
            .execute(Command::CreateProject {
                name: "P".into(),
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
        let snapshot = engine.snapshot().await.unwrap();
        let (mut app, _) = Wise::boot(engine, TrayState::default(), false);
        app.polling = false;
        app.snapshot = snapshot;
        app.project = Some(project_id);
        app.wf.claude = Some(fake_claude());
        (tmp, app)
    }

    fn flow(steps: Vec<Step>) -> Workflow {
        let mut flow = Workflow::new("Test");
        flow.steps = steps;
        flow
    }

    /// Begins a run of `flow` and creates its worktree, as the async part of Start would.
    async fn start(app: &mut Wise, flow: Workflow) {
        app.wf.draft = Some(flow);
        app.wf.dirty = false;
        app.wf.task = "Add dark mode".into();
        let (record, place) = app.begin_run().expect("a run can begin");
        std::fs::create_dir_all(&record.dir).unwrap();
        let extras = std::mem::take(&mut app.wf.extra_places);
        let prepared = prepare_with_extras(
            &place,
            &extras,
            &record.worktree,
            &record.branch,
            &record.dir,
        )
        .await
        .unwrap();
        send(app, Msg::Started(Box::new(record), Ok(prepared)));
    }

    fn record(app: &Wise) -> &WorkflowRun {
        &app.wf.run.as_ref().expect("a run").record
    }

    /// Polls the run (as the timer subscription does) until `done` holds.
    async fn until(app: &mut Wise, what: &str, done: impl Fn(&Wise) -> bool) {
        for _ in 0..200 {
            send(app, Msg::Poll);
            if done(app) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "timed out waiting for: {what}; states {:?}",
            record(app).states
        );
    }

    /// Runs `update` as the real app does: outside any async context. iced_term's event proxy
    /// blocks on a channel, which tokio forbids inside a runtime worker.
    fn send(app: &mut Wise, msg: Msg) {
        tokio::task::block_in_place(|| {
            let _ = app.update(Message::Workflow(msg));
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_workflow_runs_agent_gate_agent_tool_in_real_terminals_and_completes() {
        let (_tmp, mut app) = harness().await;
        let steps = vec![
            Step::agent("Plan", "Write a plan.", "plan"),
            Step::confirm("Plan ok?"),
            Step::agent("Build", "Build it.", "acceptEdits"),
            Step::tool("Check", "true"),
        ];
        start(&mut app, flow(steps)).await;
        assert!(
            app.wf.run.as_ref().unwrap().terminals.contains_key(&0),
            "the plan agent has a terminal"
        );
        assert_eq!(record(&app).states[0], StepState::Running);

        until(&mut app, "the plan to stop and the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        assert_eq!(record(&app).states[0], StepState::Done);
        let dir = record(&app).dir.clone();
        assert!(
            launcher::stop_marker(&dir, 0).is_file(),
            "the Stop hook ran"
        );
        assert!(
            !app.wf.run.as_ref().unwrap().terminals.contains_key(&2),
            "nothing starts before approval"
        );
        assert!(
            !app.wf.run.as_ref().unwrap().closing.contains(&0),
            "the plan terminal stays open at the gate"
        );

        send(&mut app, Msg::Approve);
        assert_eq!(record(&app).current, 2);
        let run = app.wf.run.as_ref().unwrap();
        assert!(
            run.terminals.contains_key(&2),
            "the build agent starts at once"
        );
        assert!(
            run.closing.contains(&0),
            "the finished plan agent is asked to /exit"
        );
        assert_eq!(run.shown, 2, "the new terminal is shown");

        until(&mut app, "the whole workflow to complete", |a| {
            record(a).state == WorkflowRunState::Completed
        })
        .await;
        let record = record(&app);
        assert!(record.states.iter().all(|s| *s == StepState::Done));
        assert_eq!(launcher::exit_code(&record.dir, 3), Some(0), "the tool ran");
        assert!(record.finished_at.is_some());
        let branch = std::process::Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "HEAD"])
            .current_dir(&record.worktree)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&branch.stdout).trim(),
            record.branch
        );
        assert!(
            app.wf.run.as_ref().unwrap().closing.contains(&2),
            "the last agent is closed on completion"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn requesting_changes_returns_to_the_same_terminal_and_the_gate_reopens_after_it_stops() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let terminal_id = app.wf.run.as_ref().unwrap().terminals[&0].id;

        send(&mut app, Msg::Changes);
        let run = app.wf.run.as_ref().unwrap();
        assert_eq!(
            (run.record.current, run.record.states[0]),
            (0, StepState::Running)
        );
        assert_eq!(run.shown, 0);
        assert_eq!(
            run.terminals[&0].id, terminal_id,
            "the same session, not a new one"
        );
        assert!(
            !launcher::stop_marker(&run.record.dir, 0).exists(),
            "the old Stop is forgotten"
        );

        // The user types a follow-up in the terminal; Claude stops again.
        tokio::task::block_in_place(|| {
            let term = app.wf.run.as_mut().unwrap().terminals.get_mut(&0).unwrap();
            let _ = term.handle(TermCommand::ProxyToBackend(BackendCommand::Write(
                b"please also add tests\r".to_vec(),
            )));
        });
        until(&mut app, "the gate to reopen", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        assert_eq!(app.wf.run.as_ref().unwrap().terminals[&0].id, terminal_id);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_failing_tool_stops_the_run_and_can_be_retried_or_skipped() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::tool("Check", "echo nope; exit 3"),
                Step::tool("After", "true"),
            ]),
        )
        .await;
        until(&mut app, "the tool to fail", |a| {
            record(a).state == WorkflowRunState::Failed
        })
        .await;
        assert!(
            record(&app)
                .error
                .as_deref()
                .unwrap()
                .contains("exited with code 3")
        );
        assert_eq!(record(&app).states[0], StepState::Failed);
        let before = app.wf.run.as_ref().unwrap().terminals[&0].id;

        send(&mut app, Msg::Retry);
        assert_eq!(record(&app).state, WorkflowRunState::Running);
        assert_ne!(
            app.wf.run.as_ref().unwrap().terminals[&0].id,
            before,
            "a fresh terminal"
        );
        until(&mut app, "the retry to fail again", |a| {
            record(a).state == WorkflowRunState::Failed
        })
        .await;

        send(&mut app, Msg::Skip);
        assert_eq!(record(&app).current, 1);
        until(&mut app, "the next step to finish", |a| {
            record(a).state == WorkflowRunState::Completed
        })
        .await;
        assert_eq!(record(&app).states, [StepState::Done, StepState::Done]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_agent_that_exits_without_finishing_fails_the_step_but_one_that_finished_does_not() {
        let (_tmp, mut app) = harness().await;
        app.wf.claude = Some("/bin/true".into());
        start(&mut app, flow(vec![Step::agent("Plan", "p", "")])).await;
        let id = app.wf.run.as_ref().unwrap().terminals[&0].id;
        let exit = || {
            Msg::Term(iced_term::Event::BackendCall(
                id,
                BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Exit),
            ))
        };
        send(&mut app, exit());
        assert_eq!(record(&app).state, WorkflowRunState::Failed);
        assert!(
            record(&app)
                .error
                .as_deref()
                .unwrap()
                .contains("exited before it finished")
        );

        let (_tmp2, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let id = app.wf.run.as_ref().unwrap().terminals[&0].id;
        send(
            &mut app,
            Msg::Term(iced_term::Event::BackendCall(
                id,
                BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Exit),
            )),
        );
        assert_eq!(
            record(&app).state,
            WorkflowRunState::Running,
            "exiting after finishing is fine"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_missing_claude_fails_the_step_with_a_clear_error_instead_of_hanging() {
        let (_tmp, mut app) = harness().await;
        app.wf.claude = Some("/nonexistent/claude".into());
        start(&mut app, flow(vec![Step::agent("Plan", "p", "")])).await;
        assert_eq!(record(&app).state, WorkflowRunState::Failed);
        assert!(
            record(&app)
                .error
                .as_deref()
                .unwrap()
                .contains("Could not start \"Plan\"")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_cancels_the_run_and_closes_its_terminals_and_close_returns_to_the_editor() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        send(&mut app, Msg::Close);
        assert!(app.wf.run.is_some(), "an open run cannot be closed");
        send(&mut app, Msg::Stop);
        assert_eq!(record(&app).state, WorkflowRunState::Cancelled);
        assert!(app.wf.run.as_ref().unwrap().terminals.is_empty());
        send(&mut app, Msg::Close);
        assert!(app.wf.run.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn starting_needs_a_saved_workflow_and_a_task() {
        let (_tmp, mut app) = harness().await;
        app.wf.draft = Some(flow(vec![Step::agent("A", "p", "")]));
        app.wf.task = "  ".into();
        assert!(app.begin_run().is_none());
        assert!(app.wf.error.contains("Describe"));
        app.wf.task = "do it".into();
        app.wf.dirty = true;
        assert!(app.begin_run().is_none());
        assert!(app.wf.error.contains("Save"));
        app.wf.dirty = false;
        app.wf.draft = Some(flow(vec![]));
        assert!(app.begin_run().is_none());
        assert!(app.wf.error.contains("no steps"));
        assert!(!app.wf.starting && app.wf.run.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_second_start_while_one_is_being_prepared_is_ignored() {
        let (_tmp, mut app) = harness().await;
        app.wf.draft = Some(flow(vec![Step::agent("A", "p", "")]));
        app.wf.task = "do it".into();
        assert!(app.begin_run().is_some());
        assert!(app.wf.starting);
        assert!(app.begin_run().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn editing_the_chain_tracks_unsaved_changes_and_blocks_switching_workflows() {
        let (_tmp, mut app) = harness().await;
        send(&mut app, Msg::FromTemplate);
        let draft = app.wf.draft.clone().unwrap();
        assert_eq!(draft.steps.len(), 13);
        app.snapshot.workflows.push(draft.clone()); // what the reload after Applied provides
        assert!(!app.wf.dirty, "a new workflow is saved immediately");
        assert_eq!(app.wf.step, Some(0));

        send(&mut app, Msg::SelectStep(2));
        send(&mut app, Msg::Field(Field::PermissionMode, "plan".into()));
        assert!(app.wf.dirty);
        assert_eq!(app.wf.selected_step().unwrap().permission_mode, "plan");
        send(
            &mut app,
            Msg::Field(Field::PermissionMode, "default".into()),
        );
        assert_eq!(
            app.wf.selected_step().unwrap().permission_mode,
            "",
            "default means no flag"
        );
        send(&mut app, Msg::Field(Field::PluginDirs, " /a, /b ,".into()));
        assert_eq!(app.wf.selected_step().unwrap().plugin_dirs, ["/a", "/b"]);
        send(&mut app, Msg::ToggleMcp("github".into()));
        send(&mut app, Msg::DisableSkills(true));
        let step = app.wf.selected_step().unwrap();
        assert_eq!(step.mcp_servers, ["github"]);
        assert!(step.disable_skills);
        send(&mut app, Msg::ToggleMcp("github".into()));
        assert!(app.wf.selected_step().unwrap().mcp_servers.is_empty());

        let other = Workflow::new("Other");
        app.snapshot.workflows.push(other.clone());
        send(&mut app, Msg::Select(other.id));
        assert_eq!(
            app.wf.draft.as_ref().unwrap().id,
            draft.id,
            "switching is blocked while dirty"
        );
        assert!(app.wf.error.contains("Save or revert"));

        send(&mut app, Msg::Revert);
        assert!(!app.wf.dirty);
        send(&mut app, Msg::Select(other.id));
        assert_eq!(app.wf.draft.as_ref().unwrap().id, other.id);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn steps_can_be_added_after_the_selection_moved_and_removed() {
        let (_tmp, mut app) = harness().await;
        send(&mut app, Msg::New);
        assert_eq!(app.wf.draft.as_ref().unwrap().steps.len(), 1);
        send(&mut app, Msg::AddStep(StepKind::Confirm));
        send(&mut app, Msg::AddStep(StepKind::Tool));
        let kinds = |a: &Wise| -> Vec<StepKind> {
            a.wf.draft
                .as_ref()
                .unwrap()
                .steps
                .iter()
                .map(|s| s.kind)
                .collect()
        };
        assert_eq!(
            kinds(&app),
            [StepKind::Agent, StepKind::Confirm, StepKind::Tool]
        );
        assert_eq!(app.wf.step, Some(2), "the new step is selected");
        send(&mut app, Msg::MoveStep(-1));
        assert_eq!(
            kinds(&app),
            [StepKind::Agent, StepKind::Tool, StepKind::Confirm]
        );
        send(&mut app, Msg::MoveStep(5));
        assert_eq!(app.wf.step, Some(1), "moving past the end does nothing");
        send(&mut app, Msg::SelectStep(0));
        send(&mut app, Msg::MoveStep(-1));
        assert_eq!(app.wf.step, Some(0));
        send(&mut app, Msg::RemoveStep);
        assert_eq!(kinds(&app), [StepKind::Tool, StepKind::Confirm]);
        assert_eq!(app.wf.step, Some(0));
        send(&mut app, Msg::RemoveStep);
        send(&mut app, Msg::RemoveStep);
        assert!(app.wf.draft.as_ref().unwrap().steps.is_empty());
        assert_eq!(app.wf.step, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_workflow_keeps_wise_alive_on_close_and_quit_interrupts_it() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        assert!(
            app.has_background_work(),
            "the X button must not end a running workflow"
        );
        let _ = app.update(Message::Window(
            iced::window::Id::unique(),
            iced::window::Event::CloseRequested,
        ));
        assert!(
            !app.quitting,
            "no tray in tests, so it stays open and says why"
        );

        let stored =
            tokio::task::block_in_place(|| app.wf.interrupt_for_quit()).expect("it was running");
        assert_eq!(stored.state, WorkflowRunState::Interrupted);
        assert!(
            stored
                .error
                .as_deref()
                .unwrap()
                .contains("Nothing was rerun")
        );
        assert!(
            app.wf.run.as_ref().unwrap().terminals.is_empty(),
            "terminals are closed"
        );
        assert!(!app.has_background_work());
        assert!(
            app.wf.interrupt_for_quit().is_none(),
            "nothing left to interrupt"
        );
    }

    #[test]
    fn new_workflow_names_stay_unique() {
        let a = Workflow::new("Engineering");
        let b = Workflow::new("Engineering 2");
        assert_eq!(unique_name("Engineering", &[]), "Engineering");
        assert_eq!(
            unique_name("Engineering", std::slice::from_ref(&a)),
            "Engineering 2"
        );
        assert_eq!(unique_name("Engineering", &[a, b]), "Engineering 3");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_workflow_needs_no_repository_and_can_work_in_scratch_or_a_plain_folder() {
        let (tmp, mut app) = harness().await;
        app.wf.draft = Some(flow(vec![Step::agent("A", "p", "")]));
        app.wf.task = "write the brief".into();
        app.wf.dirty = false;

        // No folder at all: a private repository on its own branch.
        app.snapshot.projects[0].resources.clear();
        let (record, place) = app.begin_run().expect("no repository needed");
        assert_eq!(place, place::Place::Scratch);
        assert!(record.resource_id.is_none() && !record.in_place);
        std::fs::create_dir_all(&record.dir).unwrap();
        prepare_place(&place, &record.worktree, &record.branch)
            .await
            .unwrap();
        assert!(record.worktree.join(".git").exists());
        app.wf.starting = false;

        // A plain folder is edited directly, with no branch and nothing created in it.
        let plain = tmp.path().join("campaign");
        std::fs::create_dir(&plain).unwrap();
        let id = Uuid::new_v4();
        app.snapshot.projects[0].resources.push(Resource {
            id,
            title: "Campaign".into(),
            kind: ResourceKind::Folder,
            location: plain.display().to_string(),
        });
        let (record, place) = app.begin_run().expect("a plain folder works");
        assert_eq!(place, place::Place::InPlace(plain.clone()));
        assert!(record.in_place && record.branch.is_empty());
        assert_eq!(record.worktree, plain);
        prepare_place(&place, &record.worktree, &record.branch)
            .await
            .unwrap();
        assert_eq!(std::fs::read_dir(&plain).unwrap().count(), 0);
        app.wf.starting = false;

        // A folder that has since disappeared is reported, not guessed around.
        std::fs::remove_dir(&plain).unwrap();
        assert!(app.begin_run().is_none());
        assert!(app.wf.error.contains("is missing"), "{}", app.wf.error);
    }

    /// Gives the harness one issue and one saved one-step workflow, and selects both.
    async fn with_issue_and_saved_workflow(app: &mut Wise) -> Uuid {
        let project = app.snapshot.projects[0].id;
        app.engine
            .execute(Command::CreateIssue {
                project_id: project,
                title: "Write the launch brief".into(),
                description: "Two paragraphs".into(),
                due_at: None,
                remind_at: None,
                labels: vec![],
            })
            .await
            .unwrap();
        let saved = flow(vec![Step::agent("A", "p", "")]);
        let id = saved.id;
        app.engine
            .execute(Command::SaveWorkflow(saved))
            .await
            .unwrap();
        app.snapshot = app.engine.snapshot().await.unwrap();
        let issue = app.snapshot.issues[0].id;
        send_main(app, Message::SelectIssue(issue));
        send_main(
            app,
            Message::RunWorkflow(Choice {
                id,
                label: String::new(),
            }),
        );
        issue
    }

    fn send_main(app: &mut Wise, message: Message) {
        tokio::task::block_in_place(|| {
            let _ = app.update(message);
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn running_an_issue_as_a_workflow_opens_workflows_with_the_issue_and_its_own_folder() {
        let (tmp, mut app) = harness().await;
        with_issue_and_saved_workflow(&mut app).await;
        let plain = tmp.path().join("media");
        std::fs::create_dir(&plain).unwrap();
        let id = Uuid::new_v4();
        app.snapshot.projects[0].resources.push(Resource {
            id,
            title: "Media".into(),
            kind: ResourceKind::Folder,
            location: plain.display().to_string(),
        });
        // The folder is the task's own choice.
        let mut task = app.snapshot.issues[0].clone();
        task.resource_ids = vec![id];
        app.snapshot.issues[0] = task;
        send_main(&mut app, Message::StartWorkflow);
        assert_eq!(
            app.page,
            Page::Runs,
            "a started workflow is followed on the Runs page"
        );
        assert!(app.show_workflow);
        assert!(app.wf.starting, "{}", app.wf.error);
        assert!(app.wf.task.starts_with("Write the launch brief"));
        assert!(app.wf.task.contains("Two paragraphs"));
        assert_eq!(app.wf.issue, Some(app.snapshot.issues[0].id));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn running_an_issue_as_a_workflow_is_refused_when_it_would_lose_edits_or_overlap() {
        let (_tmp, mut app) = harness().await;
        with_issue_and_saved_workflow(&mut app).await;
        app.wf.dirty = true;
        send_main(&mut app, Message::StartWorkflow);
        assert!(app.error.contains("Save or revert"), "{}", app.error);
        assert!(!app.wf.starting);
        app.wf.dirty = false;
        app.wf.starting = true;
        app.error.clear();
        send_main(&mut app, Message::StartWorkflow);
        assert!(app.error.contains("already running"), "{}", app.error);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_workflow_will_not_edit_a_plain_folder_another_run_is_editing() {
        let (tmp, mut app) = harness().await;
        let plain = tmp.path().join("media");
        std::fs::create_dir(&plain).unwrap();
        let id = Uuid::new_v4();
        // The only folder, so the workflow works in it.
        app.snapshot.projects[0].resources.clear();
        app.snapshot.projects[0].resources.push(Resource {
            id,
            title: "Media".into(),
            kind: ResourceKind::Folder,
            location: plain.display().to_string(),
        });
        app.wf.draft = Some(flow(vec![Step::agent("A", "p", "")]));
        app.wf.task = "x".into();
        app.wf.dirty = false;
        app.snapshot.runs.push(wise_domain::Run {
            id: Uuid::new_v4(),
            issue_id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            provider: wise_domain::Provider::Fixture,
            state: wise_domain::RunState::Running,
            prompt: String::new(),
            worktree: plain.clone(),
            base_commit: String::new(),
            resource_id: Some(id),
            workdir: None,
            in_place: true,
            extras: vec![],
            started_at: chrono::Utc::now(),
            finished_at: None,
            session_id: None,
            error: None,
            input_tokens: 0,
            output_tokens: 0,
        });
        assert!(app.begin_run().is_none());
        assert!(app.wf.error.contains("already editing"), "{}", app.wf.error);
    }

    fn notes_of(app: &Wise, index: usize) -> PathBuf {
        let record = record(app);
        let name = &record.workflow.steps[index].name;
        launcher::notes_file(&notes_dir_of(record), index, name)
    }

    fn argv_log(app: &Wise, index: usize) -> String {
        std::fs::read_to_string(record(app).dir.join(format!("step-{index}.argv")))
            .unwrap_or_default()
    }

    fn type_into(app: &mut Wise, index: usize, text: &str) {
        tokio::task::block_in_place(|| {
            let term = app
                .wf
                .run
                .as_mut()
                .unwrap()
                .terminals
                .get_mut(&index)
                .unwrap();
            let _ = term.handle(TermCommand::ProxyToBackend(BackendCommand::Write(
                text.as_bytes().to_vec(),
            )));
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_gate_shows_the_written_result_of_the_agent_before_it_and_the_chat_on_request() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        std::fs::write(notes_of(&app, 0), "# The plan\n\n- add a switch\n").unwrap();
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let gate = app
            .wf
            .run
            .as_ref()
            .unwrap()
            .gate
            .as_ref()
            .expect("a gate to review");
        assert_eq!((gate.step, gate.name.as_str()), (1, "Plan"));
        let GateBody::Summary(state) = &gate.body else {
            panic!("a plain confirm shows the summary");
        };
        assert!(state.text.as_deref().unwrap().contains("add a switch"));
        assert!(
            state.editor.text().contains("add a switch"),
            "the result is editable text"
        );
        send(&mut app, Msg::SummaryPreview(true));
        let GateBody::Summary(state) = &app.wf.run.as_ref().unwrap().gate.as_ref().unwrap().body
        else {
            panic!("a summary");
        };
        assert!(!state.items.is_empty(), "the preview parses the Markdown");
        send(&mut app, Msg::SummaryPreview(false));
        assert!(!app.wf.run.as_ref().unwrap().peek, "the result comes first");
        app.page = Page::Runs;
        app.show_workflow = true;
        let _ = app.view();
        // The chat is one click away, and back.
        send(&mut app, Msg::Peek(true));
        assert!(app.wf.run.as_ref().unwrap().peek);
        let _ = app.view();
        send(&mut app, Msg::Peek(false));
        assert!(!app.wf.run.as_ref().unwrap().peek);
        // Approving moves on and forgets the gate.
        send(&mut app, Msg::Approve);
        assert!(app.wf.run.as_ref().unwrap().gate.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_gate_says_so_when_the_agent_wrote_no_result() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let gate = app.wf.run.as_ref().unwrap().gate.as_ref().unwrap();
        let GateBody::Summary(state) = &gate.body else {
            panic!("a plain confirm shows the summary");
        };
        assert!(state.text.is_none() && state.editor.text().trim().is_empty());
        app.page = Page::Runs;
        app.show_workflow = true;
        let _ = app.view();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn asking_for_changes_after_the_chat_ended_reopens_the_same_conversation() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let session = app.wf.run.as_ref().unwrap().sessions[&0];
        let first = argv_log(&app, 0);
        assert!(
            first.contains(&format!("--session-id\n{session}")),
            "{first}"
        );
        assert!(!first.contains("--resume"));

        // The user closed the chat before asking for changes.
        type_into(&mut app, 0, "/exit\r");
        tokio::time::sleep(Duration::from_millis(400)).await;
        let id = app.wf.run.as_ref().unwrap().terminals[&0].id;
        send(
            &mut app,
            Msg::Term(iced_term::Event::BackendCall(
                id,
                BackendCommand::ProcessAlacrittyEvent(iced_term::AlacrittyEvent::Exit),
            )),
        );
        assert!(app.wf.run.as_ref().unwrap().ended.contains(&0));
        assert_eq!(
            record(&app).state,
            WorkflowRunState::Running,
            "ending after finishing is fine"
        );
        send(&mut app, Msg::Changes);
        let run = app.wf.run.as_ref().unwrap();
        assert_eq!((run.record.current, run.shown, run.peek), (0, 0, false));
        assert!(
            run.gate.is_none(),
            "the gate closes while the agent revises"
        );
        until(&mut app, "the reopened chat to start", |a| {
            argv_log(a, 0).matches("ARGV").count() == 2
        })
        .await;
        let log = argv_log(&app, 0);
        let second = log.rsplit("ARGV").next().unwrap();
        assert!(
            second
                .trim_start()
                .starts_with(&format!("--resume\n{session}")),
            "{second}"
        );
        assert!(!second.contains("--session-id"), "{second}");
        assert_eq!(
            app.wf.run.as_ref().unwrap().sessions[&0],
            session,
            "still the same conversation"
        );
        // When it stops again the gate reopens with the (possibly rewritten) result.
        until(&mut app, "the gate to reopen", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        assert!(app.wf.run.as_ref().unwrap().gate.is_some());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_step_after_a_gate_is_told_where_the_approved_result_is() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::agent("Plan", "p", ""),
                Step::confirm("ok?"),
                Step::agent("Implement", "i", ""),
            ]),
        )
        .await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let plan = notes_of(&app, 0);
        std::fs::create_dir_all(plan.parent().unwrap()).unwrap();
        std::fs::write(&plan, "The plan text.").unwrap();
        send(&mut app, Msg::Approve);
        until(&mut app, "the next agent to start", |a| {
            argv_log(a, 2).contains("ARGV")
        })
        .await;
        assert!(
            argv_log(&app, 2).contains("## Approved result of \"Plan\" The plan text."),
            "the plan itself is in the prompt"
        );
        assert!(
            argv_log(&app, 2).contains("approved result of the earlier step"),
            "{}",
            argv_log(&app, 2)
        );
        assert!(plan.to_string_lossy().contains("01-plan.md"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn keys_typed_on_the_runs_page_belong_to_the_workflow_chat() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![Step::agent("Plan", "p", ""), Step::confirm("ok?")]),
        )
        .await;
        app.page = Page::Runs;
        app.show_workflow = true;
        let key = |app: &mut Wise| {
            tokio::task::block_in_place(|| {
                let _ = app.update(Message::Key(
                    iced::keyboard::Key::Character("k".into()),
                    iced::keyboard::Modifiers::COMMAND,
                ));
            });
        };
        key(&mut app);
        assert_eq!(
            app.page,
            Page::Runs,
            "Ctrl+K is the agent's, not a Wise shortcut"
        );
        // Once the wizard is not showing, the shortcut works as everywhere else.
        app.show_workflow = false;
        key(&mut app);
        assert_ne!(app.page, Page::Runs);

        // At a gate the result is on screen, not a chat, so the keyboard reaches Wise's buttons;
        // looking at the chat gives it back to the agent.
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        app.page = Page::Runs;
        app.show_workflow = true;
        assert!(!app.wf.chat_has_keyboard());
        key(&mut app);
        assert_ne!(
            app.page,
            Page::Runs,
            "shortcuts work while the result is shown"
        );
        app.page = Page::Runs;
        send(&mut app, Msg::Peek(true));
        assert!(app.wf.chat_has_keyboard());
        key(&mut app);
        assert_eq!(app.page, Page::Runs, "the chat has the keyboard again");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_a_run_leaves_the_wizard_and_a_failed_start_returns_to_the_editor() {
        let (_tmp, mut app) = harness().await;
        start(&mut app, flow(vec![Step::agent("Plan", "p", "")])).await;
        app.show_workflow = true;
        let _ = app.update(Message::ShowWorkflowRun);
        assert!(app.show_workflow && app.page == Page::Runs && app.terminal_run.is_none());
        send(&mut app, Msg::Stop);
        send(&mut app, Msg::Close);
        assert!(app.wf.run.is_none() && !app.show_workflow);
        // With nothing running the entry does not open an empty wizard.
        let _ = app.update(Message::ShowWorkflowRun);
        assert!(!app.show_workflow);

        // A working folder that cannot be prepared brings the user back to the error.
        app.wf.draft = Some(flow(vec![Step::agent("Plan", "p", "")]));
        app.wf.task = "x".into();
        let (record, _place) = app.begin_run().unwrap();
        app.page = Page::Runs;
        app.show_workflow = true;
        send(
            &mut app,
            Msg::Started(Box::new(record), Err("disk full".into())),
        );
        assert_eq!(app.page, Page::Workflows);
        assert!(!app.show_workflow && app.wf.error.contains("disk full"));
    }

    fn fake_coderabbit() -> String {
        format!(
            "{}/../wise-runtime/tests/fixtures/fake-coderabbit.sh",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn review_flow(command: &str) -> Workflow {
        flow(vec![
            Step::tool("CodeRabbit", command),
            Step::confirm_of(ConfirmView::Findings, "Pick the fixes"),
            Step::agent("Fix", "Fix them.", ""),
        ])
    }

    fn findings(app: &Wise) -> &FindingsState {
        match &app
            .wf
            .run
            .as_ref()
            .unwrap()
            .gate
            .as_ref()
            .expect("a gate")
            .body
        {
            GateBody::Findings(state) => state,
            _ => panic!("a findings gate"),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_findings_gate_lists_coderabbits_comments_and_passes_only_the_chosen_ones_on() {
        let (_tmp, mut app) = harness().await;
        let command = format!(
            "set -o pipefail\n{} | tee \"$WISE_OUTPUT\"",
            fake_coderabbit()
        );
        start(&mut app, review_flow(&command)).await;
        until(&mut app, "the findings gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let state = findings(&app);
        assert!(state.review.complete && !state.missing);
        assert_eq!(state.review.findings.len(), 2);
        assert_eq!(
            state.review.findings[0].title, "Unchecked None",
            "most severe first"
        );
        assert_eq!(state.checked, [true, true], "everything starts selected");
        app.page = Page::Runs;
        app.show_workflow = true;
        let _ = app.view();

        // Untick the critical one: only the minor comment goes to the next agent.
        send(&mut app, Msg::ToggleFinding(0));
        assert_eq!(findings(&app).count(), 1);
        send(&mut app, Msg::SelectFindings(true));
        assert_eq!(findings(&app).count(), 2);
        send(&mut app, Msg::SelectFindings(false));
        assert_eq!(findings(&app).count(), 0);
        send(&mut app, Msg::ToggleFinding(1));
        send(&mut app, Msg::Approve);
        let chosen = std::fs::read_to_string(selection_file(record(&app), 1)).unwrap();
        assert!(
            chosen.contains("Rename the helper") && chosen.contains("src/b.rs:3"),
            "{chosen}"
        );
        assert!(!chosen.contains("Unchecked None"), "{chosen}");

        until(&mut app, "the fix agent to start", |a| {
            argv_log(a, 2).contains("ARGV")
        })
        .await;
        let log = argv_log(&app, 2);
        assert!(
            log.contains("Fix only the review comments the user selected, listed in"),
            "{log}"
        );
        assert!(log.contains("02-review-selection.md"), "{log}");
        assert!(!chosen.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn approving_with_nothing_selected_tells_the_next_agent_to_change_nothing() {
        let (_tmp, mut app) = harness().await;
        let command = format!(
            "set -o pipefail\n{} | tee \"$WISE_OUTPUT\"",
            fake_coderabbit()
        );
        start(&mut app, review_flow(&command)).await;
        until(&mut app, "the findings gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        send(&mut app, Msg::SelectFindings(false));
        send(&mut app, Msg::Approve);
        let chosen = std::fs::read_to_string(selection_file(record(&app), 1)).unwrap();
        assert!(chosen.contains("make no changes and stop"), "{chosen}");
        assert_eq!(
            record(&app).states[1],
            StepState::Done,
            "an empty choice does not block the run"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_findings_gate_with_no_review_output_says_so_and_a_failed_review_step_stops_the_run()
    {
        let (_tmp, mut app) = harness().await;
        start(&mut app, review_flow("true")).await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        assert!(findings(&app).missing);
        app.page = Page::Runs;
        app.show_workflow = true;
        let _ = app.view();

        // CodeRabbit failing (signed out, rate limited) fails its step instead of showing nothing.
        let (_tmp2, mut app) = harness().await;
        start(&mut app, review_flow("echo '{\"type\":\"error\",\"message\":\"not signed in\"}' > \"$WISE_OUTPUT\"; exit 1")).await;
        until(&mut app, "the step to fail", |a| {
            record(a).state == WorkflowRunState::Failed
        })
        .await;
        assert!(record(&app).error.as_deref().unwrap().contains("code 1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_diff_gate_shows_what_the_run_changed_against_its_starting_commit() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::agent("Implement", "i", ""),
                Step::confirm_of(ConfirmView::Diff, "Changes ok?"),
            ]),
        )
        .await;
        let worktree = record(&app).worktree.clone();
        assert_eq!(
            record(&app).base.len(),
            40,
            "the run remembers the commit it started from"
        );
        std::fs::write(worktree.join("readme.md"), "hi\nthere\n").unwrap();
        std::fs::write(worktree.join("hello.txt"), "new file\n").unwrap();
        // The agents' hand-off notes live in the worktree but are not part of the change.
        let notes = notes_dir_of(record(&app));
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("01-implement.md"), "# notes\n").unwrap();
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let gate = app.wf.run.as_ref().unwrap().gate.as_ref().unwrap();
        assert!(matches!(
            &gate.body,
            GateBody::Diff(DiffState {
                status: DiffStatus::Loading,
                ..
            })
        ));

        // The Task that reads it is not run by the tests, so run its work here.
        let run = app.wf.run.as_ref().unwrap();
        let request = DiffRequest {
            step: 1,
            worktree: run.record.worktree.clone(),
            base: run.record.base.clone(),
            extras: vec![],
            main_title: String::new(),
        };
        let (step, result) = load_diff(request).await;
        send(&mut app, Msg::DiffLoaded(step, result));
        let GateBody::Diff(state) = &app.wf.run.as_ref().unwrap().gate.as_ref().unwrap().body
        else {
            panic!("a diff gate");
        };
        assert!(matches!(state.status, DiffStatus::Ready));
        let names: Vec<_> = state
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status))
            .collect();
        use wise_domain::diff::FileStatus::{Added, Modified};
        assert_eq!(
            names,
            [("readme.md", Modified), ("hello.txt", Added)],
            "the .wise notes are not shown"
        );
        assert_eq!((state.files[0].additions, state.files[0].deletions), (1, 0));
        app.page = Page::Runs;
        app.show_workflow = true;
        let _ = app.view();
        send(&mut app, Msg::SelectFile(1));
        let _ = app.view();
        send(&mut app, Msg::SelectFile(9));
        let GateBody::Diff(state) = &app.wf.run.as_ref().unwrap().gate.as_ref().unwrap().body
        else {
            panic!("a diff gate");
        };
        assert_eq!(state.selected, 1, "an out-of-range file is ignored");

        // A result for a gate that is no longer open is dropped.
        send(&mut app, Msg::DiffLoaded(7, Err("stale".into())));
        let GateBody::Diff(state) = &app.wf.run.as_ref().unwrap().gate.as_ref().unwrap().body
        else {
            panic!("a diff gate");
        };
        assert!(matches!(state.status, DiffStatus::Ready));
    }

    /// A second Git folder added to the project as the resource "Frontend".
    fn add_frontend(tmp: &std::path::Path, app: &mut Wise) -> (Uuid, std::path::PathBuf) {
        let dir = tmp.join("frontend");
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
        let id = Uuid::new_v4();
        app.snapshot.projects[0].resources.push(Resource {
            id,
            title: "Frontend".into(),
            kind: ResourceKind::Folder,
            location: dir.display().to_string(),
        });
        (id, dir)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_task_picks_its_main_folder_and_extras_and_stale_choices_are_dropped() {
        let (tmp, mut app) = harness().await;
        let (frontend, _) = add_frontend(tmp.path(), &mut app);
        let backend = app.snapshot.projects[0]
            .resources
            .iter()
            .find(|r| r.kind == ResourceKind::Folder)
            .unwrap()
            .id;
        let mut issue = blank_issue(&app);
        // Nothing chosen: the project's default folder, nothing extra.
        issue.resource_ids = vec![];
        assert_eq!(app.issue_places(&issue), (Some(backend), vec![]));
        // Several: the first is the main one, the rest are extras; unknown ids are dropped.
        issue.resource_ids = vec![frontend, Uuid::new_v4(), backend];
        assert_eq!(app.issue_places(&issue), (Some(frontend), vec![backend]));
        // "No folder" alone means scratch, not the default.
        issue.resource_ids = vec![Uuid::nil()];
        assert_eq!(app.issue_places(&issue), (None, vec![]));
    }

    fn blank_issue(app: &Wise) -> wise_domain::Issue {
        serde_json::from_value(serde_json::json!({
            "id": Uuid::new_v4(), "project_id": app.snapshot.projects[0].id, "number": 1,
            "title": "T", "description": "", "status": "Backlog", "labels": [],
            "agent_id": null, "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
        }))
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_workflow_on_a_two_folder_task_copies_both_and_its_diff_lists_both() {
        let (tmp, mut app) = harness().await;
        let (frontend, original) = add_frontend(tmp.path(), &mut app);
        let backend = app.snapshot.projects[0]
            .resources
            .iter()
            .find(|r| r.kind == ResourceKind::Folder && r.id != frontend)
            .unwrap()
            .id;
        let mut issue = blank_issue(&app);
        issue.resource_ids = vec![backend, frontend];
        app.wf.issue = Some(issue.id);
        app.snapshot.issues.push(issue);
        start(
            &mut app,
            flow(vec![
                Step::agent("Implement", "i", ""),
                Step::confirm_of(ConfirmView::Diff, "Changes ok?"),
            ]),
        )
        .await;
        let run = record(&app).clone();
        assert_eq!(run.extras.len(), 1, "{}", app.wf.error);
        let extra = &run.extras[0];
        assert_eq!(extra.title, "Frontend");
        assert_ne!(extra.root, original, "an isolated copy");
        assert!(
            extra.root.starts_with(&run.dir),
            "under the run's own folder"
        );
        // Changes in both copies show in the gate, the extra one under its folder's name, and each
        // file knows where it is on disk so it opens in the right place.
        std::fs::write(run.worktree.join("readme.md"), "hi\nthere\n").unwrap();
        std::fs::write(extra.root.join("app.txt"), "two\n").unwrap();
        let (_, loaded) = load_diff(DiffRequest {
            step: 1,
            worktree: run.worktree.clone(),
            base: run.base.clone(),
            extras: run.extras.clone(),
            main_title: "Backend".into(),
        })
        .await;
        let loaded = loaded.unwrap();
        let names: Vec<&str> = loaded.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, ["Backend/readme.md", "Frontend/app.txt"]);
        assert_eq!(loaded.places[1].1, extra.root.join("app.txt"));
        assert_eq!(
            std::fs::read_to_string(original.join("app.txt")).unwrap(),
            "one\n"
        );
    }

    fn live_run_holding(root: &std::path::Path, as_main: bool) -> wise_domain::Run {
        wise_domain::Run {
            id: Uuid::new_v4(),
            issue_id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            provider: wise_domain::Provider::Claude,
            state: wise_domain::RunState::Running,
            prompt: String::new(),
            worktree: if as_main {
                root.to_path_buf()
            } else {
                PathBuf::new()
            },
            base_commit: String::new(),
            resource_id: None,
            workdir: None,
            in_place: as_main,
            extras: if as_main {
                vec![]
            } else {
                vec![RunExtra {
                    title: "Assets".into(),
                    root: root.to_path_buf(),
                    path: root.to_path_buf(),
                    base: String::new(),
                    in_place: true,
                }]
            },
            started_at: chrono::Utc::now(),
            finished_at: None,
            session_id: None,
            error: None,
            input_tokens: 0,
            output_tokens: 0,
        }
    }

    fn add_plain_assets(tmp: &std::path::Path, app: &mut Wise) -> (Uuid, PathBuf) {
        let dir = tmp.join("assets");
        std::fs::create_dir(&dir).unwrap();
        let id = Uuid::new_v4();
        app.snapshot.projects[0].resources.push(Resource {
            id,
            title: "Assets".into(),
            kind: ResourceKind::Folder,
            location: dir.display().to_string(),
        });
        (id, dir)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plain_extra_folder_a_run_holds_blocks_a_workflow_and_a_terminal_run() {
        let (tmp, mut app) = harness().await;
        let (assets, dir) = add_plain_assets(tmp.path(), &mut app);
        // A run that has the folder open only as an extra holds it as much as a main one does.
        app.snapshot.runs.push(live_run_holding(&dir, false));
        assert!(app.folder_busy(&dir));
        let mut task = blank_issue(&app);
        task.resource_ids = vec![assets];
        app.wf.issue = Some(task.id);
        app.snapshot.issues.push(task.clone());
        app.wf.draft = Some(flow(vec![Step::agent("A", "p", "")]));
        app.wf.task = "x".into();
        app.wf.dirty = false;
        assert!(
            app.begin_run().is_none(),
            "a workflow cannot take it as its main folder"
        );
        assert!(app.wf.error.contains("already editing"), "{}", app.wf.error);
        let message = app
            .issue_conflict(&task)
            .expect("a terminal run is refused too");
        assert!(message.contains("already editing"), "{message}");
        // Nothing else holds it once that run ends.
        app.snapshot.runs[0].state = wise_domain::RunState::Completed;
        assert!(!app.folder_busy(&dir));
        assert!(app.issue_conflict(&task).is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plain_extra_folder_a_workflow_holds_blocks_a_terminal_run_that_would_edit_it() {
        let (tmp, mut app) = harness().await;
        let (assets, dir) = add_plain_assets(tmp.path(), &mut app);
        let (frontend, _) = add_frontend(tmp.path(), &mut app);
        let mut holder = blank_issue(&app);
        holder.resource_ids = vec![frontend, assets];
        app.wf.issue = Some(holder.id);
        app.snapshot.issues.push(holder);
        start(&mut app, flow(vec![Step::agent("A", "p", "")])).await;
        assert!(record(&app).extras[0].in_place, "{:?}", record(&app).extras);
        assert!(app.folder_busy(&dir));
        let mut other = blank_issue(&app);
        other.resource_ids = vec![frontend, assets];
        assert!(app.issue_conflict(&other).is_some());
        // A task that does not use that folder is free to run.
        other.resource_ids = vec![Uuid::nil()];
        assert!(app.issue_conflict(&other).is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_diff_gate_with_a_plain_main_folder_still_shows_a_copied_extra() {
        let (tmp, mut app) = harness().await;
        let (frontend, _) = add_frontend(tmp.path(), &mut app);
        let (assets, _) = add_plain_assets(tmp.path(), &mut app);
        let mut issue = blank_issue(&app);
        issue.resource_ids = vec![assets, frontend];
        app.wf.issue = Some(issue.id);
        app.snapshot.issues.push(issue);
        start(
            &mut app,
            flow(vec![
                Step::agent("Implement", "i", ""),
                Step::confirm_of(ConfirmView::Diff, "Changes ok?"),
            ]),
        )
        .await;
        assert!(
            record(&app).base.is_empty(),
            "a plain main folder has no starting commit"
        );
        let extra_root = record(&app).extras[0].root.clone();
        std::fs::write(extra_root.join("app.txt"), "two\n").unwrap();
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let run = app.wf.run.as_ref().unwrap();
        let GateBody::Diff(state) = &run.gate.as_ref().unwrap().body else {
            panic!("a diff gate");
        };
        assert!(
            matches!(state.status, DiffStatus::Loading),
            "there is something to load, not a no-Git message"
        );
        let (_, loaded) = load_diff(DiffRequest {
            step: 1,
            worktree: run.record.worktree.clone(),
            base: run.record.base.clone(),
            extras: run.record.extras.clone(),
            main_title: run.record.main_title.clone(),
        })
        .await;
        let names: Vec<String> = loaded.unwrap().files.into_iter().map(|f| f.path).collect();
        assert_eq!(names, ["Frontend/app.txt"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_closed_run_opens_read_only_from_history_and_each_step_shows_what_it_left() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::agent("Plan", "p", ""),
                Step::confirm_of(ConfirmView::Summary, "Plan ok?"),
                Step::agent("Implement", "i", ""),
            ]),
        )
        .await;
        let record = record(&app).clone();
        let notes = notes_dir_of(&record);
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(
            launcher::notes_file(&notes, 0, "Plan"),
            "# The plan\n\nDo A then B.\n",
        )
        .unwrap();
        // The run is closed and later opened from history (the record is what the database holds).
        let mut finished = record.clone();
        finished.state = WorkflowRunState::Completed;
        finished.states = vec![StepState::Done, StepState::Done, StepState::Done];
        app.wf.run = None;
        app.snapshot.workflow_runs = vec![finished.clone()];
        send(&mut app, Msg::OpenHistory(finished.id));
        let h = app.wf.history.as_ref().expect("history is open");
        assert_eq!(h.shown, 2, "it opens on the last step that ran");
        assert!(
            matches!(&h.body, HistoryBody::Empty(why) if why.contains("saved no written result")),
            "Implement wrote nothing"
        );
        // The plan step shows its note, and so does the gate that reviewed it.
        send(&mut app, Msg::HistoryStep(0));
        assert!(matches!(
            app.wf.history.as_ref().unwrap().body,
            HistoryBody::Note(_)
        ));
        send(&mut app, Msg::HistoryStep(1));
        assert!(matches!(
            app.wf.history.as_ref().unwrap().body,
            HistoryBody::Note(_)
        ));
        // Viewing history never starts or changes a run, and the terminals are not wanted.
        assert!(app.wf.run.is_none() && !app.wf.chat_has_keyboard());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn starting_a_run_or_selecting_a_run_closes_an_open_history_entry() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::agent("Plan", "p", ""),
                Step::agent("Do", "d", ""),
            ]),
        )
        .await;
        let past = record(&app).clone();
        app.wf.run = None;
        app.snapshot.workflow_runs = vec![past.clone()];
        send(&mut app, Msg::OpenHistory(past.id));
        assert!(app.wf.history.is_some());
        // A new run started from here must not stay hidden behind the old entry.
        send(&mut app, Msg::Start);
        assert!(
            app.wf.history.is_none(),
            "history is gone once a run starts"
        );
        // And picking an ordinary run clears it too.
        send(&mut app, Msg::OpenHistory(past.id));
        let _ = app.update(Message::SelectRun(uuid::Uuid::new_v4()));
        assert!(app.wf.history.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clicking_a_finished_gate_in_a_live_run_shows_its_result_and_leaves_the_run_alone() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::agent("Plan", "p", ""),
                Step::confirm_of(ConfirmView::Summary, "Plan ok?"),
                Step::agent("Implement", "i", ""),
            ]),
        )
        .await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let before = record(&app).clone();
        app.wf.run.as_mut().unwrap().record.states[1] = StepState::Done;
        send(&mut app, Msg::ShowStep(1));
        let h = app
            .wf
            .history
            .as_ref()
            .expect("a finished gate opens its result");
        assert!(h.live && h.shown == 1);
        assert_eq!(
            app.wf.run.as_ref().unwrap().record.id,
            before.id,
            "the live run is untouched"
        );
        assert!(
            !app.wf.chat_has_keyboard(),
            "keys belong to Wise while history shows"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_diff_gate_in_a_folder_without_history_says_there_is_no_diff() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::agent("Implement", "i", ""),
                Step::confirm_of(ConfirmView::Diff, "ok?"),
            ]),
        )
        .await;
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        let run = app.wf.run.as_mut().unwrap();
        run.gate = None;
        run.record.base.clear();
        assert!(refresh_gate(run).is_none(), "nothing to load");
        let GateBody::Diff(state) = &run.gate.as_ref().unwrap().body else {
            panic!("a diff gate");
        };
        assert!(matches!(&state.status, DiffStatus::Failed(m) if m.contains("no Git history")));
        app.page = Page::Runs;
        app.show_workflow = true;
        let _ = app.view();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_coderabbit_step_can_be_added_and_a_confirm_after_it_defaults_to_its_findings() {
        let (_tmp, mut app) = harness().await;
        app.wf.open(flow(vec![Step::agent("Implement", "i", "")]));
        send(&mut app, Msg::AddCodeRabbit);
        let draft = app.wf.draft.as_ref().unwrap();
        assert_eq!(
            (draft.steps[1].kind, draft.steps[1].name.as_str()),
            (StepKind::Tool, "CodeRabbit")
        );
        assert!(draft.steps[1].command.contains("coderabbit review --agent"));
        assert!(app.wf.dirty);
        send(&mut app, Msg::AddStep(StepKind::Confirm));
        assert_eq!(
            app.wf.draft.as_ref().unwrap().steps[2].confirm,
            ConfirmView::Findings
        );
        send(&mut app, Msg::ConfirmView(ConfirmView::Diff));
        assert_eq!(
            app.wf.draft.as_ref().unwrap().steps[2].confirm,
            ConfirmView::Diff
        );
        // A confirm after an ordinary step still starts as a summary.
        send(&mut app, Msg::SelectStep(0));
        send(&mut app, Msg::AddStep(StepKind::Confirm));
        assert_eq!(
            app.wf.draft.as_ref().unwrap().steps[1].confirm,
            ConfirmView::Summary
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_the_agent_right_after_a_findings_gate_is_told_to_fix_just_those_comments() {
        let (_tmp, mut app) = harness().await;
        let command = format!(
            "set -o pipefail\n{} | tee \"$WISE_OUTPUT\"",
            fake_coderabbit()
        );
        start(
            &mut app,
            flow(vec![
                Step::tool("CodeRabbit", &command),
                Step::confirm_of(ConfirmView::Findings, "Pick the fixes"),
                Step::agent("Fix", "Fix them.", ""),
                Step::confirm("Fixed?"),
                Step::agent("Pull request", "Open a pull request.", ""),
            ]),
        )
        .await;
        until(&mut app, "the findings gate", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        send(&mut app, Msg::Approve);
        until(&mut app, "the fix agent to finish", |a| {
            record(a).states[3] == StepState::Waiting
        })
        .await;
        send(&mut app, Msg::Approve);
        until(&mut app, "the pull request agent to start", |a| {
            argv_log(a, 4).contains("ARGV")
        })
        .await;
        assert!(argv_log(&app, 2).contains("Fix only the review comments"));
        let later = argv_log(&app, 4);
        assert!(!later.contains("Fix only the review comments"), "{later}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_edited_result_is_what_the_next_agent_reads_and_a_diff_stays_read_only() {
        let (_tmp, mut app) = harness().await;
        start(
            &mut app,
            flow(vec![
                Step::agent("Plan", "p", ""),
                Step::confirm("ok?"),
                Step::agent("Build", "b", ""),
            ]),
        )
        .await;
        let notes = launcher::notes_file(&notes_dir_of(record(&app)), 0, "Plan");
        std::fs::create_dir_all(notes.parent().unwrap()).unwrap();
        std::fs::write(&notes, "# Plan\n\n1. old step\n").unwrap();
        until(&mut app, "the gate to open", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        // Replace the whole text with the user's own.
        send(&mut app, Msg::SummaryEdit(text_editor::Action::SelectAll));
        send(
            &mut app,
            Msg::SummaryEdit(text_editor::Action::Edit(text_editor::Edit::Paste(
                "# Plan\n\n1. my own step\n".to_owned().into(),
            ))),
        );
        send(&mut app, Msg::Approve);
        let saved = std::fs::read_to_string(&notes).unwrap();
        assert_eq!(saved, "# Plan\n\n1. my own step\n");
        until(&mut app, "the build agent to start", |a| {
            argv_log(a, 2).contains("ARGV")
        })
        .await;
        assert!(
            argv_log(&app, 2).contains("01-plan.md"),
            "it is pointed at the edited file"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reworded_review_comment_is_what_goes_to_the_next_agent() {
        let (_tmp, mut app) = harness().await;
        let command = format!(
            "set -o pipefail\n{} | tee \"$WISE_OUTPUT\"",
            fake_coderabbit()
        );
        start(&mut app, review_flow(&command)).await;
        until(&mut app, "the findings gate", |a| {
            record(a).states[1] == StepState::Waiting
        })
        .await;
        send(
            &mut app,
            Msg::FindingEdit(1, text_editor::Action::SelectAll),
        );
        send(
            &mut app,
            Msg::FindingEdit(
                1,
                text_editor::Action::Edit(text_editor::Edit::Paste(
                    "Rename it to `total_len`.".to_owned().into(),
                )),
            ),
        );
        send(&mut app, Msg::Approve);
        let chosen = std::fs::read_to_string(selection_file(record(&app), 1)).unwrap();
        assert!(chosen.contains("Rename it to `total_len`."), "{chosen}");
        assert!(
            !chosen.contains("Use a name that says what it returns."),
            "{chosen}"
        );
    }

    #[test]
    fn open_in_editor_passes_the_folder_and_the_file_and_reports_a_missing_program() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("argv.log");
        let script = tmp.path().join("fake-code.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\nprintf '%s|' \"$@\" > {}\n", log.display()),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        open_with(
            script.as_os_str(),
            Path::new("/work"),
            Some(Path::new("/work/src/a.rs")),
        )
        .unwrap();
        for _ in 0..100 {
            if log.exists()
                && std::fs::metadata(&log)
                    .map(|m| m.len() > 0)
                    .unwrap_or(false)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "/work|/work/src/a.rs|"
        );
        let error = open_with(
            std::ffi::OsStr::new("/nonexistent/code"),
            Path::new("/work"),
            None,
        )
        .unwrap_err();
        assert!(
            error.contains("Could not start VS Code") && error.contains("WISE_EDITOR"),
            "{error}"
        );
    }
}
