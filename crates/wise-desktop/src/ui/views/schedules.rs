//! The schedules view: the recurring runs, then a card to add one.
use crate::ui::components::*;
use crate::ui::theme::{RADIUS_LG, tokens};
use crate::*;
use iced::widget::{column, row};

/// shortcut: only this many issues are listed to pick from; narrow the project filter for more.
const PICKABLE: usize = 50;

/// The unit of an "Every N …" repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum IntervalUnit {
    Minutes,
    #[default]
    Hours,
    Days,
    Weeks,
}

impl IntervalUnit {
    pub(crate) const ALL: [Self; 4] = [Self::Minutes, Self::Hours, Self::Days, Self::Weeks];
    pub(crate) fn minutes(self) -> u32 {
        match self {
            Self::Minutes => 1,
            Self::Hours => 60,
            Self::Days => 24 * 60,
            Self::Weeks => 7 * 24 * 60,
        }
    }
}

impl std::fmt::Display for IntervalUnit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Minutes => "minutes",
            Self::Hours => "hours",
            Self::Days => "days",
            Self::Weeks => "weeks",
        })
    }
}

/// The quick choices above the custom "Every N unit" row.
const PRESETS: [(&str, u32, IntervalUnit); 5] = [
    ("Every 15 min", 15, IntervalUnit::Minutes),
    ("Hourly", 1, IntervalUnit::Hours),
    ("Daily", 1, IntervalUnit::Days),
    ("Weekly", 1, IntervalUnit::Weeks),
    ("Every 2 weeks", 2, IntervalUnit::Weeks),
];

