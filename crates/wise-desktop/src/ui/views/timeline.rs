//! The overview timeline: one bar per issue from created to due, with a Today marker.
use crate::ui::components::*;
use crate::ui::theme::RADIUS;
use crate::*;
use iced::widget::{column, row, stack};

const LABEL_W: f32 = 210.0;
const ROW_H: f32 = 44.0;
/// The scale is never shorter than this, so a few young issues do not stretch across the card.
const MIN_WEEKS: usize = 8;
const MAX_ROWS: usize = 40;

/// How far along an issue is, from its status alone.
fn progress(status: Status) -> u16 {
    match status {
        Status::Backlog => 0,
        Status::Ready => 15,
        Status::Running => 50,
        Status::Review => 80,
        Status::Done => 100,
    }
}

fn solid(color: Color, alpha: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color.scale_alpha(alpha).into()),
        ..Default::default()
    }
}

impl Wise {
    pub(crate) fn timeline<'a>(&'a self, issues: &[&'a Issue]) -> Element<'a, Message> {
        let total = issues.len();
        let done = issues.iter().filter(|i| i.status == Status::Done).count();
        let percent = if total == 0 { 0 } else { done * 100 / total };
        let header = row![
            column![
                text("Timeline").size(20).font(BOLD),
                text("A bar runs from when an issue was created to when it is due (or to today while it has no due date). Click a bar to open it.")
                    .size(13)
                    .style(muted_text),
            ]
            .spacing(4)
            .width(Fill),
            column![
                tone(format!("↗ {percent}%"), Tone::Good).size(18).font(BOLD),
                text("OVERALL PROGRESS").size(10).style(muted_text),
            ]
            .align_x(iced::alignment::Horizontal::Right),
        ]
        .align_y(iced::Center);
        if issues.is_empty() {
            return column![
                header,
                text("Nothing to show for this project filter yet.").style(muted_text)
            ]
            .spacing(14)
            .into();
        }
        let mut shown: Vec<&Issue> = issues.to_vec();
        shown.sort_by_key(|i| (i.created_at, i.number));
        shown.truncate(MAX_ROWS);

        let today = Utc::now().date_naive();
        let begin_of = |i: &Issue| i.created_at.date_naive();
        // Open-ended issues run up to today (at least 3 days) so a bar never looks like an estimate.
        let end_of = |i: &Issue| {
            i.due_at
                .map_or(today.max(begin_of(i) + chrono::Days::new(3)), |d| d.date_naive())
                .max(begin_of(i) + chrono::Days::new(1))
        };
        let first = shown.iter().map(|i| begin_of(i)).min().unwrap_or(today).min(today);
        let start = first - chrono::Days::new(first.weekday().num_days_from_monday() as u64);
        let last = shown.iter().map(|i| end_of(i)).max().unwrap_or(today).max(today);
        let weeks = (((last - start).num_days() / 7 + 2) as usize).max(MIN_WEEKS);
        let total_days = weeks as i64 * 7;
        let day = |d: chrono::NaiveDate| ((d - start).num_days().clamp(0, total_days)) as u16;
        // Everything is laid out in Fill portions of days, so the chart always fills the card.
        let gap = |days: u16| widget::Space::new().width(iced::Length::FillPortion(days.max(1)));

        let mut head = row![];
        let mut grid = row![].height(Fill);
        for w in 0..weeks {
            let monday = start + chrono::Days::new(w as u64 * 7);
            head = head.push(
                container(text(monday.format("%b %d").to_string()).size(11).style(muted_text))
                    .padding([8, 6])
                    .clip(true)
                    .width(iced::Length::FillPortion(7)),
            );
            grid = grid
                .push(vertical_rule(1))
                .push(widget::Space::new().width(iced::Length::FillPortion(7)));
        }

        let mut labels = column![container(text("ISSUE").size(11).style(muted_text)).padding([8, 12])];
        let mut bars = column![].width(Fill);
        for issue in &shown {
            let color = self.project_color(issue.project_id);
            labels = labels.push(horizontal_rule(1)).push(
                container(
                    row![
                        text("●").size(10).color(color),
                        column![
                            text(&issue.title).size(13).wrapping(text::Wrapping::None),
                            text(format!("WISE-{} · {}", issue.number, issue.status))
                                .size(11)
                                .style(muted_text),
                        ]
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                )
                .padding([0, 12])
                .clip(true)
                .center_y(ROW_H)
                .width(LABEL_W),
            );
            let (from, to) = (day(begin_of(issue)), day(end_of(issue)));
            let span = (to - from).max(1);
            let pct = progress(issue.status);
            let fill = row![
                container(widget::Space::new())
                    .width(iced::Length::FillPortion(pct.max(1)))
                    .height(Fill)
                    .style(solid(color, if pct == 0 { 0.0 } else { 0.9 })),
                container(widget::Space::new())
                    .width(iced::Length::FillPortion(100 - pct.min(99)))
                    .height(Fill),
            ];
            let bar = button(fill)
                .on_press(Message::OpenIssue(issue.id))
                .padding(0)
                .width(iced::Length::FillPortion(span))
                .height(ROW_H - 18.0)
                .style(move |_, _| button::Style {
                    background: Some(color.scale_alpha(0.22).into()),
                    border: iced::Border {
                        color,
                        width: 1.0,
                        radius: RADIUS.into(),
                    },
                    ..Default::default()
                });
            let due = issue
                .due_at
                .map_or(String::new(), |d| format!(" · due {}", d.format("%b %d")));
            let note = text(format!("{}{due}", issue.status))
                .size(11)
                .style(muted_text)
                .wrapping(text::Wrapping::None);
            let rest = (total_days as u16).saturating_sub(to);
            let mut line = row![].align_y(iced::Center).spacing(0);
            if from > 0 {
                line = line.push(gap(from));
            }
            line = line.push(bar);
            // The note sits just right of the bar, inside the leftover space.
            line = line.push(
                container(note).padding([0, 8]).clip(true).width(iced::Length::FillPortion(rest.max(1))),
            );
            bars = bars.push(column![
                horizontal_rule(1),
                container(line).height(ROW_H).center_y(ROW_H)
            ]);
        }
        let body_h = (ROW_H + 1.0) * shown.len() as f32 + 1.0;
        let today_at = day(today);
        let marker = row![
            gap(today_at),
            container(widget::Space::new())
                .width(1)
                .height(Fill)
                .style(|t: &Theme| solid(t.palette().danger, 1.0)(t)),
            gap(((total_days as u16) - today_at).max(1)),
        ];
        let chart = column![head, container(stack![grid, bars, marker].height(body_h))].width(Fill);
        let table = container(row![
            container(labels).width(LABEL_W),
            vertical_rule(1),
            chart,
        ])
        .style(card)
        .width(Fill);
        column![header, table].spacing(14).into()
    }
}
