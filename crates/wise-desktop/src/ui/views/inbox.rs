//! The inbox view: one card of notifications with tabs, newest first.
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::*;
use chrono::Local;
use iced::widget::{column, row, tooltip};

/// Space between the card and the page edges.
const MARGIN: f32 = 16.0;
const AVATAR: f32 = 40.0;
/// Older notices are not drawn; the list is never pruned and each row costs widgets.
const SHOWN: usize = 100;

/// "Just now", "5 minutes ago", "2 hours ago", "3 days ago".
fn ago(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (now - at).num_minutes().max(0);
    let (n, unit) = match minutes {
        0 => return "Just now".into(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// How a notice is shown: who sent it, its icon and page, and what happened.
struct Look {
    name: &'static str,
    glyph: char,
    page: Option<Page>,
    what: &'static str,
    level: Tone,
}

/// How good or bad the news in a notice is.
pub(crate) fn level(text: &str) -> Tone {
    look(text).level
}

/// Matched on the fixed wording Wise writes, never on the error text or names inside it.
fn look(text: &str) -> Look {
    const PROBLEM: (&str, Tone) = ("reported a problem", Tone::Bad);
    let new = |name, glyph, page, (what, level)| Look {
        name,
        glyph,
        page,
        what,
        level,
    };
    let sync = |verdict| new("Board sync", icon::SYNC, Some(Page::BoardSync), verdict);
    let schedule = |verdict| new("Schedules", icon::SCHEDULES, Some(Page::Schedules), verdict);
    let runs = |name, glyph, verdict| new(name, glyph, Some(Page::Runs), verdict);
    // First: the task title after the prefix can contain anything.
    if text.starts_with("Reminder: ") {
        return new("Reminder", icon::BELL, None, ("is due", Tone::Warn));
    }
    let board = |rest: &str| {
        ["ClickUp", "Trello"]
            .iter()
            .find_map(|kind| rest.strip_prefix(kind)?.strip_prefix(" sync"))
            .map(str::to_owned)
    };
    if let Some(rest) = board(text) {
        return sync(if rest.starts_with(" failed") {
            PROBLEM
        } else {
            ("finished", Tone::Good)
        });
    }
    if text.starts_with("Missed the scheduled ") {
        return sync(("missed a run", Tone::Warn));
    }
    if text.starts_with("Board sync scheduler: ") {
        return sync(PROBLEM);
    }
    if text.starts_with("Scheduler: ") || text.starts_with("Scheduled run was not started") {
        return schedule(PROBLEM);
    }
    if text.starts_with("Skipped ") {
        return schedule(("missed a run", Tone::Warn));
    }
    // "Run 1a2b3c4d: Failed — why"
    if let Some((_, state)) = text.strip_prefix("Run ").and_then(|r| r.split_once(": ")) {
        let verdict = match state.split_whitespace().next() {
            Some("Completed") => ("finished", Tone::Good),
            Some("Failed") => ("failed", Tone::Bad),
            Some("Cancelled") => ("was cancelled", Tone::Neutral),
            _ => ("was interrupted", Tone::Warn),
        };
        return runs("Runs", icon::RUNS, verdict);
    }
    let interrupted = ("was interrupted", Tone::Warn);
    if text.contains(" unfinished workflow(s) interrupted") {
        return runs("Workflows", icon::WORKFLOWS, interrupted);
    }
    if text.contains(" unfinished run(s) interrupted") {
        return runs("Runs", icon::RUNS, interrupted);
    }
    new("Wise", icon::BELL, None, ("sent a notice", Tone::Active))
}

/// A filled rounded box in the card's inner shade.
fn well(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).active.into()),
        border: iced::border::rounded(10),
        ..Default::default()
    }
}

