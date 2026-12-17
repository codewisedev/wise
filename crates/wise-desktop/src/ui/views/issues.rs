//! The issues view.
use crate::ui::components::*;
use crate::ui::theme::{RADIUS_LG, tokens};
use crate::*;
use iced::widget::{column, row};

impl Wise {
    /// "Work in" for a task: tick every folder it works in (a full-stack task takes a backend
    /// and a frontend). The first is where the agent starts; the others open beside it.
    pub(crate) fn sources_picker(&self, issue: &Issue) -> Element<'_, Message> {
        let (main, extras) = self.issue_places(issue);
        let chosen: Vec<Uuid> = main.into_iter().chain(extras).collect();
        let mut list = column![
            text("Work in").size(13),
            checkbox(chosen.is_empty())
                .label("No folder (a private scratch space)")
                .on_toggle(|_| Message::ToggleSource(Uuid::nil())),
        ]
        .spacing(6);
        if let Some(project) = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == issue.project_id)
        {
            for r in project
                .resources
                .iter()
                .filter(|r| r.kind == ResourceKind::Folder)
            {
                let how = if git_folder(&r.location) {
                    "Git, isolated copy"
                } else {
                    "edited directly"
                };
                let id = r.id;
                let rank = chosen.iter().position(|c| *c == id);
                let label = match rank {
                    Some(0) if chosen.len() > 1 => format!("{} · {how} · main", r.title),
                    _ => format!("{} · {how}", r.title),
                };
                list = list.push(
                    checkbox(rank.is_some())
                        .label(label)
                        .on_toggle(move |_| Message::ToggleSource(id)),
                );
            }
        }
        let note = match chosen.len() {
            0 => "A new empty Git repository, private to this run; its files stay in Wise's data folder.".to_owned(),
            1 => "Works in this folder: a Git folder in an isolated copy (your folder is untouched until you merge), a plain folder directly.".to_owned(),
            n => format!(
                "{n} folders: the agent starts in the main one and may also change the others. Each Git folder gets its own isolated copy. Background runs use only the main one."
            ),
        };
        list.push(text(note).size(12).style(muted_text)).into()
    }
    /// "Work in" picker with a line saying what that choice means for the run.
    pub(crate) fn place_picker(&self, project: Uuid) -> Element<'_, Message> {
        let choices = self.place_choices(project);
        let chosen = self.place_for(project);
        let selected = choices.iter().find(|c| c.id == chosen).cloned();
        let others = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == project)
            .map_or(0, |p| {
                p.resources
                    .iter()
                    .filter(|r| r.kind != ResourceKind::Folder)
                    .count()
            });
        let mut note = match selected.as_ref().and_then(|c| c.id) {
            None => "A new empty Git repository, private to this run; its files stay in Wise's data folder.".to_owned(),
            Some(id) => self
                .snapshot
                .projects
                .iter()
                .flat_map(|p| &p.resources)
                .find(|r| r.id == id)
                .map(|r| {
                    if git_folder(&r.location) {
                        "Works in an isolated copy (a Git worktree); your folder is untouched until you merge.".to_owned()
                    } else {
                        "Not a Git repository, so the agent edits this folder directly: there is no isolated copy and no diff.".to_owned()
                    }
                })
                .unwrap_or_default(),
        };
        if others > 0 {
            note.push_str(&format!(
                " {others} other resource(s) (links, documents, remote repositories) are listed to the agent as context."
            ));
        }
        column![
            row![
                text("Work in").size(13).width(70),
                pick_list(choices, selected, Message::RunPlace)
                    .padding([6, 12])
                    .style(picker_style)
                    .menu_style(picker_menu),
            ]
            .spacing(10)
            .align_y(iced::Center),
            text(note).size(12).style(muted_text),
        ]
        .spacing(4)
        .into()
    }
    /// One list row: a tile with the project dot and number, the title over a muted detail line,
    /// and the status on the right (pressing it moves the issue on).
    fn issue_row<'a>(&'a self, issue: &'a Issue) -> Element<'a, Message> {
        let tile = container(
            column![
                text("●").size(9).color(self.project_color(issue.project_id)),
                text(issue.number.to_string()).size(12).font(BOLD),
            ]
            .spacing(2)
            .align_x(iced::Center),
        )
        .center_x(44)
        .center_y(44)
        .style(|t: &Theme| container::Style {
            background: Some(tokens(t).hover.into()),
            border: iced::Border {
                color: tokens(t).border,
                width: 1.0,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        });
        let detail = self
            .relation_line(issue)
            .or_else(|| (!issue.labels.is_empty()).then(|| issue.labels.join(" · ")))
            .or_else(|| issue.description.lines().next().map(str::to_owned))
            .filter(|line| !line.trim().is_empty());
        let mut text_col = column![text(&issue.title).size(14).font(BOLD)].spacing(3);
        if let Some(line) = detail {
            text_col = text_col.push(
                text(line)
                    .size(13)
                    .style(muted_text)
                    .wrapping(text::Wrapping::None),
            );
        }
        container(
            row![
                button(row![tile, text_col.width(Fill)].spacing(14).align_y(iced::Center))
                    .on_press(Message::OpenIssue(issue.id))
                    .padding(0)
                    .width(Fill)
                    .style(|t, s| {
                        let mut style = ghost(t, s);
                        style.text_color = t.palette().text;
                        style
                    }),
                button(tone(issue.status.to_string(), status_tone(issue.status)).size(12))
                    .on_press(Message::Advance(issue.id))
                    .padding([6, 12])
                    .style(outline),
            ]
            .spacing(12)
            .align_y(iced::Center),
        )
        .padding([10, 12])
        .width(Fill)
        .style(card)
        .into()
    }
    pub(crate) fn issues(&self) -> Element<'_, Message> {
        let mut list = column![
            row![
                text("All issues").size(20),
                widget::Space::new().width(Fill),
                button("New issue").on_press(Message::NewIssue).padding([8, 16]).style(primary)
            ]
            .align_y(iced::Center),
            text_input("Search issues  Ctrl+K", &self.search)
                .id("search")
                .on_input(|s| Message::Field("search", s))
                .padding(8).style(input_style)
        ]
        .spacing(10);
        if self.filtered_issues().is_empty() {
            list = list.push(text(if self.search.is_empty() {
                "No issues yet. Use New issue to create one."
            } else {
                "No issues match your search. Press Esc to clear it."
            }));
        }
        for issue in self.filtered_issues() {
            list = list.push(self.issue_row(issue));
        }
        scrollable(list.padding(iced::Padding {
            right: 14.0, // keeps the scrollbar off the rows
            ..Default::default()
        }))
        .height(Fill)
        .into()
    }
    /// What the issue modal shows: the selected issue, or the blank new-issue form.
    pub(crate) fn issue_modal_body(&self) -> Element<'_, Message> {
        if self.issue.is_some() {
            return self.issue_detail();
        }
        column![
            text("New issue").size(22),
            group(
                "Details",
                column![
                    pick_list(
                        self.projects(),
                        self.projects()
                            .into_iter()
                            .find(|p| Some(p.id) == self.project),
                        Message::IssueProject
                    )
                    .placeholder("Project").padding([8, 14]).style(picker_style).menu_style(picker_menu),
                    self.field("Title", &self.form.title, "title"),
                    self.description_editor(),
                    self.label_picker(),
                    self.due_picker(),
                    button("Create issue").on_press(Message::CreateIssue).padding([8, 16]).style(primary),
                    text("You can attach files once the issue is created.")
                        .size(12)
                        .style(muted_text),
                ]
                .spacing(12)
                .into()
            )
        ]
        .spacing(14)
        .padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        })
        .into()
    }
    pub(crate) fn description_editor(&self) -> Element<'_, Message> {
        text_editor(&self.form.body)
            .placeholder("Describe the task: what needs doing, and how you will know it is done.")
            .font(iced::Font::with_name("DejaVu Sans Mono"))
            .on_action(Message::Body)
            .height(130)
            .style(editor_style).into()
    }
    /// Pick from the labels defined in Settings → Board.
    pub(crate) fn label_picker(&self) -> Element<'_, Message> {
        let defined = &self.snapshot.settings.labels;
        let mut names: Vec<&String> = defined.iter().collect();
        // A label the task already has stays visible even if it was deleted from the list.
        names.extend(self.form.labels.iter().filter(|l| !defined.contains(l)));
        let head = row![
            container(text("Labels").size(12).style(muted_text)).width(Fill),
            button(text("Manage labels").size(12))
                .on_press(Message::OpenBoardSettings)
                .style(button::text)
                .padding(0),
        ];
        if names.is_empty() {
            return column![
                head,
                text("No labels yet. Create them in Settings → Board, then pick them here.")
                    .size(13)
                    .style(muted_text)
            ]
            .spacing(6)
            .into();
        }
        let chips = names.into_iter().map(|name| {
            let chip = button(text(name).size(12))
                .padding([3, 10])
                .on_press(Message::ToggleLabel(name.clone())).style(primary);
            if self.form.labels.contains(name) {
                chip.into()
            } else {
                chip.style(outline).into()
            }
        });
        column![head, row(chips).spacing(6).wrap().vertical_spacing(6)]
            .spacing(6)
            .into()
    }
    /// A date button that opens a month calendar.
    pub(crate) fn due_picker(&self) -> Element<'_, Message> {
        let day = self.due_day();
        let label = day.map_or("No due date".to_owned(), |d| {
            d.format("%a, %b %-d, %Y").to_string()
        });
        let mut bar = row![
            button(row![text(label).size(13), text("▾").size(12)].spacing(10))
                .on_press(Message::CalToggle)
                .style(outline)
                .padding([6, 12]),
        ]
        .spacing(8)
        .align_y(iced::Center);
        if day.is_some() {
            bar = bar.push(
                button(text("Clear").size(12))
                    .on_press(Message::CalClear)
                    .style(button::text),
            );
        }
        let mut col = column![text("Due date").size(12).style(muted_text), bar].spacing(6);
        if self.cal_open {
            col = col.push(self.calendar(day));
        }
        col.into()
    }
    pub(crate) fn calendar(&self, selected: Option<chrono::NaiveDate>) -> Element<'_, Message> {
        const CELL: f32 = 36.0;
        let month = self.cal_month;
        let today = Utc::now().date_naive();
        let total = shift_month(month, 1)
            .signed_duration_since(month)
            .num_days() as u32;
        let lead = month.weekday().num_days_from_monday();
        let nav = row![
            button(text("‹").size(14))
                .on_press(Message::CalMonth(-1))
                .style(button::text),
            container(text(month.format("%B %Y").to_string()).font(BOLD).size(14))
                .width(Fill)
                .center_x(Fill),
            button(text("›").size(14))
                .on_press(Message::CalMonth(1))
                .style(button::text),
        ]
        .align_y(iced::Center);
        let weekdays = row(["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].map(|d| {
            container(text(d).size(11).style(muted_text))
                .width(CELL)
                .center_x(CELL)
                .into()
        }));
        let mut grid = column![].spacing(2);
        let mut cell = 0;
        while cell < lead + total {
            let mut week = row![].spacing(2);
            for _ in 0..7 {
                let n = cell as i64 - lead as i64 + 1;
                let day = (n >= 1 && n <= total as i64)
                    .then(|| month.with_day(n as u32))
                    .flatten();
                week = week.push(match day {
                    Some(d) => {
                        let label = text(d.day().to_string())
                            .size(13)
                            .width(Fill)
                            .align_x(iced::Center)
                            .font(if d == today {
                                BOLD
                            } else {
                                iced::Font::DEFAULT
                            });
                        let b = button(label)
                            .width(CELL)
                            .padding([6, 0])
                            .on_press(Message::CalPick(d)).style(primary);
                        let b: Element<'_, Message> = if Some(d) == selected {
                            b.into()
                        } else {
                            b.style(button::text).into()
                        };
                        b
                    }
                    None => container(text("")).width(CELL).into(),
                });
                cell += 1;
            }
            grid = grid.push(week);
        }
        container(column![nav, weekdays, grid].spacing(6))
            .padding(10)
            .width(iced::Length::Shrink)
            .style(card)
            .into()
    }
    /// Above a subtask: the task it belongs to, as its own card that opens that task.
    pub(crate) fn parent_card(&self, issue: &Issue) -> Element<'_, Message> {
        let parent = issue
            .parent_id
            .and_then(|id| self.snapshot.issues.iter().find(|i| i.id == id));
        let Some(parent) = parent else {
            return match issue.external.as_ref().filter(|e| e.parent.is_some()) {
                Some(e) => group(
                    "Subtask of",
                    text(format!(
                        "A {} task that is not assigned to you, so it is not imported.",
                        e.source
                    ))
                    .size(13)
                    .style(muted_text)
                    .into(),
                ),
                None => widget::Space::new().into(),
            };
        };
        group(
            "Subtask of",
            button(
                row![
                    text("●")
                        .size(11)
                        .color(self.project_color(parent.project_id)),
                    text(format!("WISE-{}", parent.number))
                        .size(12)
                        .font(iced::Font::MONOSPACE),
                    text(&parent.title).width(Fill),
                    tone(format!("● {}", parent.status), status_tone(parent.status)).size(12),
                ]
                .spacing(8)
                .align_y(iced::Center),
            )
            .on_press(Message::SelectIssue(parent.id))
            .width(Fill)
            .style(button::text)
            .into(),
        )
    }
    /// Below a task: its subtasks, each its own card, plus a field to add one.
    pub(crate) fn subtasks_card(&self, issue: &Issue) -> Element<'_, Message> {
        let subs = self.subtasks_of(issue.id);
        let mut list = column![].spacing(8);
        for sub in &subs {
            list = list.push(
                button(
                    row![
                        text("↳").size(14).style(muted_text),
                        text(format!("WISE-{}", sub.number))
                            .size(12)
                            .font(iced::Font::MONOSPACE),
                        text(&sub.title).width(Fill),
                        tone(format!("● {}", sub.status), status_tone(sub.status)).size(12),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                )
                .on_press(Message::SelectIssue(sub.id))
                .width(Fill)
                .padding(10)
                .style(outline),
            );
        }
        let done = subs.iter().filter(|i| i.status == Status::Done).count();
        let title = if subs.is_empty() {
            "Subtasks".to_owned()
        } else {
            format!("Subtasks · {done} of {} done", subs.len())
        };
        let ready = !self.form.subtask.trim().is_empty() && !self.busy;
        group_owned(
            title,
            column![
                list,
                row![
                    text_input("Add a subtask…", &self.form.subtask)
                        .on_input(|s| Message::Field("subtask", s))
                        .on_submit(Message::AddSubtask)
                        .padding(10)
                        .width(Fill).style(input_style),
                    button("Add").on_press_maybe(ready.then_some(Message::AddSubtask)).padding([8, 16]).style(primary),
                ]
                .spacing(8),
            ]
            .spacing(10)
            .into(),
        )
    }
    pub(crate) fn issue_detail(&self) -> Element<'_, Message> {
        let Some(issue) = self.current_issue() else {
            return text("Select an issue").into();
        };
        let mut comments = column![].spacing(6);
        for c in self
            .snapshot
            .comments
            .iter()
            .filter(|c| c.issue_id == issue.id)
        {
            comments =
                comments.push(text(format!("{}  {}", c.at.format("%b %d %H:%M"), c.text)).size(13));
        }
        let mut files = column![].spacing(4);
        for a in self
            .snapshot
            .attachments
            .iter()
            .filter(|a| a.issue_id == issue.id)
        {
            files = files.push(
                row![
                    text(&a.name).size(13),
                    text(a.path.display().to_string())
                        .size(11)
                        .font(iced::Font::MONOSPACE)
                        .style(muted_text),
                ]
                .spacing(10),
            );
        }
        if !self.files.is_empty() {
            files = files.push(
                text(format!("{} more waiting…", self.files.len()))
                    .size(12)
                    .style(muted_text),
            );
        }
        let mut runs = row![].spacing(8);
        for run in self
            .snapshot
            .runs
            .iter()
            .rev()
            .filter(|r| r.issue_id == issue.id)
            .take(4)
        {
            runs = runs.push(
                button(text(format!(
                    "{:?} · {}",
                    run.state,
                    &run.id.to_string()[..8]
                )))
                .on_press(Message::SelectRun(run.id)).padding([8, 16]).style(primary),
            );
        }
        // The modal around this already scrolls.
        column![
            row![
                container(
                    text(format!("WISE-{}", issue.number))
                        .size(18)
                        .font(iced::Font::MONOSPACE)
                )
                .width(Fill),
                button(text(format!("{} →", issue.status))).on_press(Message::Advance(issue.id)).padding([8, 16]).style(primary),
            ]
            .align_y(iced::Center),
            self.parent_card(issue),
            group(
                "Details",
                column![
                    self.field("Title", &self.form.title, "title"),
                    self.description_editor(),
                    self.label_picker(),
                    self.due_picker(),
                    button("Save issue").on_press(Message::SaveIssue).padding([8, 16]).style(primary),
                ]
                .spacing(12)
                .into()
            ),
            self.subtasks_card(issue),
            group(
                "Agent",
                self.issue_run_controls(issue)
            ),
            group(
                "Attachments",
                column![self.drop_zone(), files].spacing(10).into()
            ),
            // Notes are what people wrote; activity is what the agents did.
            group(
                "Notes",
                column![
                    row![
                        self.field("Write a note", &self.form.note, "note"),
                        button("Add note").on_press(Message::AddComment).padding([8, 16]).style(primary),
                    ]
                    .spacing(10),
                    comments,
                ]
                .spacing(10)
                .into()
            ),
            group("Activity", runs.into()),
        ]
        .spacing(14)
        .padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        })
        .into()
    }
}
