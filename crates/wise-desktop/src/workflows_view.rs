//! Drawing for the Workflows page; behavior lives in `workflows.rs`.
use crate::ui::components::{destructive, editor_style, ghost, input_style, primary};
use super::{
    BOLD, Choice, Message, Tone, Wise, card_style, empty_state, group, muted_text, outline,
    picker_menu, picker_style, tone,
};
use crate::gates_view::{centered_note, diff_panel, diff_title};
use crate::ui::theme::tokens;
use crate::workflows::{Field, History, HistoryBody, Msg, PERMISSION_MODES, list_text};
use iced::{
    Element, Font,
    Length::Fill,
    Theme,
    widget::{
        self, button, checkbox, column, container, markdown, pick_list, row, scrollable, space,
        text, text_editor, text_input,
    },
};
use wise_domain::{ConfirmView, Step, StepKind, StepState, WorkflowRun, WorkflowRunState};

fn m(msg: Msg) -> Message {
    Message::Workflow(msg)
}

fn kind_icon(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Agent => "◉",
        StepKind::Confirm => "◇",
        StepKind::Tool => "▶",
    }
}

fn state_tone(state: StepState) -> Tone {
    match state {
        StepState::Pending => Tone::Neutral,
        StepState::Running => Tone::Warn,
        StepState::Waiting => Tone::Active,
        StepState::Done => Tone::Good,
        StepState::Failed => Tone::Bad,
    }
}

fn state_label(state: StepState) -> &'static str {
    match state {
        StepState::Pending => "Pending",
        StepState::Running => "Running",
        StepState::Waiting => "Waiting",
        StepState::Done => "Done",
        StepState::Failed => "Failed",
    }
}

fn run_label(state: WorkflowRunState) -> (&'static str, Tone) {
    match state {
        WorkflowRunState::Running => ("Running", Tone::Warn),
        WorkflowRunState::Completed => ("Completed", Tone::Good),
        WorkflowRunState::Failed => ("Failed", Tone::Bad),
        WorkflowRunState::Cancelled => ("Cancelled", Tone::Neutral),
        WorkflowRunState::Interrupted => ("Interrupted", Tone::Warn),
    }
}

/// A flowchart node: a bordered card, ringed when selected.
pub(crate) fn node_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let mut style = outline(theme, status);
        style.background = Some(tokens(theme).raised.into());
        if hover {
            style.background = Some(tokens(theme).hover.into());
        }
        if selected {
            style.border.color = theme.palette().primary;
            style.border.width = 1.5;
        }
        style.border.radius = 10.0.into();
        style
    }
}

