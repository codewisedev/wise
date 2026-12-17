//! The board view.
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::*;
use iced::widget::{column, row};

/// A small rounded tag for one label, as on a Kan card.
fn label_chip(label: &str) -> Element<'_, Message> {
    container(text(label).size(11))
        .padding([1, 8])
        .style(|t: &Theme| container::Style {
            background: Some(tokens(t).accent.scale_alpha(0.16).into()),
            border: iced::Border {
                radius: 10.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

impl Wise {
    pub(crate) fn board(&self) -> Element<'_, Message> {
        if self.snapshot.projects.is_empty() {
            return empty_state(
                "No project yet",
                "Create a project with a title and description to start tracking issues.",
                Some(("Create a project", Message::OpenProjectModal)),
            );
        }
        if !self.snapshot.issues.iter().any(|i| self.in_scope(i)) {
            return empty_state(
                "No issues yet",
                "An issue is one concrete piece of work for you or an agent. Run it with one agent or a workflow, in a folder of your project or in private scratch space.",
                Some(("New issue", Message::NewIssue)),
            );
        }
        let mut lanes = row![].spacing(10);
        for status in Status::ALL {
            let mut lane_issues: Vec<&Issue> = self
                .filtered_issues()
                .into_iter()
                .filter(|i| i.status == status)
                .collect();
            lane_issues.sort_by(|a, b| {
                a.position
                    .total_cmp(&b.position)
                    .then(a.number.cmp(&b.number))
            });
            let mut cards = column![
                row![
                    tone(format!("● {status}"), status_tone(status)).size(16),
                    text(lane_issues.len().to_string()).size(12).style(muted_text),
                ]
                .spacing(8)
                .align_y(iced::Center)
            ]
            .spacing(12);
            let here = self.drag.is_some() && self.drop_lane == Some(status);
            let slot = self
                .drag
                .filter(|_| here)
                .and_then(|id| self.drop_target(id, status));
            for issue in lane_issues {
                let dragging = self.drag == Some(issue.id);
                if slot == Some(Some(issue.id)) {
                    cards = cards.push(drop_slot());
                }
                let mut meta = row![
                    text("●")
                        .size(11)
                        .color(self.project_color(issue.project_id)),
                    text(format!("WISE-{}", issue.number))
                        .size(11)
                        .font(iced::Font::MONOSPACE)
                ]
                .spacing(6)
                .align_y(iced::Center);
                if self.show_all {
                    let name = self.project_name(issue.project_id);
                    let name = match name.char_indices().nth(10) {
                        Some((cut, _)) => format!("{}…", &name[..cut]),
                        None => name.to_owned(),
                    };
                    meta = meta.push(
                        text(name)
                            .size(11)
                            .wrapping(text::Wrapping::None)
                            .style(muted_text),
                    );
                }
                let mut body = column![meta, text(&issue.title).size(14)].spacing(6);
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
                cards = cards.push(
                    mouse_area(
                        container(
                            row![
                                body.width(Fill),
                                button(text("→").size(12))
                                    .on_press(Message::Advance(issue.id))
                                    .padding([2, 8])
                                    .style(outline)
                            ]
                            .spacing(8)
                            .align_y(iced::Center),
                        )
                        .padding(10)
                        .width(Fill)
                        .style(move |t: &Theme| card_style(t, dragging)),
                    )
                    .on_press(Message::DragStart(issue.id))
                    .on_enter(Message::CardEnter(issue.id))
                    .interaction(mouse::Interaction::Grab),
                );
            }
            if slot == Some(None) {
                cards = cards.push(drop_slot());
            }
            cards = cards.push(
                button(text("+ Add card").size(12))
                    .on_press(Message::NewIssue)
                    .width(Fill)
                    .style(ghost),
            );
            // Dropping here puts the card last in the lane.
            cards = cards.push(
                mouse_area(widget::Space::new().width(Fill).height(120))
                    .on_enter(Message::EndEnter),
            );
            let hot = self.drag.is_some() && self.drop_lane == Some(status);
            lanes = lanes.push(
                mouse_area(
                    container(scrollable(cards.width(Fill).padding(iced::Padding {
                        right: 14.0, // keeps the scrollbar off the cards
                        ..Default::default()
                    })))
                        .padding(10)
                        .width(FillPortion(1))
                        .height(Fill)
                        .style(move |t: &Theme| card_style(t, hot)),
                )
                .on_enter(Message::LaneEnter(status))
                .on_exit(Message::LaneExit(status)),
            );
        }
        column![
            lanes,
            text("Drag a card to another lane to change its status. Click a card to open it.")
                .size(12)
        ]
        .spacing(12)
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