/// A dashed line: one run of hyphens, cut off at the card's edge.
fn dashed<'a>() -> Element<'a, Message> {
    container(
        text("- ".repeat(600))
            .size(10)
            .wrapping(text::Wrapping::None)
            .style(|t: &Theme| text::Style {
                color: Some(tokens(t).border),
            }),
    )
    .width(Fill)
    .clip(true)
    .into()
}

fn notice_row<'a>(
    notice: &'a Notice,
    issue: Option<&Issue>,
    now: DateTime<Utc>,
) -> Element<'a, Message> {
    let Look {
        name,
        glyph,
        page,
        what,
        level,
    } = look(&notice.text);
    let avatar = container(
        tone(glyph.to_string(), level)
            .font(ICON_FONT)
            .size(17)
            .line_height(1.0),
    )
    .center(AVATAR)
    .style(|t: &Theme| {
        let mut style = well(t);
        style.border.radius = (AVATAR / 2.0).into();
        style
    });
    let at = notice.at.with_timezone(&Local);
    let when = if (now - notice.at).num_days() < 7 {
        at.format("%A %-I:%M %p")
    } else {
        at.format("%b %-d, %-I:%M %p")
    };
    let title = row![
        text(name).size(14).font(BOLD),
        text(what).size(14).style(muted_text)
    ]
    .spacing(5);
    // A green dot marks what has not been read.
    let mark = if notice.read {
        text(" ").size(9)
    } else {
        tone("●".into(), Tone::Good).size(9)
    };
    let head = row![
        column![title, text(when.to_string()).size(12).style(muted_text)]
            .spacing(3)
            .width(Fill),
        column![mark, text(ago(notice.at, now)).size(12).style(muted_text)]
            .spacing(6)
            .align_x(iced::Right),
    ]
    .spacing(12);
    let mut body = column![
        head,
        container(text(notice.text.as_str()).size(13))
            .padding(10)
            .width(Fill)
            .style(well),
    ]
    .spacing(8)
    .width(Fill);
    // A notice about a task opens it; the others open their page.
    let open = issue
        .map(|i| (format!("WISE-{}", i.number), Message::OpenIssue(i.id)))
        .or_else(|| page.map(|p| (p.name().to_owned(), Message::Page(p))));
    if let Some((target, message)) = open {
        body = body.push(
            button(text(format!("Open {target}")).size(12))
                .on_press(message)
                .padding([5, 12])
                .style(outline),
        );
    }
    row![avatar, body].spacing(14).padding([16, 0]).into()
}

/// A round-cornered icon button with its name as a tooltip.
fn tool<'a>(glyph: char, label: &'a str, message: Option<Message>) -> Element<'a, Message> {
    let face = button(
        text(glyph.to_string())
            .font(ICON_FONT)
            .size(15)
            .line_height(1.0),
    )
    .on_press_maybe(message)
    .padding(8)
    .style(ghost);
    let tip = container(text(label).size(12))
        .padding([4, 10])
        .style(modal_style);
    tooltip(face, tip, tooltip::Position::Bottom).gap(4).into()
}

fn tab<'a>(label: &'a str, count: usize, tab: InboxTab, on: bool) -> Element<'a, Message> {
    let count = container(text(count.to_string()).size(11))
        .padding([1, 7])
        .style(|t: &Theme| {
            let mut style = well(t);
            style.border.radius = 9.0.into();
            style
        });
    button(
        row![text(label).size(13), count]
            .spacing(8)
            .align_y(iced::Center),
    )
    .on_press(Message::InboxTab(tab))
    .padding([6, 12])
    .style(move |theme: &Theme, status| {
        let mut style = ghost(theme, status);
        if on {
            style.background = Some(tokens(theme).canvas.into());
            style.text_color = theme.palette().text;
        }
        style
    })
    .into()
}

