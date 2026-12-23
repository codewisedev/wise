//! The issues page: project filter pills over a grid of task cards, with a summary panel.
use crate::ui::components::*;
use crate::ui::theme::{RADIUS_LG, tokens};
use crate::ui::views::overview::meter;
use crate::*;
use chrono::Local;
use iced::widget::{column, row, tooltip};

/// The window width from which the summary panel fits beside the cards.
const WITH_PANEL: f32 = 1100.0;
const PANEL: f32 = 300.0;
const CARD_MIN: f32 = 300.0;
const CARD_HEIGHT: f32 = 204.0;
const GAP: f32 = 12.0;
/// Labels shown on a card before "+n".
const LABELS: usize = 2;
/// Upcoming reminders listed in the panel.
const UPCOMING: usize = 5;

fn panel_style(theme: &Theme) -> container::Style {
    let mut style = card(theme);
    style.background = Some(tokens(theme).raised.into());
    style.border.radius = (RADIUS_LG * 2.0).into();
    style
}

fn chip<'a>(label: String, level: Tone) -> Element<'a, Message> {
    container(tone(label, level).size(11).wrapping(text::Wrapping::None))
        .padding([3, 10])
        .style(|t: &Theme| container::Style {
            background: Some(tokens(t).hover.into()),
            border: iced::Border {
                color: tokens(t).border,
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn muted_box(theme: &Theme) -> container::Style {
    container::Style {
        text_color: Some(tokens(theme).muted),
        ..Default::default()
    }
}

/// One line that is cut off instead of wrapping.
fn line<'a>(content: impl text::IntoFragment<'a>, size: f32) -> container::Container<'a, Message> {
    container(text(content).size(size).wrapping(text::Wrapping::None))
        .width(Fill)
        .clip(true)
}

impl Wise {
    fn issue_card<'a>(
        &'a self,
        issue: &'a Issue,
        today: chrono::NaiveDate,
    ) -> Element<'a, Message> {
        let color = self.project_color(issue.project_id);
        let number = container(text(issue.number.to_string()).size(13).font(BOLD))
            .center(42)
            .style(move |t: &Theme| container::Style {
                background: Some(tokens(t).hover.into()),
                border: iced::Border {
                    color,
                    width: 2.0,
                    radius: 21.0.into(),
                },
                ..Default::default()
            });
        let project = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == issue.project_id)
            .map_or("", |p| p.name.as_str());
        let title = column![
            container(
                text(issue.title.as_str())
                    .size(14)
                    .font(BOLD)
                    .wrapping(text::Wrapping::None),
            )
            .width(Fill)
            .clip(true),
            line(project, 12.0).style(muted_box),
        ]
        .spacing(3)
        .width(Fill);
        let detail = self
            .relation_line(issue)
            .or_else(|| issue.description.lines().next().map(str::to_owned))
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| "No description".to_owned());
        let open = button(
            column![
                row![number, title].spacing(12).align_y(iced::Center),
                line(detail, 12.0).style(muted_box),
            ]
            .spacing(12),
        )
        .on_press(Message::OpenIssue(issue.id))
        .padding(0)
        .width(Fill)
        .style(|t, s| {
            let mut style = ghost(t, s);
            style.text_color = t.palette().text;
            style.background = None;
            style
        });
        let mut chips = row![chip(issue.status.to_string(), status_tone(issue.status))].spacing(6);
        for label in issue.labels.iter().take(LABELS) {
            chips = chips.push(chip(label.clone(), Tone::Neutral));
        }
        if issue.labels.len() > LABELS {
            chips = chips.push(chip(
                format!("+{}", issue.labels.len() - LABELS),
                Tone::Neutral,
            ));
        }
        let due = issue.due_at.map_or("No due date".to_owned(), |d| {
            d.date_naive().format("%b %-d, %Y").to_string()
        });
        let late = overdue(issue, today);
        let due = column![
            text(if late { "OVERDUE" } else { "DUE" })
                .size(10)
                .style(muted_text),
            tone(due, if late { Tone::Bad } else { Tone::Neutral }).size(13),
        ]
        .spacing(2)
        .width(Fill);
        let next = button(text(format!("→ {}", issue.status.next())).size(12))
            .on_press(Message::Advance(issue.id))
            .padding([6, 12])
            .style(outline);
        let glyph = |c: char| {
            text(c.to_string())
                .font(ICON_FONT)
                .size(15)
                .line_height(1.0)
        };
        let mut top = row![open].spacing(6);
        // Only a sign that a reminder is waiting; it is not a button.
        if issue.remind_at.is_some() {
            top = top.push(
                container(glyph(icon::BELL).style(|t: &Theme| text::Style {
                    color: Some(t.palette().warning),
                }))
                .padding(4),
            );
        }
        let view = button(glyph(icon::EYE))
            .on_press(Message::OpenIssue(issue.id))
            .padding(4)
            .style(ghost);
        let view = tooltip(
            view,
            container(text("View details").size(12))
                .padding([4, 10])
                .style(modal_style),
            tooltip::Position::Bottom,
        );
        container(
            column![
                top.push(view),
                container(chips).width(Fill).clip(true),
                widget::Space::new().height(Fill),
                horizontal_rule(1),
                // A finished task has no next step; `next()` would reopen it.
                if issue.status == Status::Done {
                    row![due]
                } else {
                    row![due, next]
                }
                .align_y(iced::Center),
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Fill)
        .height(CARD_HEIGHT)
        .style(panel_style)
        .into()
    }

    /// "All" and one pill per project. They set the same filter as the toolbar's picker.
    fn project_pills(&self, search: &str) -> Element<'_, Message> {
        let count = |project: Option<Uuid>| {
            self.snapshot
                .issues
                .iter()
                .filter(|i| project.is_none_or(|p| i.project_id == p) && matches_search(i, search))
                .count()
        };
        let pill = |label: String, choice: Choice, on: bool| {
            let pill = button(text(label).size(12))
                .on_press(Message::Project(choice))
                .padding([6, 14]);
            if on {
                pill.style(primary)
            } else {
                pill.style(outline)
            }
        };
        let all = Choice {
            id: Uuid::nil(),
            label: "All projects".into(),
        };
        let mut pills = vec![
            pill(
                format!("All projects ({})", count(None)),
                all,
                self.show_all,
            )
            .into(),
        ];
        for project in self.projects() {
            let on = !self.show_all && self.project == Some(project.id);
            let label = format!("{} ({})", project.label, count(Some(project.id)));
            pills.push(pill(label, project, on).into());
        }
        row(pills).spacing(8).wrap().vertical_spacing(8).into()
    }

    fn issue_summary<'a>(&'a self, today: chrono::NaiveDate) -> Element<'a, Message> {
        // The whole filter, not the search, so the figures do not move while typing.
        let issues: Vec<&Issue> = self
            .snapshot
            .issues
            .iter()
            .filter(|i| self.in_scope(i) && !i.scheduled)
            .collect();
        let total = issues.len();
        let done = issues.iter().filter(|i| i.status == Status::Done).count();
        let late = issues.iter().filter(|i| overdue(i, today)).count();
        let review = issues.iter().filter(|i| i.status == Status::Review).count();
        let figure = |label, n: usize, level| {
            container(
                column![
                    tone(label, level).size(11),
                    text(n.to_string()).size(22).font(BOLD),
                ]
                .spacing(4),
            )
            .padding(12)
            .width(Fill)
            .style(card)
        };
        let rate = (done * 100).checked_div(total).unwrap_or(0);
        let status = column![
            row![
                text("STATUS").size(13).font(BOLD).width(Fill),
                tone(format!("{rate}% done"), Tone::Good).size(12),
            ],
            meter(done as u64, total as u64, true),
            row![
                figure("OVERDUE".to_owned(), late, Tone::Bad),
                figure("IN REVIEW".to_owned(), review, Tone::Active),
            ]
            .spacing(10),
        ]
        .spacing(12);
        let mut waiting: Vec<(&Issue, DateTime<Utc>)> = issues
            .iter()
            .filter_map(|i| i.remind_at.map(|at| (*i, at)))
            .collect();
        waiting.sort_by_key(|(_, at)| *at);
        let mut reminders = column![text("REMINDERS").size(13).font(BOLD)].spacing(8);
        if waiting.is_empty() {
            reminders = reminders.push(
                text("None set. Open a task to add one.")
                    .size(12)
                    .style(muted_text),
            );
        }
        let more = waiting.len().saturating_sub(UPCOMING);
        for (issue, at) in waiting.into_iter().take(UPCOMING) {
            let when = at.with_timezone(&Local).format("%b %-d %H:%M").to_string();
            reminders = reminders.push(
                button(
                    row![
                        line(format!("WISE-{} {}", issue.number, issue.title), 12.0),
                        text(when).size(11).style(muted_text),
                    ]
                    .spacing(8),
                )
                .on_press(Message::OpenIssue(issue.id))
                .width(Fill)
                .padding([4, 0])
                .style(ghost),
            );
        }
        if more > 0 {
            reminders = reminders.push(text(format!("+{more} more")).size(12).style(muted_text));
        }
        let boxed = |content: iced::widget::Column<'a, Message>| {
            container(content)
                .padding(16)
                .width(Fill)
                .style(panel_style)
        };
        column![boxed(status), boxed(reminders)]
            .spacing(GAP)
            .width(PANEL)
            .into()
    }

    pub(crate) fn issues(&self) -> Element<'_, Message> {
        let today = Local::now().date_naive();
        let search = self.search.to_lowercase();
        let mut shown = self.filtered_issues();
        shown.retain(|i| !i.scheduled);
        // Unfinished first, soonest due first (so overdue leads), undated after dated.
        shown.sort_by_key(|i| {
            (
                i.status == Status::Done,
                i.due_at.is_none(),
                i.due_at,
                i.number,
            )
        });
        let header = row![
            column![
                text("Manage issues").size(20),
                text(format!("{} shown", shown.len()))
                    .size(12)
                    .style(muted_text),
            ]
            .spacing(2)
            .width(Fill),
            text_input("Search issues  Ctrl+K", &self.search)
                .id("search")
                .on_input(|s| Message::Field("search", s))
                .padding(8)
                .width(240)
                .style(input_style),
            button("+ Add issue")
                .on_press(Message::NewIssue)
                .padding([8, 16])
                .style(primary),
        ]
        .spacing(12)
        .align_y(iced::Center);
        let side = self.win_width >= WITH_PANEL;
        let room = self.win_width - 60.0 - if side { PANEL + GAP } else { 0.0 };
        let columns = ((room / CARD_MIN) as usize).clamp(1, 3);
        let mut grid = column![].spacing(GAP);
        if shown.is_empty() {
            grid = grid.push(
                text(if self.search.is_empty() {
                    "No issues yet. Use Add issue to create one."
                } else {
                    "No issues match your search. Press Esc to clear it."
                })
                .style(muted_text),
            );
        }
        for chunk in shown.chunks(columns) {
            let mut cards = row![].spacing(GAP);
            for issue in chunk {
                cards = cards.push(self.issue_card(issue, today));
            }
            // Keeps a short last row the same card width as the rest.
            for _ in chunk.len()..columns {
                cards = cards.push(widget::Space::new().width(Fill));
            }
            grid = grid.push(cards);
        }
        let mut body = row![grid.width(Fill)].spacing(GAP);
        if side {
            body = body.push(self.issue_summary(today));
        }
        column![
            header,
            self.project_pills(&search),
            scrollable(body.padding(iced::Padding {
                right: 16.0, // keeps the scrollbar off the cards
                ..Default::default()
            }))
            .height(Fill),
        ]
        .spacing(14)
        .into()
    }
}