/// The pipeline node card. The border says which step is picked; the wash says the run is
/// waiting for the user there.
fn step_style(selected: bool, waiting: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = node_style(selected)(theme, status);
        let k = tokens(theme);
        if !selected {
            style.border.color = k.border_soft;
        }
        if waiting && status == button::Status::Active {
            style.background = Some(k.accent.scale_alpha(0.14).into());
        }
        style.border.radius = 14.0.into();
        style
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Link {
    Idle,
    Done,
    /// Leads into the step being worked on; the number picks the lit dash.
    Flowing(u32),
}

/// A cancelled or interrupted run has no live step, whatever its saved states say.
fn halted(record: &WorkflowRun) -> bool {
    matches!(
        record.state,
        WorkflowRunState::Cancelled | WorkflowRunState::Interrupted
    )
}

/// A step's label and colour. In a halted run nothing is still running or waiting.
fn shown_state(state: StepState, halted: bool) -> (&'static str, Tone) {
    match state {
        StepState::Running | StepState::Waiting if halted => ("Stopped", Tone::Neutral),
        _ => (state_label(state), state_tone(state)),
    }
}

/// The line entering step `i` (`i == len` is the line into End).
fn link_into(record: &WorkflowRun, i: usize, tick: u32) -> Link {
    if record.states.get(i) == Some(&StepState::Running) && !halted(record) {
        Link::Flowing(tick)
    } else if i > 0 && record.states[i - 1] == StepState::Done {
        Link::Done
    } else {
        Link::Idle
    }
}

/// Three dashes between two nodes; on a flowing link one bright dash moves downwards.
fn connector<'a>(link: Link) -> Element<'a, Message> {
    let mut dashes = column![].spacing(3).align_x(iced::Center);
    for dash in 0..3u32 {
        dashes = dashes.push(container(widget::Space::new()).width(2).height(5).style(
            move |t: &Theme| {
                let k = tokens(t);
                let color = match link {
                    Link::Idle => k.border,
                    Link::Done => t.palette().success,
                    Link::Flowing(tick) if tick % 3 == dash => k.accent,
                    Link::Flowing(_) => k.accent.scale_alpha(0.3),
                };
                container::Style {
                    background: Some(color.into()),
                    border: iced::border::rounded(1),
                    ..Default::default()
                }
            },
        ));
    }
    container(dashes).center_x(Fill).padding([3, 0]).into()
}

/// The tinted square that carries a step's kind.
fn kind_tile<'a>(kind: StepKind) -> Element<'a, Message> {
    container(text(kind_icon(kind)).size(14))
        .center_x(32)
        .center_y(32)
        .style(|t: &Theme| {
            let k = tokens(t);
            container::Style {
                background: Some(k.active.into()),
                text_color: Some(k.muted),
                border: iced::border::rounded(9),
                ..Default::default()
            }
        })
        .into()
}

/// "2 agents · 1 confirm", or during a run how far it got.
fn summary(steps: &[Step], states: Option<&[StepState]>) -> String {
    if let Some(states) = states {
        let done = states.iter().filter(|s| **s == StepState::Done).count();
        return format!("{done} of {} steps done", steps.len());
    }
    StepKind::ALL
        .iter()
        .filter_map(|&kind| {
            let n = steps.iter().filter(|s| s.kind == kind).count();
            let plural = if n == 1 { "" } else { "s" };
            (n > 0).then(|| format!("{n} {}{plural}", kind.label().to_lowercase()))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn pill<'a>(label: &'a str) -> Element<'a, Message> {
    container(
        container(text(label).size(11).style(muted_text))
            .padding([3, 10])
            .style(|theme: &Theme| container::Style {
                border: iced::Border {
                    color: tokens(theme).border,
                    width: 1.0,
                    radius: 10.0.into(),
                },
                ..Default::default()
            }),
    )
    .center_x(Fill)
    .into()
}

fn labeled<'a>(label: &'a str, input: Element<'a, Message>) -> Element<'a, Message> {
    column![text(label).size(12).style(muted_text), input]
        .spacing(4)
        .into()
}

fn field<'a>(label: &'a str, hint: &'a str, value: &str, which: Field) -> Element<'a, Message> {
    labeled(
        label,
        text_input(hint, value)
            .on_input(move |s| m(Msg::Field(which, s)))
            .padding(8)
            .style(input_style).into(),
    )
}

fn editor<'a>(
    label: &'a str,
    content: &'a text_editor::Content,
    height: f32,
    on_action: fn(text_editor::Action) -> Msg,
) -> Element<'a, Message> {
    labeled(
        label,
        text_editor(content)
            .on_action(move |a| m(on_action(a)))
            .height(height)
            .style(editor_style).into(),
    )
}

