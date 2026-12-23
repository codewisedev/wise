//! The issues view.
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::*;
use chrono::{Local, NaiveDateTime, TimeZone, Timelike};
use iced::widget::{column, row};

/// What the reminder picker currently shows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pick {
    /// First day of the month on screen.
    pub(crate) month: chrono::NaiveDate,
    pub(crate) day: chrono::NaiveDate,
    /// 1 to 12.
    pub(crate) hour: u32,
    pub(crate) minute: u32,
    pub(crate) pm: bool,
}

impl Pick {
    pub(crate) fn at_time(at: NaiveDateTime) -> Self {
        let (pm, hour) = at.hour12();
        Self {
            month: first_of_month(at.date()),
            day: at.date(),
            hour,
            minute: at.minute(),
            pm,
        }
    }
    /// The 24-hour clock time.
    pub(crate) fn time_of_day(self) -> (u32, u32) {
        (self.hour % 12 + if self.pm { 12 } else { 0 }, self.minute)
    }
    fn at(self) -> Option<DateTime<Utc>> {
        let (hour, minute) = self.time_of_day();
        self.day.and_hms_opt(hour, minute, 0).and_then(from_local)
    }
}

fn picker_card(theme: &Theme) -> container::Style {
    let mut style = card(theme);
    style.background = Some(tokens(theme).raised.into());
    style.border.radius = 20.0.into();
    style
}

