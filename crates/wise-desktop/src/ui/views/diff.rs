//! The git diff view, laid out like a code-review tool: a file list, then old/new line gutters.
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::*;
use iced::widget::{column, container, row};
use wise_domain::diff::{DiffLine, FileDiff, FileStatus, LineKind};

/// shortcut: long files are cut here instead of virtualised; upgrade when real diffs hit it.
const MAX_LINES: usize = 2000;
const GUTTER: f32 = 44.0;

fn row_style(theme: &Theme, kind: LineKind) -> container::Style {
    let p = theme.palette();
    let wash = match kind {
        LineKind::Add => Some(p.success),
        LineKind::Del => Some(p.danger),
        LineKind::Hunk => Some(tokens(theme).accent),
        _ => None,
    };
    container::Style {
        background: wash.map(|c| c.scale_alpha(0.14).into()),
        ..Default::default()
    }
}

fn gutter<'a>(n: Option<u32>) -> Element<'a, Message> {
    text(n.map(|n| n.to_string()).unwrap_or_default())
        .size(12)
        .font(iced::Font::MONOSPACE)
        .style(muted_text)
        .width(GUTTER)
        .align_x(iced::alignment::Horizontal::Right)
        .into()
}

fn line_row(line: &DiffLine) -> Element<'_, Message> {
    let mark = match line.kind {
        LineKind::Add => "+",
        LineKind::Del => "-",
        _ => " ",
    };
    let body = match line.kind {
        LineKind::Hunk | LineKind::Note => line.text.clone(),
        _ => format!("{mark} {}", line.text),
    };
    let kind = line.kind;
    container(
        row![
            gutter(line.old),
            gutter(line.new),
            text(body).size(12).font(iced::Font::MONOSPACE)
        ]
        .spacing(10),
    )
    .width(Fill)
    .padding([1, 6])
    .style(move |t: &Theme| row_style(t, kind))
    .into()
}

fn file_button(index: usize, file: &FileDiff, selected: bool) -> Element<'_, Message> {
    let status = match file.status {
        FileStatus::Added => Tone::Good,
        FileStatus::Deleted => Tone::Bad,
        FileStatus::Renamed => Tone::Active,
        FileStatus::Modified => Tone::Warn,
    };
    button(
        row![
            tone(file.status.letter().to_owned(), status)
                .size(12)
                .font(iced::Font::MONOSPACE),
            text(&file.path).size(13).width(Fill),
            tone(format!("+{}", file.additions), Tone::Good).size(12),
            tone(format!("−{}", file.deletions), Tone::Bad).size(12),
        ]
        .spacing(8)
        .align_y(iced::Center),
    )
    .width(Fill)
    .padding([4, 8])
    .on_press(Message::DiffFile(index))
    .style(move |t, s| {
        if selected {
            nav_active(t, s)
        } else {
            outline(t, s)
        }
    })
    .into()
}

impl Wise {
    pub(crate) fn diff_view(&self) -> Element<'_, Message> {
        if self.diff.is_empty() {
            return column![
                text("Git diff").size(17),
                text("No changes yet.").size(13).style(muted_text)
            ]
            .spacing(6)
            .into();
        }
        let added: usize = self.diff.iter().map(|f| f.additions).sum();
        let removed: usize = self.diff.iter().map(|f| f.deletions).sum();
        let selected = self.diff_file.min(self.diff.len() - 1);
        let files = column(
            self.diff
                .iter()
                .enumerate()
                .map(|(i, f)| file_button(i, f, i == selected)),
        )
        .spacing(4);
        let file = &self.diff[selected];
        let title = match &file.old_path {
            Some(old) => format!("{old} → {}", file.path),
            None => file.path.clone(),
        };
        let mut lines = column![].width(Fill);
        for line in file.lines.iter().take(MAX_LINES) {
            lines = lines.push(line_row(line));
        }
        if file.lines.len() > MAX_LINES {
            lines = lines.push(
                text(format!("… {} more lines not shown", file.lines.len() - MAX_LINES))
                    .size(12)
                    .style(muted_text),
            );
        }
        column![
            row![
                text("Git diff").size(17),
                text(format!("{} files changed", self.diff.len()))
                    .size(12)
                    .style(muted_text),
                tone(format!("+{added}"), Tone::Good).size(12),
                tone(format!("−{removed}"), Tone::Bad).size(12),
            ]
            .spacing(10)
            .align_y(iced::Center),
            container(files).width(Fill),
            container(
                column![
                    text(title).size(13).font(BOLD),
                    scrollable(lines).direction(scrollable::Direction::Both {
                        vertical: Default::default(),
                        horizontal: Default::default()
                    })
                    .height(320),
                ]
                .spacing(6),
            )
            .padding(10)
            .width(Fill)
            .style(card),
        ]
        .spacing(10)
        .into()
    }
}
