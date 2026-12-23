//! The board view.
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::ui::views::overview::meter;
use crate::*;
use iced::widget::{column, row};

/// The narrowest a lane gets before the board scrolls sideways instead.
const LANE_MIN: f32 = 230.0;
const AVATAR: f32 = 22.0;
/// Agent faces stacked in the header before "+n".
const FACES: usize = 4;

/// A small tag for one label, tinted with its own colour.
fn label_chip(label: &str) -> Element<'_, Message> {
    let color = label_color(label);
    container(text(label).size(11).color(color))
        .padding([2, 8])
        .style(move |_: &Theme| container::Style {
            background: Some(color.scale_alpha(0.14).into()),
            border: iced::border::rounded(7),
            ..Default::default()
        })
        .into()
}

fn surface(t: &Theme, fill: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(fill.into()),
        border: iced::Border {
            color: tokens(t).border,
            width: 1.0,
            radius: radius.into(),
        },
        ..Default::default()
    }
}

impl Wise {
    fn agent_name(&self, id: Option<Uuid>) -> Option<&str> {
        let agent = self.snapshot.agents.iter().find(|a| Some(a.id) == id)?;
        Some(agent.name.as_str())
    }

    /// The board's title, how much of it is done, and the agents working on it.
    fn board_header(&self) -> Element<'_, Message> {
        let issues: Vec<&Issue> = self
            .snapshot
            .issues
            .iter()
            .filter(|i| self.in_scope(i) && !i.scheduled)
            .collect();
        let done = issues.iter().filter(|i| i.status == Status::Done).count();
        let percent = (done * 100).checked_div(issues.len()).unwrap_or(0);
        let title = match self.project.filter(|_| !self.show_all) {
            Some(id) => self.project_name(id),
            None => "All projects",
        };
        let next_due = issues
            .iter()
            .filter(|i| i.status != Status::Done)
            .filter_map(|i| i.due_at)
            .min();
        let mut about = format!("{} issues", issues.len());
        if let Some(due) = next_due {
            about.push_str(&format!(
                " · next due {}",
                due.date_naive().format("%b %-d")
            ));
        }
        let mut agents: Vec<&Agent> = self
            .snapshot
            .agents
            .iter()
            .filter(|a| issues.iter().any(|i| i.agent_id == Some(a.id)))
            .collect();
        agents.sort_by(|a, b| a.name.cmp(&b.name));
        let mut faces = row![].spacing(2);
        for a in agents.iter().take(FACES) {
            faces = faces.push(face(&a.name, &a.avatar, AVATAR));
        }
        if agents.len() > FACES {
            faces = faces.push(
                text(format!("+{}", agents.len() - FACES))
                    .size(11)
                    .style(muted_text),
            );
        }
        row![
            column![
                text(title).size(18).font(BOLD),
                text(about).size(12).style(muted_text)
            ]
            .spacing(3)
            .width(Fill),
            container(meter(done as u64, issues.len() as u64, true)).width(100),
            text(format!("{percent}%")).size(12).style(muted_text),
            faces,
        ]
        .spacing(12)
        .align_y(iced::Center)
        .into()
    }

    fn task_card<'a>(&'a self, issue: &'a Issue) -> Element<'a, Message> {
        let dragging = self.drag == Some(issue.id);
        let done = issue.status == Status::Done;
        let title = text(&issue.title).size(14).width(Fill);
        let mut head = row![].spacing(8);
        if done {
            head = head
                .push(tone("✓".to_owned(), Tone::Good).size(13))
                .push(title.style(muted_text));
        } else {
            head = head.push(title).push(
                button(text("→").size(12))
                    .on_press(Message::Advance(issue.id))
                    .padding([0, 6])
                    .style(ghost),
            );
        }
        let mut about = format!("WISE-{}", issue.number);
        if self.show_all {
            about.push_str(" · ");
            about.push_str(self.project_name(issue.project_id));
        }
        let meta = row![
            text("●")
                .size(9)
                .color(self.project_color(issue.project_id)),
            container(text(about).size(11).wrapping(text::Wrapping::None))
                .width(Fill)
                .clip(true),
        ]
        .spacing(6)
        .align_y(iced::Center);
        let mut body = column![head, meta].spacing(6);
        if let Some(line) = self.relation_line(issue) {
            body = body.push(text(line).size(11).style(muted_text));
        }
        if !issue.labels.is_empty() {
            body = body.push(
                row(issue.labels.iter().map(|l| label_chip(l)))
                    .spacing(4)
                    .wrap()
                    .vertical_spacing(4),
            );
        }
        let agent = self.agent_name(issue.agent_id);
        if issue.due_at.is_some() || agent.is_some() {
            let mut foot = row![].spacing(6).align_y(iced::Center);
            if let Some(due) = issue.due_at {
                let level = if overdue(issue, chrono::Local::now().date_naive()) {
                    Tone::Bad
                } else {
                    Tone::Neutral
                };
                foot = foot
                    .push(
                        tone(icon::CALENDAR.to_string(), level)
                            .font(ICON_FONT)
                            .size(12),
                    )
                    .push(tone(due.date_naive().format("%b %-d").to_string(), level).size(11));
            }
            foot = foot.push(widget::Space::new().width(Fill));
            if let Some(a) = self
                .snapshot
                .agents
                .iter()
                .find(|a| Some(a.id) == issue.agent_id)
            {
                foot = foot.push(face(&a.name, &a.avatar, AVATAR));
            }
            body = body.push(foot);
        }
        mouse_area(
            container(body)
                .padding(12)
                .width(Fill)
                .style(move |t: &Theme| {
                    let mut style = card_style(t, dragging);
                    style.border.radius = 12.0.into();
                    style
                }),
        )
        .on_press(Message::DragStart(issue.id))
        .on_enter(Message::CardEnter(issue.id))
        .interaction(mouse::Interaction::Grab)
        .into()
    }

    fn lane(&self, status: Status, width: iced::Length) -> Element<'_, Message> {
        let mut lane_issues: Vec<&Issue> = self
            .filtered_issues()
            .into_iter()
            .filter(|i| i.status == status && !i.scheduled)
            .collect();
        lane_issues.sort_by(|a, b| {
            a.position
                .total_cmp(&b.position)
                .then(a.number.cmp(&b.number))
        });
        let count = container(text(lane_issues.len().to_string()).size(11))
            .padding([1, 7])
            .style(|t: &Theme| surface(t, tokens(t).hover, 9.0));
        let head = row![
            tone("●".to_owned(), status_tone(status)).size(12),
            text(status.to_string()).size(14).font(BOLD),
            count,
        ]
        .spacing(8)
        .align_y(iced::Center);
        let mut cards = column![].spacing(8);
        let hot = self.drag.is_some() && self.drop_lane == Some(status);
        let slot = self
            .drag
            .filter(|_| hot)
            .and_then(|id| self.drop_target(id, status));
        cards = cards.push(
            button(text("+ Add card").size(13))
                .on_press(Message::NewIssue)
                .width(Fill)
                .style(ghost),
        );
        for issue in lane_issues {
            if slot == Some(Some(issue.id)) {
                cards = cards.push(drop_slot());
            }
            cards = cards.push(self.task_card(issue));
        }
        if slot == Some(None) {
            cards = cards.push(drop_slot());
        }
        // Dropping here puts the card last in the lane.
        cards = cards.push(
            mouse_area(widget::Space::new().width(Fill).height(120)).on_enter(Message::EndEnter),
        );
        let list = scrollable(cards.padding(iced::Padding {
            right: 12.0, // keeps the scrollbar off the cards
            ..Default::default()
        }))
        .height(Fill);
        mouse_area(
            container(column![head, list].spacing(12))
                .padding(10)
                .width(width)
                .height(Fill)
                .style(move |t: &Theme| {
                    let mut style = surface(t, tokens(t).canvas, 14.0);
                    if hot {
                        style.border.color = tokens(t).accent;
                    }
                    style
                }),
        )
        .on_enter(Message::LaneEnter(status))
        .on_exit(Message::LaneExit(status))
        .into()
    }

    pub(crate) fn board(&self) -> Element<'_, Message> {
        if self.snapshot.projects.is_empty() {
            return empty_state(
                "No project yet",
                "Create a project with a title and description to start tracking issues.",
                Some(("Create a project", Message::OpenProjectModal)),
            );
        }
        if !self
            .snapshot
            .issues
            .iter()
            .any(|i| self.in_scope(i) && !i.scheduled)
        {
            return empty_state(
                "No issues yet",
                "An issue is one concrete piece of work for you or an agent. Run it with one agent or a workflow, in a folder of your project or in private scratch space.",
                Some(("New issue", Message::NewIssue)),
            );
        }
        // Page margins and the panel's own padding.
        let room = self.win_width - 100.0;
        let narrow = room < LANE_MIN * Status::ALL.len() as f32;
        let width = if narrow {
            iced::Length::Fixed(LANE_MIN)
        } else {
            iced::Length::FillPortion(1)
        };
        let lanes = row(Status::ALL.map(|status| self.lane(status, width))).spacing(10);
        let lanes: Element<'_, Message> = if narrow {
            scrollable(lanes.padding(iced::Padding {
                bottom: 14.0, // keeps the scrollbar off the lanes
                ..Default::default()
            }))
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::default(),
            ))
            .height(Fill)
            .into()
        } else {
            lanes.height(Fill).into()
        };
        container(column![self.board_header(), lanes].spacing(14))
            .padding(16)
            .width(Fill)
            .height(Fill)
            .style(|t: &Theme| surface(t, tokens(t).raised, 20.0))
            .into()
    }
    /// Where files are dropped, with a button for people who prefer a file dialog.
    pub(crate) fn drop_zone(&self) -> Element<'_, Message> {
        let wayland = native_wayland();
        let title = if self.drop_hover {
            "Release to attach"
        } else if wayland {
            "Attach files"
        } else {
            "Drop files here"
        };
        let mut col = column![text(title).size(14).font(BOLD)]
            .spacing(6)
            .align_x(iced::Center);
        col = col.push(
            text(if wayland {
                "Dropping files needs an X11 window here: start Wise with WINIT_UNIX_BACKEND=x11."
            } else {
                "or"
            })
            .size(12)
            .style(muted_text),
        );
        container(
            col.push(
                button("Browse files…")
                    .on_press(Message::AttachBrowse)
                    .style(outline),
            ),
        )
        .padding(18)
        .width(Fill)
        .center_x(Fill)
        .style(move |theme: &Theme| drop_zone_style(theme, self.drop_hover))
        .into()
    }
    pub(crate) fn settings_board(&self) -> Element<'_, Message> {
        let labels = &self.snapshot.settings.labels;
        let list: Element<'_, Message> = if labels.is_empty() {
            text("No labels yet.").size(13).style(muted_text).into()
        } else {
            row(labels.iter().map(|l| {
                button(row![text(l).size(12), text("×").size(13)].spacing(8))
                    .padding([3, 10])
                    .on_press(Message::RemoveLabel(l.clone()))
                    .style(outline)
                    .into()
            }))
            .spacing(6)
            .wrap()
            .vertical_spacing(6)
            .into()
        };
        let ready = !self.form.new_label.trim().is_empty() && !self.busy;
        column![
            text("Board").size(22),
            group(
                "Labels",
                column![
                    text("Labels you create here can be picked on any issue. Click one to remove it; issues keep the labels they already have.")
                        .size(12)
                        .style(muted_text),
                    list,
                    row![
                        self.field("New label, e.g. bug", &self.form.new_label, "label_new"),
                        action_button("Add label", 120.0, ready.then_some(Message::AddLabel)),
                    ]
                    .spacing(10),
                ]
                .spacing(12)
                .into()
            ),
        ]
        .spacing(18)
        .padding(iced::Padding { right: 16.0, ..Default::default() })
        .into()
    }
}
