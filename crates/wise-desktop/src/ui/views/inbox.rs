//! The inbox view.
use crate::ui::components::*;
use crate::ui::theme::{RADIUS, tokens};
use crate::*;
use iced::widget::{column, row};

const MAX_WIDTH: f32 = 720.0;

/// "2m ago", "1h ago", "Yesterday", then the date.
fn ago(at: DateTime<Utc>) -> String {
    let mins = (Utc::now() - at).num_minutes().max(0);
    match mins {
        0 => "Just now".into(),
        1..=59 => format!("{mins}m ago"),
        60..=1439 => format!("{}h ago", mins / 60),
        1440..=2879 => "Yesterday".into(),
        _ => at.format("%b %d").to_string(),
    }
}

/// A glyph and tone that hint at what the notice is about, judged from its words.
fn kind(text: &str) -> (&'static str, Tone) {
    let t = text.to_lowercase();
    if t.contains("fail") || t.contains("error") {
        ("✕", Tone::Bad)
    } else if t.contains("complete") || t.contains("done") || t.contains("finished") {
        ("✓", Tone::Good)
    } else {
        ("●", Tone::Active)
    }
}

/// One notice: icon tile, bold title (first line), muted detail (the rest), time on the right.
fn notice_row(notice: &Notice) -> Element<'_, Message> {
    let (title, detail) = notice.text.split_once('\n').unwrap_or((&notice.text, ""));
    let title = if notice.read {
        text(title).size(15).style(muted_text)
    } else {
        text(title).size(15).font(BOLD)
    };
    let mut body = column![title].spacing(4).width(Fill);
    if !detail.trim().is_empty() {
        body = body.push(text(detail.trim()).size(13).style(muted_text));
    }
    let (icon, level) = kind(&notice.text);
    let tile = container(tone(icon.to_owned(), level).size(13))
        .center_x(32)
        .center_y(32)
        .style(|t: &Theme| container::Style {
            background: Some(tokens(t).hover.into()),
            border: iced::Border {
                color: tokens(t).border,
                width: 1.0,
                radius: RADIUS.into(),
            },
            ..Default::default()
        });
    row![tile, body, text(ago(notice.at)).size(12).style(muted_text)]
        .spacing(14)
        .padding([16, 4])
        .align_y(iced::Center)
        .into()
}

impl Wise {
    pub(crate) fn inbox(&self) -> Element<'_, Message> {
        let unread = self.snapshot.notices.iter().filter(|n| !n.read).count();
        let read = self.snapshot.notices.len() - unread;
        let show_read = self.inbox_tab == InboxTab::Read;
        let mut header =
            row![text("Inbox").size(22), widget::Space::new().width(Fill)].align_y(iced::Center);
        if !show_read && unread > 0 {
            header = header.push(
                button("Mark all read")
                    .on_press(Message::ReadNotices)
                    .style(outline),
            );
        }
        let mut content = column![
            header,
            tab_bar(vec![
                (
                    format!("Unread {unread}"),
                    !show_read,
                    Message::InboxTab(InboxTab::Unread)
                ),
                (
                    format!("Read {read}"),
                    show_read,
                    Message::InboxTab(InboxTab::Read)
                ),
            ])
        ]
        .spacing(14);
        let mut any = false;
        let mut list = column![];
        for notice in self
            .snapshot
            .notices
            .iter()
            .rev()
            .filter(|n| n.read == show_read)
        {
            if any {
                list = list.push(horizontal_rule(1));
            }
            any = true;
            list = list.push(notice_row(notice));
        }
        content = content.push(container(list).max_width(MAX_WIDTH));
        if !any {
            content = content.push(
                text(if show_read {
                    "Nothing has been read yet."
                } else {
                    "You're all caught up."
                })
                .style(muted_text),
            );
        }
        scrollable(content.padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Fill)
        .into()
    }
}