fn tile<'a>(glyph: char) -> Element<'a, Message> {
    container(icon_text(glyph))
        .center_x(36)
        .center_y(36)
        .style(|t: &Theme| container::Style {
            background: Some(tokens(t).hover.into()),
            border: iced::Border {
                color: tokens(t).border,
                width: 1.0,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        })
        .into()
}

impl Wise {
    fn schedule_card<'a>(&'a self, schedule: &'a Schedule) -> Element<'a, Message> {
        let title = self
            .snapshot
            .issues
            .iter()
            .find(|i| i.id == schedule.issue_id)
            .map_or("Issue", |i| i.title.as_str());
        let agent = self
            .snapshot
            .agents
            .iter()
            .find(|a| a.id == schedule.agent_id)
            .map_or("Agent", |a| a.name.as_str());
        let (state, level) = if schedule.enabled {
            ("Active", Tone::Good)
        } else {
            ("Paused", Tone::Neutral)
        };
        let mut detail = format!(
            "{agent} · every {} min · next {}",
            schedule.interval_minutes,
            schedule.next_at.format("%b %d %H:%M UTC")
        );
        if schedule.missed > 0 {
            detail.push_str(&format!(" · {} missed", schedule.missed));
        }
        container(
            row![
                tile(icon::SCHEDULES),
                column![
                    text(title).size(14).font(BOLD),
                    text(detail).size(12).style(muted_text),
                ]
                .spacing(3)
                .width(Fill),
                tone(state.to_owned(), level).size(12),
                button(text(if schedule.enabled { "Pause" } else { "Enable" }).size(13))
                    .on_press(Message::ToggleSchedule(schedule.id))
                    .padding([6, 14])
                    .style(secondary),
            ]
            .spacing(12)
            .align_y(iced::Center),
        )
        .padding([10, 12])
        .width(Fill)
        .style(card)
        .into()
    }

    /// The issues to schedule, one selectable row each.
    fn schedule_issue_list(&self) -> Element<'_, Message> {
        let needle = self.form.schedule_search.to_lowercase();
        let matching: Vec<&Issue> = self
            .snapshot
            .issues
            .iter()
            .filter(|i| {
                self.in_scope(i)
                    && format!("{} {} {}", i.number, i.title, i.labels.join(" "))
                        .to_lowercase()
                        .contains(&needle)
            })
            .collect();
        let mut list = column![].spacing(6);
        if matching.is_empty() {
            list = list.push(text("No issue matches.").size(13).style(muted_text));
        }
        for issue in matching.into_iter().take(PICKABLE) {
            let picked = Some(issue.id) == self.issue;
            list = list.push(
                button(
                    row![
                        text(format!("WISE-{}", issue.number))
                            .size(12)
                            .font(iced::Font::MONOSPACE)
                            .style(muted_text),
                        text(&issue.title).size(13).width(Fill),
                        text(if picked { "Selected" } else { "" }).size(12).style(muted_text),
                    ]
                    .spacing(10)
                    .align_y(iced::Center),
                )
                .on_press(Message::SelectIssue(issue.id))
                .width(Fill)
                .padding([7, 10])
                .style(row_card_style(picked)),
            );
        }
        container(scrollable(list.padding(iced::Padding {
            right: 14.0,
            ..Default::default()
        })))
        .max_height(220)
        .into()
    }

    /// "Repeat": quick choices, then a custom "Every N unit", like a calendar's repeat menu.
    fn repeat_picker(&self) -> Element<'_, Message> {
        let minutes: Option<u32> = self.form.interval.parse().ok().filter(|m| *m > 0);
        let mut presets = row![].spacing(6);
        for (label, count, unit) in PRESETS {
            let picked = minutes == Some(count * unit.minutes());
            presets = presets.push(
                button(text(label).size(13))
                    .on_press(Message::IntervalPreset(count, unit))
                    .padding([6, 12])
                    .style(if picked { primary } else { outline }),
            );
        }
        let custom = row![
            text("Every").size(13),
            container(self.field("1", &self.form.interval_count, "interval_count")).width(90),
            pick_list(
                IntervalUnit::ALL,
                Some(self.form.interval_unit),
                Message::IntervalUnit
            )
            .padding([8, 14])
            .style(picker_style)
            .menu_style(picker_menu),
        ]
        .spacing(10)
        .align_y(iced::Center);
        let summary = match minutes {
            Some(m) => format!("Repeats every {}.", describe_minutes(m)),
            None => "Enter a whole number above zero.".to_owned(),
        };
        column![
            text("Repeat").size(12).style(muted_text),
            presets.wrap().vertical_spacing(6),
            custom,
            text(summary).size(12).style(muted_text),
        ]
        .spacing(8)
        .into()
    }

    pub(crate) fn schedules(&self) -> Element<'_, Message> {
        let mut content = column![
            text("Schedules").size(22),
            text("Recurring local work. It runs while Wise is open or in the tray; missed runs are reported, never caught up automatically.")
                .size(13)
                .style(muted_text),
        ]
        .spacing(6);
        let mut cards = column![].spacing(8);
        for schedule in &self.snapshot.schedules {
            cards = cards.push(self.schedule_card(schedule));
        }
        if self.snapshot.schedules.is_empty() {
            cards = cards.push(text("No schedules yet. Add one below.").size(13).style(muted_text));
        }
        content = content.push(container(cards).padding(iced::Padding {
            top: 12.0,
            ..Default::default()
        }));
        let agent = self
            .agents()
            .into_iter()
            .find(|a| Some(a.id) == self.assigned_agent);
        let mut form = column![
            text("1. Choose its agent and how often").size(13).font(BOLD),
            pick_list(self.agents(), agent, Message::AgentChoice)
                .placeholder("Agent")
                .padding([8, 14])
                .style(picker_style)
                .menu_style(picker_menu),
            self.repeat_picker(),
            text("2. Pick an issue").size(13).font(BOLD),
            self.field("Search issues", &self.form.schedule_search, "schedule_search"),
            self.schedule_issue_list(),
        ]
        .spacing(10);
        if let Some(issue) = self.current_issue() {
            form = form.push(self.place_picker(issue.project_id));
        }
        form = form.push(
            button("Create schedule")
                .on_press(Message::Schedule)
                .padding([8, 16])
                .style(primary),
        );
        content = content.push(group("New schedule", form.into()));
        scrollable(content.spacing(14).padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Fill)
        .into()
    }
}

/// 90 -> "90 minutes", 120 -> "2 hours", 1440 -> "day", 20160 -> "2 weeks".
fn describe_minutes(minutes: u32) -> String {
    for unit in [IntervalUnit::Weeks, IntervalUnit::Days, IntervalUnit::Hours] {
        let size = unit.minutes();
        if minutes % size == 0 {
            let count = minutes / size;
            let name = unit.to_string();
            return if count == 1 {
                name.trim_end_matches('s').to_owned()
            } else {
                format!("{count} {name}")
            };
        }
    }
    format!("{minutes} minutes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minutes_read_back_in_the_largest_whole_unit() {
        assert_eq!(describe_minutes(90), "90 minutes");
        assert_eq!(describe_minutes(120), "2 hours");
        assert_eq!(describe_minutes(1440), "day");
        assert_eq!(describe_minutes(20160), "2 weeks");
    }
}
