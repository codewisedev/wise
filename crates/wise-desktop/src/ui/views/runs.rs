//! The runs view.
use crate::ui::components::*;
use crate::*;
use iced::widget::{column, row};

impl Wise {
    pub(crate) fn runs(&self) -> Element<'_, Message> {
        let mut list = column![text("Execution history").size(18)].spacing(10);
        // Workflows and single agents share one list, newest first.
        let mut cards = Vec::new();
        if let Some(run) = &self.wf.run {
            let (done, total) = (
                run.record
                    .states
                    .iter()
                    .filter(|s| **s == wise_domain::StepState::Done)
                    .count(),
                run.record.states.len(),
            );
            let live = run.record.state == wise_domain::WorkflowRunState::Running;
            cards.push((
                run.record.started_at,
                history_card(
                    match run.record.state {
                        wise_domain::WorkflowRunState::Completed => "✓",
                        wise_domain::WorkflowRunState::Failed => "✕",
                        _ if live => "●",
                        _ => "○",
                    },
                    match run.record.state {
                        wise_domain::WorkflowRunState::Completed => Tone::Good,
                        wise_domain::WorkflowRunState::Failed => Tone::Bad,
                        _ if live => Tone::Warn,
                        _ => Tone::Neutral,
                    },
                    format!("Workflow · {}", run.record.workflow.name),
                    format!("{done} of {total} steps"),
                    self.wf.history.is_none() && self.show_workflow,
                    Message::ShowWorkflowRun,
                ),
            ));
        }
        // Earlier workflow runs, newest first: each opens read-only with its steps.
        let live_id = self.wf.run.as_ref().map(|r| r.record.id);
        let mut past: Vec<&wise_domain::WorkflowRun> = self
            .snapshot
            .workflow_runs
            .iter()
            .filter(|r| Some(r.id) != live_id)
            .collect();
        past.sort_by_key(|r| std::cmp::Reverse(r.started_at));
        for record in past.into_iter().take(30) {
            let done = record
                .states
                .iter()
                .filter(|s| **s == wise_domain::StepState::Done)
                .count();
            let open = self
                .wf
                .history
                .as_ref()
                .is_some_and(|h| h.record.id == record.id);
            let (mark, level) = match record.state {
                wise_domain::WorkflowRunState::Completed => ("✓", Tone::Good),
                wise_domain::WorkflowRunState::Failed => ("✕", Tone::Bad),
                wise_domain::WorkflowRunState::Running => ("●", Tone::Warn),
                _ => ("○", Tone::Neutral),
            };
            cards.push((
                record.started_at,
                history_card(
                    mark,
                    level,
                    format!("Workflow · {}", record.workflow.name),
                    format!(
                        "{:?} · {done} of {} steps\n{}",
                        record.state,
                        record.states.len(),
                        record.started_at.format("%b %d %H:%M")
                    ),
                    open,
                    Message::Workflow(workflows::Msg::OpenHistory(record.id)),
                ),
            ));
        }
        if self.snapshot.runs.is_empty() && self.snapshot.workflow_runs.is_empty() {
            list = list.push(text("No runs yet. Open an issue and click Run agent."));
        }
        for run in self.snapshot.runs.iter().rev() {
            let title = self
                .snapshot
                .issues
                .iter()
                .find(|i| i.id == run.issue_id)
                .map(|i| i.title.as_str())
                .unwrap_or("Issue");
            let live = self.sessions.get(run.id).is_some_and(|s| !s.ended);
            // Highlighted like an open workflow entry, but not while a workflow is on screen.
            let selected =
                Some(run.id) == self.run && !self.show_workflow && self.wf.history.is_none();
            let (mark, level) = match run.state {
                RunState::Completed => ("✓", Tone::Good),
                RunState::Failed => ("✕", Tone::Bad),
                RunState::Running | RunState::Queued => ("●", Tone::Warn),
                _ => ("○", Tone::Neutral),
            };
            cards.push((
                run.started_at,
                history_card(
                    if live { "●" } else { mark },
                    if live { Tone::Warn } else { level },
                    title.to_owned(),
                    format!("{:?} · {}", run.state, run.started_at.format("%b %d %H:%M")),
                    selected,
                    Message::SelectRun(run.id),
                ),
            ));
        }
        cards.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        for (_, card) in cards {
            list = list.push(card);
        }
        // Every layout below puts this list in a scrollbar, so the gap is made once, here.
        let list = list.padding(iced::Padding {
            right: 14.0,
            ..Default::default()
        });
        if self.show_workflow {
            return self.workflow_wizard(list);
        }
        if let Some(run_id) = self.terminal_run
            && let Some(terminal) = self.sessions.view(run_id)
        {
            return self.terminal_panel(list, run_id, terminal);
        }
        let mut detail = column![text("Transcript & review").size(22)].spacing(12);
        for request in self
            .snapshot
            .permissions
            .iter()
            .filter(|p| Some(p.run_id) == self.run)
        {
            let mut options = row![].spacing(8);
            for option in &request.options {
                options = options.push(
                    button(text(&option.name))
                        .on_press(Message::Execute(Command::ResolvePermission {
                            id: request.id,
                            option: Some(option.id.clone()),
                        }))
                        .padding([8, 16])
                        .style(primary),
                );
            }
            options = options.push(
                button("Dismiss")
                    .on_press(Message::Execute(Command::ResolvePermission {
                        id: request.id,
                        option: None,
                    }))
                    .padding([8, 16])
                    .style(destructive),
            );
            detail = detail.push(
                container(
                    column![
                        text(&request.title).size(18),
                        text(&request.details).size(12),
                        options
                    ]
                    .spacing(10),
                )
                .padding(14)
                .style(card),
            );
        }
        let export = group(
                "Export transcript",
                column![
                    row![
                        text_input("Where to save the transcript", &self.form.source)
                            .on_input(|s| Message::Field("source", s))
                            .padding(10)
                            .width(Fill).style(input_style),
                        button("Browse…").on_press(Message::BrowseExport).style(outline),
                        button("Export").on_press_maybe(
                            (!self.form.source.trim().is_empty() && self.run.is_some())
                                .then_some(Message::Export)
                        ).padding([8, 16]).style(primary),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                    text("Saves every recorded event of this run as text. An existing file is never overwritten.")
                        .size(12)
                        .style(muted_text),
                ]
                .spacing(8)
                .into(),
            );
        if let Some(run) = self.snapshot.runs.iter().find(|r| Some(r.id) == self.run) {
            // One way to continue a run: its own chat, when the agent kept one.
            let reopenable = run.state.terminal()
                && (run.provider == Provider::Codex
                    || (run.provider == Provider::Claude && run.session_id.is_some()))
                && self.sessions.get(run.id).is_none();
            let folder = run.workdir.clone().unwrap_or_else(|| run.worktree.clone());
            let mut actions = row![
                button("Refresh diff")
                    .on_press(Message::Diff)
                    .padding([8, 16])
                    .style(secondary),
                button("Copy output")
                    .on_press(Message::CopyTranscript)
                    .padding([8, 16])
                    .style(secondary),
                button("Open in VS Code")
                    .on_press(Message::OpenEditor(folder))
                    .padding([8, 16])
                    .style(secondary),
            ]
            .spacing(8);
            if run.state.terminal() {
                if reopenable {
                    actions = actions.push(
                        button("Reopen chat")
                            .on_press(Message::ReopenChat(run.id))
                            .padding([8, 16])
                            .style(primary),
                    );
                }
                actions = actions.push(
                    button(if run.in_place {
                        "Retry in the same folder"
                    } else {
                        "Retry in a new copy"
                    })
                    .on_press(Message::Execute(Command::RetryRun(run.id)))
                    .padding([8, 16])
                    .style(secondary),
                );
                if run.session_id.is_some() && !reopenable {
                    actions = actions.push(
                        button("Resume")
                            .on_press(Message::Execute(Command::ResumeRun {
                                run_id: run.id,
                                prompt: self.prompt.clone(),
                            }))
                            .padding([8, 16])
                            .style(secondary),
                    );
                }
            } else {
                actions = actions.push(
                    button("Cancel")
                        .on_press(Message::Execute(Command::CancelRun(run.id)))
                        .padding([8, 16])
                        .style(destructive),
                );
            }
            detail = detail
                .push(
                    row![
                        tone(format!("● {:?}", run.state), run_tone(run.state)).size(12),
                        text(match self.tokens_of(run) {
                            (0, 0) => "No token usage logged".to_owned(),
                            (input, output) => format!("{input} input / {output} output tokens"),
                        })
                        .size(12)
                    ]
                    .spacing(10),
                )
                .push(
                    text(format!(
                        "{}: {}",
                        if run.in_place {
                            "Edited directly"
                        } else {
                            "Worktree"
                        },
                        run.worktree.display()
                    ))
                    .size(11)
                    .font(iced::Font::MONOSPACE),
                )
                .push(actions);
            if !reopenable {
                detail =
                    detail.push(self.field("Follow-up prompt for resume", &self.prompt, "prompt"));
            }
            detail = detail.push(export);
            if let Some(error) = &run.error {
                detail = detail.push(text(error).color(iced::Color::from_rgb8(255, 135, 135)));
            }
        }
        detail = detail.push(
            row![
                button("Older events")
                    .on_press(Message::OlderEvents)
                    .padding([8, 16])
                    .style(secondary),
                button("Latest")
                    .on_press(Message::LatestEvents)
                    .padding([8, 16])
                    .style(secondary),
                checkbox(self.markdown)
                    .label("Render Markdown")
                    .on_toggle(Message::Markdown)
            ]
            .spacing(12),
        );
        if self.markdown {
            detail = detail.push(
                scrollable(markdown::view(&self.parsed, self.theme()).map(Message::Link))
                    .height(240),
            );
        } else {
            detail = detail.push(
                text_editor(&self.transcript)
                    .on_action(Message::Transcript)
                    .font(iced::Font::MONOSPACE)
                    .height(240)
                    .style(editor_style),
            );
        }
        detail = detail.push(self.diff_view());
        row![
            scrollable(list).width(260),
            scrollable(detail.padding(iced::Padding {
                right: 16.0,
                ..Default::default()
            }))
            .width(Fill)
        ]
        .spacing(20)
        .height(Fill)
        .into()
    }
    /// One line under the provider picker: is the CLI on this computer, and did it answer.
    /// Models the provider CLI offers, plus "Default" and a saved value it no longer lists.
    pub(crate) fn model_picker(&self) -> Element<'_, Message> {
        let listed = self
            .catalog
            .iter()
            .find(|(p, ..)| *p == self.provider)
            .map(|(_, models, _)| models.clone())
            .unwrap_or_default();
        if listed.is_empty() {
            return self.field("Model (optional)", &self.form.model, "model");
        }
        let mut options = vec![catalog::ModelChoice {
            id: String::new(),
            label: "Default (the CLI's own setting)".into(),
        }];
        options.extend(listed);
        if !self.form.model.is_empty() && !options.iter().any(|m| m.id == self.form.model) {
            options.push(catalog::ModelChoice {
                id: self.form.model.clone(),
                label: format!("{} (saved)", self.form.model),
            });
        }
        let selected = options.iter().find(|m| m.id == self.form.model).cloned();
        column![
            text("Model").size(12).style(muted_text),
            pick_list(options, selected, |m| Message::Model(m.id))
                .width(Fill)
                .padding([9, 12])
                .style(picker_style)
                .menu_style(picker_menu)
        ]
        .spacing(4)
        .into()
    }
    /// The agent's standing prompt: a Markdown editor, or its rendered preview.
    pub(crate) fn prompt_editor(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = if self.prompt_preview {
            let shown: Element<'_, Message> = if self.form.agent_prompt.text().trim().is_empty() {
                text("Nothing to preview yet.")
                    .size(13)
                    .style(muted_text)
                    .into()
            } else {
                markdown::view(&self.prompt_parsed, self.theme()).map(Message::Link)
            };
            container(scrollable(container(shown).padding(12).width(Fill)).height(PROMPT_HEIGHT))
                .width(Fill)
                .style(card)
                .into()
        } else {
            text_editor(&self.form.agent_prompt)
                .font(iced::Font::MONOSPACE)
                .placeholder(
                    "# Role\nYou are a careful reviewer.\n\n- Explain risks before changing code.",
                )
                .on_action(Message::AgentPrompt)
                .height(PROMPT_HEIGHT)
                .style(editor_style)
                .into()
        };
        column![
            row![
                text("Agent prompt").size(17),
                widget::Space::new().width(Fill),
                text("Preview").size(12).style(muted_text),
                toggler(self.prompt_preview).on_toggle(Message::PromptPreview),
            ]
            .spacing(8)
            .align_y(iced::Center),
            text("Markdown. Standing instructions put in front of every task this agent is given.")
                .size(12)
                .style(muted_text),
            body
        ]
        .spacing(8)
        .into()
    }
    /// The provider's own MCP servers; ticking some limits this agent to just those.
    pub(crate) fn mcp_picker(&self) -> Element<'_, Message> {
        let mut out = column![
            text("MCP servers").size(17),
            text("Leave all unticked to allow every server the CLI has. Tick some to allow only those.")
                .size(12)
                .style(muted_text)
        ]
        .spacing(8);
        let theirs: Vec<_> = self
            .mcp
            .iter()
            .filter(|s| s.provider == self.provider && s.locked.is_none() && s.enabled)
            .collect();
        if theirs.is_empty() {
            let note = if self.manage_loaded.0 {
                "No MCP servers found for this provider."
            } else {
                "Loading…"
            };
            return out.push(text(note).size(12).style(muted_text)).into();
        }
        for server in theirs {
            let name = server.name.clone();
            let target: String = server.target.chars().take(90).collect();
            out = out.push(
                column![
                    checkbox(self.form.mcp_servers.contains(&server.name))
                        .label(&server.name)
                        .on_toggle(move |value| Message::ToggleMcpServer(name.clone(), value)),
                    text(target)
                        .size(11)
                        .font(iced::Font::MONOSPACE)
                        .style(muted_text)
                ]
                .spacing(1),
            );
        }
        out.into()
    }
    /// Wise's own reusable skills, then the ones this provider's CLI already has (filterable).
    pub(crate) fn skills_picker(&self) -> Element<'_, Message> {
        const SHOWN: usize = 40;
        let mut out = column![text("Skills").size(17)].spacing(8);
        if !self.snapshot.skills.is_empty() {
            out = out.push(text("Your skills").size(12).style(muted_text));
            for skill in &self.snapshot.skills {
                let id = skill.id;
                out = out.push(
                    checkbox(self.form.skill_ids.contains(&id))
                        .label(&skill.name)
                        .on_toggle(move |value| Message::ToggleSkill(id, value)),
                );
            }
        }
        let theirs = self
            .catalog
            .iter()
            .find(|(p, ..)| *p == self.provider)
            .map(|(_, _, skills)| skills.as_slice())
            .unwrap_or_default();
        out = out.push(
            text(format!("{} skills ({} found)", self.provider, theirs.len()))
                .size(12)
                .style(muted_text),
        );
        if theirs.is_empty() {
            return out
                .push(text("None found for this provider on this computer.").size(12))
                .into();
        }
        out = out.push(self.field("Filter skills", &self.form.skill_filter, "skill_filter"));
        let needle = self.form.skill_filter.to_lowercase();
        let picked = |s: &&catalog::ServiceSkill| self.form.service_skills.contains(&s.name);
        let matching = |s: &&catalog::ServiceSkill| {
            needle.is_empty()
                || s.name.to_lowercase().contains(&needle)
                || s.description.to_lowercase().contains(&needle)
        };
        // Chosen skills stay on top so a filter never hides what is already selected.
        let rows: Vec<_> = theirs
            .iter()
            .filter(picked)
            .chain(theirs.iter().filter(|s| !picked(s) && matching(s)))
            .collect();
        for skill in rows.iter().take(SHOWN) {
            let name = skill.name.clone();
            let description: String = skill.description.chars().take(90).collect();
            out = out.push(
                column![
                    checkbox(self.form.service_skills.contains(&skill.name))
                        .label(&skill.name)
                        .on_toggle(move |value| Message::ToggleServiceSkill(name.clone(), value)),
                    text(description).size(11).style(muted_text)
                ]
                .spacing(1),
            );
        }
        if rows.len() > SHOWN {
            out = out.push(
                text(format!(
                    "{} more: type in the filter to narrow the list.",
                    rows.len() - SHOWN
                ))
                .size(12)
                .style(muted_text),
            );
        }
        out.into()
    }
}
