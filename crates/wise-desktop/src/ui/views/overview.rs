//! The overview view: a heading, four stat cards in one row, then the timeline.
use crate::ui::components::*;
use crate::ui::theme::{RADIUS_LG, tokens};
use crate::*;
use iced::widget::{column, row};

const CARD_HEIGHT: f32 = 130.0;

/// One stat: a bordered tile holding the icon, number and name, then a one-line explanation.
fn stat_card<'a>(
    icon: &'a str,
    color: Color,
    value: usize,
    title: &'a str,
    hint: &'a str,
) -> Element<'a, Message> {
    let tile = container(
        row![
            text(icon).size(16).color(color),
            text(value.to_string()).size(18).font(BOLD),
            text(title).size(14).font(BOLD)
        ]
        .spacing(10)
        .align_y(iced::Center),
    )
    .padding([8, 14])
    .style(|t: &Theme| container::Style {
        background: Some(tokens(t).hover.into()),
        border: iced::Border {
            color: tokens(t).border,
            width: 1.0,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    });
    // Same height for every card: the icon pill sits at the top, the explanation at the bottom.
    container(
        column![
            tile,
            widget::Space::new().height(Fill),
            text(hint).size(13).style(muted_text)
        ]
        .height(Fill),
    )
    .padding(20)
    .width(Fill)
    .height(CARD_HEIGHT)
    .style(card)
    .into()
}

impl Wise {
    pub(crate) fn overview(&self) -> Element<'_, Message> {
        let issues = self.filtered_issues();
        let count = |status: Status| issues.iter().filter(|i| i.status == status).count();
        let runs = self
            .snapshot
            .runs
            .iter()
            .filter(|r| issues.iter().any(|i| i.id == r.issue_id))
            .count();
        let p = self.theme().palette();
        let grid = row![
            stat_card("⚑", p.primary, issues.len(), "Issues", "Every piece of work in this view."),
            stat_card("▶", p.warning, runs, "Runs", "Agent sessions started on those issues."),
            stat_card("◉", p.primary, count(Status::Running), "In progress", "Issues an agent is working on right now."),
            stat_card("✓", p.success, count(Status::Done), "Completed", "Issues finished and closed out."),
        ]
        .spacing(16);
        scrollable(
            column![
                text("OVERVIEW").size(11).font(iced::Font::MONOSPACE).style(muted_text),
                text("Your work, at a glance.").size(28),
                grid,
                self.timeline(&issues)
            ]
            .spacing(18)
            .padding(iced::Padding {
                right: 16.0,
                ..Default::default()
            }),
        )
        .height(Fill)
        .into()
    }
}