impl Wise {
    pub(crate) fn inbox(&self) -> Element<'_, Message> {
        let total = self.snapshot.notices.len();
        let unread = self.snapshot.notices.iter().filter(|n| !n.read).count();
        let shown = self.inbox_tab;
        let header = row![
            text("Your notifications").size(16).font(BOLD).width(Fill),
            tool(
                icon::CHECK_ALL,
                "Mark all read",
                (unread > 0).then_some(Message::ReadNotices)
            ),
            tool(
                icon::SETTINGS,
                "Settings",
                Some(Message::Page(Page::Settings))
            ),
        ]
        .spacing(4)
        .align_y(iced::Center);
        let tabs = container(
            row![
                tab("View all", total, InboxTab::All, shown == InboxTab::All),
                tab(
                    "Unread",
                    unread,
                    InboxTab::Unread,
                    shown == InboxTab::Unread
                ),
                tab(
                    "Read",
                    total - unread,
                    InboxTab::Read,
                    shown == InboxTab::Read
                ),
            ]
            .spacing(4),
        )
        .padding(4)
        .style(well);
        let now = Utc::now();
        let mut list = column![];
        let mut matching = self.snapshot.notices.iter().rev().filter(|n| match shown {
            InboxTab::All => true,
            InboxTab::Unread => !n.read,
            InboxTab::Read => n.read,
        });
        let mut any = false;
        for notice in matching.by_ref().take(SHOWN) {
            if any {
                list = list.push(dashed());
            }
            any = true;
            let issue = self
                .snapshot
                .issues
                .iter()
                .find(|i| Some(i.id) == notice.issue_id);
            list = list.push(notice_row(notice, issue, now));
        }
        if matching.next().is_some() {
            let older = format!("Older notifications are not shown (newest {SHOWN}).");
            list = list.push(text(older).size(12).style(muted_text));
        }
        if !any {
            let empty = match shown {
                InboxTab::All => "No notifications yet.",
                InboxTab::Unread => "You're all caught up.",
                InboxTab::Read => "Nothing has been read yet.",
            };
            list = list.push(container(text(empty).size(13).style(muted_text)).padding([24, 0]));
        }
        // Header and tabs stay put; only the list scrolls. The right padding clears the scrollbar.
        let list = scrollable(list.padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Fill);
        let panel = container(column![header, tabs, list].spacing(12))
            .padding(24)
            .width(Fill)
            .height(Fill)
            .style(|t: &Theme| {
                let mut style = card(t);
                style.background = Some(tokens(t).raised.into());
                style.border.radius = 16.0.into();
                style
            });
        container(panel).padding(MARGIN).height(Fill).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_are_sorted_into_their_source_and_age() {
        let is = |text, name, what| {
            let l = look(text);
            assert_eq!((l.name, l.what), (name, what), "{text}");
        };
        let problem = "reported a problem";
        is("Trello sync failed: no token", "Board sync", problem);
        is("ClickUp sync: 3 new, 0 updated", "Board sync", "finished");
        is(
            "Missed the scheduled Trello sync while",
            "Board sync",
            "missed a run",
        );
        is("Board sync scheduler: disk full", "Board sync", problem);
        is("Scheduler: disk full", "Schedules", problem);
        is(
            "Skipped 2 missed schedule occurrence(s);",
            "Schedules",
            "missed a run",
        );
        is("Run 1a2b3c4d: Completed", "Runs", "finished");
        is(
            "Run 1a2b3c4d: Failed — workflow sync error",
            "Runs",
            "failed",
        );
        is(
            "2 unfinished workflow(s) interrupted.",
            "Workflows",
            "was interrupted",
        );
        is(
            "1 unfinished run(s) interrupted.",
            "Runs",
            "was interrupted",
        );
        is("Reminder: WISE-1 Fix sync failed", "Reminder", "is due");
        is("Fix the sync schedule", "Wise", "sent a notice");
        let now = Utc::now();
        assert_eq!(ago(now, now), "Just now");
        assert_eq!(ago(now - chrono::Duration::hours(1), now), "1 hour ago");
        assert_eq!(ago(now - chrono::Duration::days(3), now), "3 days ago");
    }
}