impl Wise {
    pub fn workflows_view(&self) -> Element<'_, Message> {
        let wf = &self.wf;
        if wf.draft.is_none() && wf.run.is_none() {
            return column![
                empty_state(
                    "No workflows yet",
                    "A workflow chains agents, confirmations and tools. Start from the \
                     engineering template (plan, implement, review, pull request) or build your own.",
                    Some(("Use the engineering template", m(Msg::FromTemplate))),
                ),
                container(
                    button(text("Start blank").size(13))
                        .on_press(m(Msg::New))
                        .style(outline)
                )
                .center_x(Fill)
            ]
            .into();
        }
        let right = if wf.run.is_some() {
            self.run_panel()
        } else {
            self.editor_panel()
        };
        row![container(self.chain()).width(330).height(Fill), right]
            .spacing(16)
            .height(Fill)
            .into()
    }

    /// The flowchart: Start, each step as a node joined by arrows, End.
    fn chain(&self) -> Element<'_, Message> {
        let wf = &self.wf;
        let (flow, states, current) = match (&wf.run, &wf.draft) {
            (Some(run), _) => (
                &run.record.workflow,
                Some(&run.record.states),
                Some(run.shown),
            ),
            (None, Some(flow)) => (flow, None, wf.step),
            (None, None) => return column![].into(),
        };
        let mut top = column![].spacing(8);
        if wf.run.is_none() {
            let options: Vec<Choice> = self
                .snapshot
                .workflows
                .iter()
                .map(|w| Choice {
                    id: w.id,
                    label: w.name.clone(),
                })
                .collect();
            let selected = options.iter().find(|c| c.id == flow.id).cloned();
            top = top
                .push(
                    row![
                        pick_list(options, selected, |c| m(Msg::Select(c.id)))
                            .width(Fill)
                            .padding([6, 12])
                            .style(picker_style)
                            .menu_style(picker_menu),
                        button(text("+").size(14))
                            .on_press(m(Msg::New))
                            .style(outline)
                            .padding([6, 12]),
                    ]
                    .spacing(6),
                )
                .push(
                    text_input("Workflow name", &flow.name)
                        .on_input(|s| m(Msg::Name(s)))
                        .padding(8).style(input_style),
                );
        } else {
            top = top.push(text(&flow.name).size(16).font(BOLD));
        }
        top = top.push(
            text(summary(&flow.steps, states.map(Vec::as_slice)))
                .size(11)
                .style(muted_text),
        );
        let link = |i| {
            wf.run
                .as_ref()
                .map_or(Link::Idle, |r| link_into(&r.record, i, self.ticks))
        };
        let mut chain = column![pill("Start")];
        for (i, step) in flow.steps.iter().enumerate() {
            let state = states.map(|s| s[i]);
            let model = match step.kind {
                StepKind::Agent if !step.model.is_empty() => format!(" · {}", step.model),
                _ => String::new(),
            };
            let mut eyebrow = row![
                text(format!("{}{model}", step.kind.label().to_uppercase()))
                    .size(10)
                    .style(muted_text)
                    .width(Fill)
            ]
            .spacing(5)
            .align_y(iced::Center);
            let mut waiting = false;
            if let Some(state) = state {
                let halted = wf.run.as_ref().is_some_and(|r| halted(&r.record));
                let (label, level) = shown_state(state, halted);
                waiting = state == StepState::Waiting && !halted;
                // The dot fades on every other tick while the step is working.
                let dim = state == StepState::Running && !halted && self.ticks % 2 == 1;
                let dot = text("●").size(9).style(move |t: &Theme| {
                    let color = match level {
                        Tone::Good => t.palette().success,
                        Tone::Warn => t.palette().warning,
                        Tone::Bad => t.palette().danger,
                        Tone::Active => tokens(t).accent,
                        Tone::Neutral => tokens(t).muted,
                    };
                    text::Style {
                        color: Some(color.scale_alpha(if dim { 0.35 } else { 1.0 })),
                    }
                });
                let mut name = tone(label.into(), level).size(11);
                if matches!(level, Tone::Neutral) {
                    name = name.style(muted_text);
                }
                eyebrow = eyebrow.push(dot).push(name);
            }
            let line = row![
                kind_tile(step.kind),
                column![
                    eyebrow,
                    text(&step.name).size(14).font(BOLD),
                    text(subtitle(step))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .style(muted_text)
                ]
                .spacing(3)
                .width(Fill),
            ]
            .spacing(12)
            .align_y(iced::Center);
            chain = chain.push(connector(link(i))).push(
                button(line)
                    .on_press(m(Msg::ShowStep(i)))
                    .width(Fill)
                    .padding([10, 12])
                    .style(step_style(current == Some(i), waiting)),
            );
        }
        chain = chain
            .push(connector(link(flow.steps.len())))
            .push(pill("End"));
        let mut body = column![
            top,
            scrollable(container(chain).padding(iced::Padding {
                right: 14.0,
                ..iced::Padding::ZERO
            }))
            .height(Fill)
        ]
        .spacing(12);
        if wf.run.is_none() {
            body = body.push(
                row![
                    add_button("+ Agent", StepKind::Agent),
                    add_button("+ Confirm", StepKind::Confirm),
                    add_button("+ Tool", StepKind::Tool),
                ]
                .spacing(6),
            );
            body = body.push(
                button(text("+ CodeRabbit review").size(12).width(Fill).center())
                    .on_press(m(Msg::AddCodeRabbit))
                    .width(Fill)
                    .padding([6, 8])
                    .style(outline),
            );
        }
        body.height(Fill).into()
    }

    fn editor_panel(&self) -> Element<'_, Message> {
        let wf = &self.wf;
        let Some(flow) = wf.draft.as_ref() else {
            return column![].into();
        };
        let mut actions = row![
            button(text("Save").size(13))
                .on_press_maybe(wf.dirty.then(|| m(Msg::Save)))
                .padding([6, 14]).style(primary),
            button(text("Revert").size(13))
                .on_press_maybe(wf.dirty.then(|| m(Msg::Revert)))
                .style(outline)
                .padding([6, 14]),
            button(text("Delete workflow").size(13))
                .on_press(m(Msg::Delete))
                .style(outline)
                .padding([6, 14]),
        ]
        .spacing(8)
        .align_y(iced::Center);
        if wf.dirty {
            actions = actions.push(tone("Unsaved changes".into(), Tone::Warn).size(12));
        }
        let mut page = column![actions, self.run_form(flow.steps.is_empty())].spacing(16);
        if !wf.error.is_empty() {
            page = page.push(tone(wf.error.clone(), Tone::Bad).size(13));
        }
        page = match wf.selected_step() {
            Some(step) => page.push(self.step_form(step)),
            None => page.push(text("Add a step to build the chain.").style(muted_text)),
        };
        scrollable(container(page).padding([0, 12]).width(Fill))
            .height(Fill)
            .into()
    }

    /// A workflow belongs to no project: it runs on a task, in the task's project and folders.
    fn run_form(&self, empty: bool) -> Element<'_, Message> {
        let hint = if empty {
            "Add a step to build the chain."
        } else if self.wf.dirty {
            "Save your changes before running."
        } else {
            "Open a task, choose this workflow and where it works (its project and folders), then press Run workflow."
        };
        group(
            "Run this workflow",
            text(hint).size(13).style(muted_text).into(),
        )
    }

    fn step_form<'a>(&'a self, step: &'a Step) -> Element<'a, Message> {
        let wf = &self.wf;
        let mut form = column![
            row![
                text(format!("{} step", step.kind.label()))
                    .size(13)
                    .font(BOLD),
                widget::Space::new().width(Fill),
                small("↑", Msg::MoveStep(-1)),
                small("↓", Msg::MoveStep(1)),
                small("Remove", Msg::RemoveStep),
            ]
            .spacing(6)
            .align_y(iced::Center),
            field("Name", "Step name", &step.name, Field::Name),
        ]
        .spacing(12);
        match step.kind {
            StepKind::Confirm => {
                form = form.push(editor("Question", &wf.prompt_ed, 90.0, Msg::PromptEdit));
                let mut views = row![].spacing(6);
                for view in ConfirmView::ALL {
                    views = views.push(
                        button(text(view.label()).size(12))
                            .on_press(m(Msg::ConfirmView(view)))
                            .padding([5, 10])
                            .style(node_style(step.confirm == view)),
                    );
                }
                form = form.push(labeled("What the user reviews", views.into()));
                form = form.push(
                    text(match step.confirm {
                        ConfirmView::Summary => "The written result of the agent before this step.",
                        ConfirmView::Diff => "The files the run changed, with a red and green diff of each.",
                        ConfirmView::Findings => "CodeRabbit's comments from the review step before this one; the user picks which the next agent fixes.",
                    })
                    .size(12)
                    .style(muted_text),
                );
            }
            StepKind::Tool => {
                form = form.push(field(
                    "Command",
                    "e.g. graphify update .",
                    &step.command,
                    Field::Command,
                ));
                form = form.push(
                    text("Runs in a login shell in the folder the workflow works in. Exit code 0 means success.")
                        .size(12)
                        .style(muted_text),
                );
            }
            StepKind::Agent => form = self.agent_options(form, step),
        }
        group("Step", form.into())
    }

    /// Every option maps onto a flag of the real `claude` command line.
    fn agent_options<'a>(
        &'a self,
        mut form: widget::Column<'a, Message>,
        step: &'a Step,
    ) -> widget::Column<'a, Message> {
        let wf = &self.wf;
        let mode = if step.permission_mode.is_empty() {
            "default"
        } else {
            step.permission_mode.as_str()
        };
        let selected = PERMISSION_MODES.iter().copied().find(|m| *m == mode);
        // Claude Code and Codex agents: a step runs the interactive CLI of its agent.
        let claude_agents: Vec<Choice> = self
            .snapshot
            .agents
            .iter()
            .filter(|a| {
                matches!(
                    a.provider,
                    wise_domain::Provider::Claude | wise_domain::Provider::Codex
                )
            })
            .map(|a| Choice {
                id: a.id,
                label: format!("{} ({})", a.name, a.provider),
            })
            .collect();
        let none = Choice {
            id: uuid::Uuid::nil(),
            label: "No agent (use the options below)".into(),
        };
        let chosen = step
            .agent_id
            .and_then(|id| claude_agents.iter().find(|c| c.id == id).cloned())
            .unwrap_or_else(|| none.clone());
        let options: Vec<Choice> = std::iter::once(none).chain(claude_agents).collect();
        form = form
            .push(labeled(
                "Agent",
                pick_list(options, Some(chosen), |c: Choice| {
                    m(Msg::StepAgent((!c.id.is_nil()).then_some(c.id)))
                })
                .padding([6, 12])
                .style(picker_style)
                .menu_style(picker_menu)
                .into(),
            ))
            .push(editor(
                "Instructions",
                &wf.prompt_ed,
                130.0,
                Msg::PromptEdit,
            ))
            .push(
                row![
                    labeled(
                        "Permission mode",
                        pick_list(PERMISSION_MODES, selected, |s: &str| m(Msg::Field(
                            Field::PermissionMode,
                            s.to_owned()
                        )))
                        .padding([6, 12])
                        .style(picker_style)
                        .menu_style(picker_menu)
                        .into()
                    ),
                    container(field("Model", "default", &step.model, Field::Model)).width(Fill),
                ]
                .spacing(12),
            )
            .push(field(
                "Allowed tools (comma separated)",
                "e.g. Read, Grep, Bash(git diff:*)",
                &step.allowed_tools,
                Field::AllowedTools,
            ))
            .push(field(
                "Disallowed tools (comma separated)",
                "e.g. WebFetch",
                &step.disallowed_tools,
                Field::DisallowedTools,
            ))
            .push(editor(
                "Extra system prompt",
                &wf.system_ed,
                70.0,
                Msg::SystemEdit,
            ));
        form = form.push(self.skill_picks(step)).push(self.mcp_picks(step));
        form.push(field(
            "Plugin directories (comma separated)",
            "extra --plugin-dir paths",
            &list_text(&step.plugin_dirs),
            Field::PluginDirs,
        ))
        .push(field(
            "Extra directories Claude may access",
            "--add-dir paths, comma separated",
            &list_text(&step.add_dirs),
            Field::AddDirs,
        ))
        .push(field(
            "Other flags",
            "e.g. --effort high",
            &step.extra_args,
            Field::ExtraArgs,
        ))
        .push(
            checkbox(step.disable_skills)
                .label("Disable skills and slash commands for this step")
                .on_toggle(|on| m(Msg::DisableSkills(on))),
        )
        .push(
            checkbox(step.lean_context)
                .label("Lean context: project settings only (about 5x fewer input tokens)")
                .on_toggle(|on| m(Msg::LeanContext(on))),
        )
        .push(
            text(
                "Skips your user-level plugins, hooks, global instructions and permission allows, \
                 and any plugin skills picked here. Wise's own step hooks still run.",
            )
            .size(11)
            .style(muted_text),
        )
    }

    fn skill_picks<'a>(&'a self, step: &'a Step) -> Element<'a, Message> {
        let mut list = column![].spacing(4);
        for skill in &self.snapshot.skills {
            let id = skill.id;
            list = list.push(
                checkbox(step.skill_ids.contains(&id))
                    .label(&skill.name)
                    .on_toggle(move |_| m(Msg::ToggleSkill(id))),
            );
        }
        if self.snapshot.skills.is_empty() {
            list = list.push(
                text("No Wise skills yet. Add some on the Skills page; they are appended to the system prompt.")
                    .size(12)
                    .style(muted_text),
            );
        }
        labeled("Skills", list.into())
    }

    fn mcp_picks<'a>(&'a self, step: &'a Step) -> Element<'a, Message> {
        let mut list = column![].spacing(4);
        for name in &self.wf.mcp_names {
            let key = name.clone();
            list = list.push(
                checkbox(step.mcp_servers.contains(name))
                    .label(name)
                    .on_toggle(move |_| m(Msg::ToggleMcp(key.clone()))),
            );
        }
        let hint = if self.wf.mcp_names.is_empty() {
            "No MCP servers are configured for Claude Code. Add some on the MCP page."
        } else if step.mcp_servers.is_empty() {
            "None picked: this step uses Claude's own MCP configuration."
        } else {
            "Only the picked servers are loaded for this step."
        };
        list = list.push(text(hint).size(12).style(muted_text));
        labeled("MCP servers", list.into())
    }

    fn run_panel(&self) -> Element<'_, Message> {
        let wf = &self.wf;
        let Some(run) = wf.run.as_ref() else {
            return column![].into();
        };
        let record = &run.record;
        let (label, level) = run_label(record.state);
        let mut head = column![
            row![
                text(&record.workflow.name).size(16).font(BOLD),
                tone(label.into(), level).size(13)
            ]
            .spacing(10),
            text(format!("Task: {}", record.task)).size(13),
            text(if record.in_place {
                format!("Editing directly · {}", record.worktree.display())
            } else {
                format!("Branch {} · {}", record.branch, record.worktree.display())
            })
            .size(12)
            .style(muted_text),
        ]
        .spacing(4);
        if let Some(error) = &record.error {
            head = head.push(tone(error.clone(), Tone::Bad).size(13));
        }
        if !wf.error.is_empty() {
            head = head.push(tone(wf.error.clone(), Tone::Bad).size(13));
        }
        let mut page = column![
            row![
                head.width(Fill),
                button(text("Open in Runs").size(13))
                    .on_press(Message::ShowWorkflowRun)
                    .style(outline)
            ]
            .spacing(12),
            self.run_controls()
        ]
        .spacing(12);
        let none = if record.state == WorkflowRunState::Cancelled {
            "The terminals were closed when the run was stopped."
        } else {
            "This step has no terminal."
        };
        let shown = wf
            .terminal_view(run.shown)
            .unwrap_or_else(|| text(none).style(muted_text).into());
        page = page.push(
            container(shown)
                .height(Fill)
                .width(Fill)
                .padding(2)
                .style(|t: &Theme| card_style(t, false)),
        );
        page.height(Fill).into()
    }

    /// The Runs page for a running workflow: where it is (a stepper), what to do now (the
    /// controls), and the step itself (its chat, or at a gate the result to review).
    pub fn workflow_wizard<'a>(
        &'a self,
        list: iced::widget::Column<'a, Message>,
    ) -> Element<'a, Message> {
        let wf = &self.wf;
        let main: Element<'a, Message> = match wf.run.as_ref() {
            _ if wf.history.is_some() => self.history_view(wf.history.as_ref().unwrap()),
            None => text(if wf.starting {
                "Preparing the working folder…"
            } else {
                "No workflow is running."
            })
            .style(muted_text)
            .into(),
            Some(run) => {
                let record = &run.record;
                let (label, level) = run_label(record.state);
                let mut header = column![
                    row![
                        text(&record.workflow.name).size(16).font(BOLD),
                        tone(label.into(), level).size(13)
                    ]
                    .spacing(10),
                    text(format!(
                        "Task: {}",
                        record.task.lines().next().unwrap_or("")
                    ))
                    .size(13),
                ]
                .spacing(4);
                if let Some(error) = &record.error {
                    header = header.push(tone(error.clone(), Tone::Bad).size(13));
                }
                if !wf.error.is_empty() {
                    header = header.push(tone(wf.error.clone(), Tone::Bad).size(13));
                }
                column![
                    header,
                    self.stepper(),
                    self.run_controls(),
                    container(self.wizard_body())
                        .width(Fill)
                        .height(Fill)
                        .padding(2)
                        .style(|t: &Theme| card_style(t, false)),
                ]
                .spacing(12)
                .height(Fill)
                .into()
            }
        };
        row![scrollable(list).width(260), container(main).width(Fill)]
            .spacing(20)
            .height(Fill)
            .into()
    }

    /// One numbered pill per step, coloured by state; clicking an agent or tool shows its chat.
    fn stepper(&self) -> Element<'_, Message> {
        let Some(run) = self.wf.run.as_ref() else {
            return column![].into();
        };
        pills(&run.record, run.record.current, self.ticks, |i| {
            m(Msg::ShowStep(i))
        })
    }

    /// A past run: its steps (any can be opened) and what the chosen one left behind.
    fn history_view<'a>(&'a self, h: &'a History) -> Element<'a, Message> {
        let (label, level) = run_label(h.record.state);
        let mut head = row![
            text(&h.record.workflow.name).size(16).font(BOLD),
            tone(label.into(), level).size(13),
            text(h.record.started_at.format("%b %d %H:%M").to_string())
                .size(12)
                .style(muted_text),
        ]
        .spacing(10)
        .align_y(iced::Center);
        head = head.push(space::horizontal());
        head = if h.live {
            head.push(
                button(text("Back to the live run").size(12))
                    .on_press(Message::ShowWorkflowRun)
                    .style(outline),
            )
        } else {
            head.push(text("Read-only history").size(12).style(muted_text))
        };
        let mut top = column![
            head,
            text(format!(
                "Task: {}",
                h.record.task.lines().next().unwrap_or("")
            ))
            .size(13),
        ]
        .spacing(4);
        if let Some(error) = &h.record.error {
            top = top.push(tone(error.clone(), Tone::Bad).size(13));
        }
        let name = &h.record.workflow.steps[h.shown].name;
        let (title, body): (String, Element<'_, Message>) = match &h.body {
            HistoryBody::Note(items) => (
                format!("Result of \"{name}\""),
                scrollable(
                    container(markdown::view(items, self.theme()).map(Message::Link))
                        .padding(12)
                        .width(Fill),
                )
                .height(Fill)
                .into(),
            ),
            HistoryBody::Output(text_) => (
                format!("Saved output of \"{name}\""),
                scrollable(
                    container(text(text_.as_str()).font(Font::MONOSPACE).size(12))
                        .padding(12)
                        .width(Fill),
                )
                .height(Fill)
                .into(),
            ),
            HistoryBody::Diff(state) => (diff_title(state), diff_panel(state)),
            HistoryBody::Empty(why) => (
                format!("\"{name}\""),
                centered_note(format!(
                    "{why}\n\nThe live terminal's text is kept only while Wise is open."
                )),
            ),
        };
        column![
            top,
            pills(&h.record, h.shown, 0, |i| m(Msg::HistoryStep(i))),
            container(
                column![
                    container(text(title).size(14).font(BOLD)).padding([8, 12]),
                    body
                ]
                .height(Fill)
            )
            .width(Fill)
            .height(Fill)
            .padding(2)
            .style(|t: &Theme| card_style(t, false)),
        ]
        .spacing(12)
        .height(Fill)
        .into()
    }

    /// At an open gate: the result to review (or the chat when asked). Otherwise the shown step's
    /// terminal.
    fn wizard_body(&self) -> Element<'_, Message> {
        let wf = &self.wf;
        let Some(run) = wf.run.as_ref() else {
            return column![].into();
        };
        if let (Some(gate), false) = (&run.gate, run.peek) {
            let toggle = button(text("Show chat").size(12))
                .on_press(m(Msg::Peek(true)))
                .style(outline);
            let (title, body) = self.gate_panel(gate);
            return column![
                row![text(title).size(14).font(BOLD).width(Fill), toggle]
                    .padding([8, 12])
                    .align_y(iced::Center),
                body
            ]
            .into();
        }
        let none = if run.record.state == WorkflowRunState::Cancelled {
            "The terminals were closed when the run was stopped."
        } else {
            "This step has no terminal."
        };
        let terminal = wf
            .terminal_view(run.shown)
            .unwrap_or_else(|| text(none).style(muted_text).into());
        if run.gate.is_some() {
            return column![
                row![
                    text("Chat").size(14).font(BOLD).width(Fill),
                    button(text("Show result").size(12))
                        .on_press(m(Msg::Peek(false)))
                        .style(outline)
                ]
                .padding([8, 12])
                .align_y(iced::Center),
                container(terminal).width(Fill).height(Fill)
            ]
            .into();
        }
        terminal
    }

    /// Approve / ask for changes at a gate; retry or skip a failed step; stop; close.
    fn run_controls(&self) -> Element<'_, Message> {
        let Some(run) = self.wf.run.as_ref() else {
            return column![].into();
        };
        let record = &run.record;
        let mut controls = row![].spacing(8).align_y(iced::Center);
        let state = record.states.get(record.current).copied();
        match (record.state, state, record.current_step()) {
            (WorkflowRunState::Running, Some(StepState::Waiting), Some(step)) => {
                // The review comes from a tool, not a chat: going back to an agent would reopen
                // the same stale comments. "None" already means "fix nothing".
                let findings = step.confirm == ConfirmView::Findings;
                let mut buttons = row![
                    button(text(approve_label(run)).size(13))
                        .on_press(m(Msg::Approve))
                        .padding([6, 18]).style(primary)
                ]
                .spacing(8);
                if !findings {
                    buttons = buttons.push(
                        button(text("Request changes").size(13))
                            .on_press(m(Msg::Changes))
                            .style(outline)
                            .padding([6, 18]),
                    );
                }
                buttons = buttons.push(
                    button(text("Stop workflow").size(13))
                        .on_press(m(Msg::Stop))
                        .style(outline)
                        .padding([6, 18]),
                );
                let hint = if findings {
                    "Untick the comments you do not want fixed; None sends nothing."
                } else {
                    "Request changes reopens the chat of the agent before this gate so you can \
                     tell it what to fix; the gate reopens when it stops again."
                };
                return container(
                    column![
                        text(&step.prompt).size(14),
                        buttons,
                        text(hint).size(12).style(muted_text),
                    ]
                    .spacing(8),
                )
                .padding(12)
                .width(Fill)
                .style(|t: &Theme| card_style(t, true))
                .into();
            }
            (WorkflowRunState::Running, _, _) => {
                controls = controls
                    .push(
                        button(text("Stop workflow").size(13))
                            .on_press(m(Msg::Stop))
                            .style(outline)
                            .padding([6, 14]),
                    )
                    .push(
                        text("Working in the terminal below. Type there at any time.")
                            .size(12)
                            .style(muted_text),
                    );
            }
            (WorkflowRunState::Failed, _, _) => {
                controls = controls
                    .push(
                        button(text("Retry step").size(13))
                            .on_press(m(Msg::Retry))
                            .padding([6, 14]).style(primary),
                    )
                    .push(
                        button(text("Skip step").size(13))
                            .on_press(m(Msg::Skip))
                            .style(outline)
                            .padding([6, 14]),
                    )
                    .push(
                        button(text("Stop workflow").size(13))
                            .on_press(m(Msg::Stop))
                            .style(outline)
                            .padding([6, 14]),
                    );
            }
            _ => {
                controls = controls.push(
                    button(text("Close run").size(13))
                        .on_press(m(Msg::Close))
                        .padding([6, 14]).style(destructive),
                );
            }
        }
        controls.into()
    }
}