/// A round day: filled when chosen, ringed when it is today.
fn day_style(theme: &Theme, status: button::Status, on: bool, today: bool) -> button::Style {
    let k = tokens(theme);
    let accent = k.accent;
    button::Style {
        background: match status {
            _ if on => Some(accent.into()),
            button::Status::Hovered => Some(k.hover.into()),
            _ => None,
        },
        text_color: match status {
            _ if on => Color::WHITE,
            button::Status::Disabled => k.muted.scale_alpha(0.5),
            _ => theme.palette().text,
        },
        border: iced::Border {
            color: if today { accent } else { Color::TRANSPARENT },
            width: 1.0,
            radius: 18.0.into(),
        },
        ..Default::default()
    }
}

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
                    .placeholder("Project")
                    .padding([8, 14])
                    .style(picker_style)
                    .menu_style(picker_menu),
                    self.field("Title", &self.form.title, "title"),
                    self.description_editor(),
                    self.label_picker(),
                    self.due_picker(),
                    self.reminder_picker(self.form.remind),
                    button("Create issue")
                        .on_press(Message::CreateIssue)
                        .padding([8, 16])
                        .style(primary),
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
            .style(editor_style)
            .into()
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
                .on_press(Message::ToggleLabel(name.clone()))
                .style(primary);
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
            col = col.push(
                container(self.calendar(
                    self.cal_month,
                    day,
                    None,
                    Message::CalMonth,
                    Message::CalPick,
                ))
                .padding(12)
                .style(picker_card),
            );
        }
        col.into()
    }
    /// Presets and a typed time for the task's one reminder.
    fn reminder_picker<'a>(&'a self, current: Option<DateTime<Utc>>) -> Element<'a, Message> {
        let now = Utc::now();
        let today = Local::now().date_naive();
        let preset = |label: &'a str, at: Option<DateTime<Utc>>| {
            button(text(label).size(12))
                .on_press_maybe(
                    at.filter(|at| *at > now)
                        .map(|at| Message::SetReminder(Some(at))),
                )
                .padding([5, 10])
                .style(outline)
        };
        let shown = current.map_or("No reminder".to_owned(), |at| {
            at.with_timezone(&Local)
                .format("Reminds %a, %b %-d at %H:%M")
                .to_string()
        });
        let mut head = row![text(shown).size(13)].spacing(8).align_y(iced::Center);
        if current.is_some() {
            head = head.push(
                button(text("Clear").size(12))
                    .on_press(Message::SetReminder(None))
                    .style(button::text),
            );
        }
        let picker = self.form.picker;
        let toggle = button(
            text(if picker.is_some() {
                "Close picker"
            } else {
                "Pick date & time"
            })
            .size(12),
        )
        .on_press(Message::RemindPicker(match picker {
            Some(_) => None,
            None => Some(Pick::at_time(
                current
                    .filter(|at| *at > now)
                    .unwrap_or(now + chrono::Duration::hours(1))
                    .with_timezone(&Local)
                    .naive_local(),
            )),
        }))
        .padding([5, 10])
        .style(outline);
        column![
            text("Reminder").size(12).style(muted_text),
            head,
            row![
                preset("In 1 hour", Some(now + chrono::Duration::hours(1))),
                preset("Tomorrow 9:00", today.succ_opt().and_then(at_nine)),
                preset("Due day 9:00", self.due_day().and_then(at_nine)),
                toggle,
            ]
            .spacing(8)
            .wrap(),
        ]
        .push(picker.map(|pick| self.date_time_picker(pick)))
        .spacing(6)
        .into()
    }
    /// A month grid, Sunday first. Days before `min` cannot be picked.
    fn calendar<'a>(
        &self,
        month: chrono::NaiveDate,
        selected: Option<chrono::NaiveDate>,
        min: Option<chrono::NaiveDate>,
        turn: impl Fn(i32) -> Message,
        pick: impl Fn(chrono::NaiveDate) -> Message,
    ) -> Element<'a, Message> {
        const CELL: f32 = 40.0;
        let today = Local::now().date_naive();
        let total = shift_month(month, 1)
            .signed_duration_since(month)
            .num_days() as u32;
        let lead = month.weekday().num_days_from_sunday();
        let arrow = |glyph, delta| {
            button(text(glyph).size(18))
                .on_press(turn(delta))
                .padding([0, 10])
                .style(ghost)
        };
        let nav = row![
            text(month.format("%B %Y").to_string())
                .font(BOLD)
                .size(15)
                .width(Fill),
            arrow("‹", -1),
            arrow("›", 1),
        ]
        .align_y(iced::Center);
        let weekdays = row(["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"].map(|d| {
            container(text(d).size(10).font(BOLD).style(muted_text))
                .width(CELL)
                .center_x(CELL)
                .into()
        }));
        let mut grid = column![].spacing(2);
        let mut cell = 0;
        while cell < lead + total {
            let mut week = row![];
            for _ in 0..7 {
                let n = cell as i64 - lead as i64 + 1;
                let day = (n >= 1 && n <= total as i64)
                    .then(|| month.with_day(n as u32))
                    .flatten();
                week = week.push(match day {
                    Some(d) => {
                        let on = Some(d) == selected;
                        let label = text(d.day().to_string())
                            .size(13)
                            .width(Fill)
                            .height(Fill)
                            .align_x(iced::Center)
                            .align_y(iced::Center)
                            .font(if on || d == today {
                                BOLD
                            } else {
                                iced::Font::DEFAULT
                            });
                        Element::from(
                            button(label)
                                .width(CELL)
                                .height(CELL)
                                .padding(0)
                                .on_press_maybe(min.is_none_or(|m| d >= m).then(|| pick(d)))
                                .style(move |t: &Theme, status| {
                                    day_style(t, status, on, d == today)
                                }),
                        )
                    }
                    None => widget::Space::new().width(CELL).height(CELL).into(),
                });
                cell += 1;
            }
            grid = grid.push(week);
        }
        column![nav, weekdays, grid]
            .spacing(8)
            .width(CELL * 7.0)
            .into()
    }
    /// Calendar, then hour, minute and AM/PM, then the button that keeps the choice.
    fn date_time_picker<'a>(&self, chosen: Pick) -> Element<'a, Message> {
        let today = Local::now().date_naive();
        let change = move |next: Pick| Message::RemindPicker(Some(next));
        let calendar = self.calendar(
            chosen.month,
            Some(chosen.day),
            Some(today),
            move |delta| {
                change(Pick {
                    month: shift_month(chosen.month, delta),
                    ..chosen
                })
            },
            move |day| change(Pick { day, ..chosen }),
        );
        let digits = |range: std::ops::RangeInclusive<u32>| -> Vec<String> {
            range.map(|n| format!("{n:02}")).collect()
        };
        let hour = pick_list(
            digits(1..=12),
            Some(format!("{:02}", chosen.hour)),
            move |h| {
                change(Pick {
                    hour: h.parse().unwrap_or(chosen.hour),
                    ..chosen
                })
            },
        )
        .padding([6, 10])
        .menu_height(220)
        .style(picker_style)
        .menu_style(picker_menu);
        let minute = pick_list(
            digits(0..=59),
            Some(format!("{:02}", chosen.minute)),
            move |m| {
                change(Pick {
                    minute: m.parse().unwrap_or(chosen.minute),
                    ..chosen
                })
            },
        )
        .padding([6, 10])
        .menu_height(220)
        .style(picker_style)
        .menu_style(picker_menu);
        let half = |label, pm| {
            let half = button(text(label).size(12).font(BOLD))
                .on_press(change(Pick { pm, ..chosen }))
                .padding([6, 12]);
            if chosen.pm == pm {
                half.style(primary)
            } else {
                half.style(ghost)
            }
        };
        let time = row![
            text("Time").size(14).font(BOLD).width(Fill),
            hour,
            text(":").size(15),
            minute,
            row![half("AM", false), half("PM", true)],
        ]
        .spacing(6)
        .align_y(iced::Center);
        let at = chosen.at().filter(|at| *at > Utc::now());
        let mut content = column![
            calendar,
            horizontal_rule(1),
            time,
            button(
                text("Set reminder")
                    .size(13)
                    .width(Fill)
                    .align_x(iced::Center)
            )
            .on_press_maybe(at.map(|at| Message::SetReminder(Some(at))))
            .width(Fill)
            .padding([8, 14])
            .style(primary),
        ]
        .spacing(12);
        if at.is_none() {
            content = content.push(
                text("Pick a time in the future.")
                    .size(12)
                    .style(muted_text),
            );
        }
        container(content.width(40.0 * 7.0))
            .padding(16)
            .style(picker_card)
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
                        .width(Fill)
                        .style(input_style),
                    button("Add")
                        .on_press_maybe(ready.then_some(Message::AddSubtask))
                        .padding([8, 16])
                        .style(primary),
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
                .on_press(Message::SelectRun(run.id))
                .padding([8, 16])
                .style(primary),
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
                button("Save issue")
                    .on_press(Message::SaveIssue)
                    .padding([8, 16])
                    .style(primary),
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
                    self.reminder_picker(issue.remind_at),
                ]
                .spacing(12)
                .into()
            ),
            self.subtasks_card(issue),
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
                        button("Add note")
                            .on_press(Message::AddComment)
                            .padding([8, 16])
                            .style(primary),
                    ]
                    .spacing(10),
                    comments,
                ]
                .spacing(10)
                .into()
            ),
            group("Agent", self.issue_run_controls(issue)),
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

/// A local wall-clock time as UTC; `None` for a time skipped by a daylight-saving change.
fn from_local(at: NaiveDateTime) -> Option<DateTime<Utc>> {
    Local
        .from_local_datetime(&at)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
}

fn at_nine(day: chrono::NaiveDate) -> Option<DateTime<Utc>> {
    day.and_hms_opt(9, 0, 0).and_then(from_local)
}