/// "Approve", or at a findings gate how many comments Approve sends on.
fn approve_label(run: &crate::workflows::ActiveRun) -> String {
    match run.gate.as_ref().map(|g| &g.body) {
        Some(crate::workflows::GateBody::Findings(state)) if !state.review.findings.is_empty() => {
            format!("Approve {} selected", state.count())
        }
        _ => "Approve".into(),
    }
}

fn subtitle(step: &Step) -> String {
    let text = match step.kind {
        StepKind::Agent => step.prompt.as_str(),
        StepKind::Confirm => step.prompt.as_str(),
        StepKind::Tool => step.command.as_str(),
    };
    let first = text.lines().next().unwrap_or("").trim();
    let mut shown: String = first.chars().take(34).collect();
    if first.chars().count() > 34 {
        shown.push('…');
    }
    if shown.is_empty() {
        step.kind.label().to_owned()
    } else {
        shown
    }
}

fn add_button<'a>(label: &'a str, kind: StepKind) -> Element<'a, Message> {
    button(text(label).size(12).width(Fill).center())
        .on_press(m(Msg::AddStep(kind)))
        .width(Fill)
        .padding([6, 8])
        .style(outline)
        .into()
}

fn small<'a>(label: &'a str, msg: Msg) -> Element<'a, Message> {
    button(text(label).size(12))
        .on_press(m(msg))
        .style(outline)
        .padding([4, 10])
        .into()
}

/// Past this many steps a cell is too narrow for a name, so one caption names the picked step.
const NAMED_CELLS: usize = 8;

/// A stepper for `record`: numbered circles joined by lines, each step named underneath.
/// The cells share the width equally, so nothing scrolls; `on` says what pressing one does.
fn pills(
    record: &WorkflowRun,
    selected: usize,
    tick: u32,
    on: impl Fn(usize) -> Message,
) -> Element<'_, Message> {
    let stopped = halted(record);
    let count = record.workflow.steps.len();
    let mut cells = row![].align_y(iced::alignment::Vertical::Top);
    for (i, step) in record.workflow.steps.iter().enumerate() {
        let state = record.states[i];
        let reached = state == StepState::Done;
        let pulse = state == StepState::Running && !stopped && tick % 2 == 1;
        let picked = selected == i;
        // A line is lit once the step it leaves is done, and pulses into the running step.
        let line = |into: usize, shown: bool| {
            let link = link_into(record, into, tick);
            container(widget::Space::new())
                .width(Fill)
                .height(2)
                .style(move |t: &Theme| {
                    let k = tokens(t);
                    let color = match link {
                        Link::Idle => k.border,
                        Link::Done => t.palette().success,
                        Link::Flowing(tick) if tick % 2 == 0 => k.accent,
                        Link::Flowing(_) => k.accent.scale_alpha(0.3),
                    };
                    container::Style {
                        background: shown.then(|| color.into()),
                        ..Default::default()
                    }
                })
        };
        let circle = container(
            text(if state == StepState::Failed {
                "!".to_owned()
            } else {
                (i + 1).to_string()
            })
            .size(12),
        )
        .center_x(26)
        .center_y(26)
        .style(move |t: &Theme| {
            let p = t.palette();
            let k = tokens(t);
            let (fill, ink, ring) = match state {
                StepState::Done => (p.success, k.canvas, p.success),
                StepState::Running if !stopped => {
                    let fill = p.warning.scale_alpha(if pulse { 0.7 } else { 1.0 });
                    (fill, k.canvas, p.warning)
                }
                StepState::Waiting if !stopped => (k.hover, p.text, k.accent),
                StepState::Failed => (p.danger, iced::Color::WHITE, p.danger),
                _ => (k.active, k.muted, k.active),
            };
            container::Style {
                background: Some(fill.into()),
                text_color: Some(ink),
                border: iced::Border {
                    color: if picked { k.accent } else { ring },
                    width: if picked { 2.0 } else { 1.0 },
                    radius: 13.0.into(),
                },
                ..Default::default()
            }
        });
        let name = text(&step.name)
            .size(11)
            .center()
            .wrapping(text::Wrapping::WordOrGlyph)
            .style(move |t: &Theme| text::Style {
                color: Some(if picked || reached {
                    t.palette().text
                } else {
                    tokens(t).muted
                }),
            });
        let mut cell = column![
            row![line(i, i > 0), circle, line(i + 1, i + 1 < count)].align_y(iced::Center)
        ]
        .spacing(6)
        .width(Fill);
        if count <= NAMED_CELLS {
            cell = cell.push(container(name).center_x(Fill).padding([0, 4]));
        }
        cells = cells.push(
            button(cell)
                .on_press(on(i))
                .padding([4, 0])
                .width(iced::Length::FillPortion(1))
                .style(ghost),
        );
    }
    let picked = record.workflow.steps.get(selected);
    match picked.filter(|_| count > NAMED_CELLS) {
        Some(step) => column![
            cells,
            container(text(format!("Step {} of {count} · {}", selected + 1, step.name)).size(12))
                .center_x(Fill),
        ]
        .spacing(2)
        .into(),
        None => cells.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wise_domain::Workflow;

    #[test]
    fn links_follow_the_run_and_a_halted_run_never_flows() {
        let flow = Workflow::engineering();
        let mut states = vec![StepState::Pending; flow.steps.len()];
        states[0] = StepState::Done;
        states[1] = StepState::Running;
        assert!(summary(&flow.steps, Some(&states)).starts_with("1 of "));
        let mut record: WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": uuid::Uuid::nil(), "workflow": flow, "project_id": uuid::Uuid::nil(),
            "task": "", "dir": "", "worktree": "", "branch": "", "state": "Running",
            "current": 1, "states": states, "started_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap();
        assert_eq!(link_into(&record, 0, 4), Link::Idle);
        assert_eq!(link_into(&record, 1, 4), Link::Flowing(4));
        assert_eq!(link_into(&record, 2, 4), Link::Idle);
        record.state = WorkflowRunState::Cancelled;
        assert_eq!(link_into(&record, 1, 4), Link::Done);
        assert_eq!(shown_state(StepState::Waiting, true).0, "Stopped");
        assert_eq!(shown_state(StepState::Waiting, false).0, "Waiting");
    }
}
