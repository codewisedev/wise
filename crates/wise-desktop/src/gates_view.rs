//! What a confirm step shows: the agent's result, the code changes (files on the left, a coloured
//! diff on the right), or CodeRabbit's comments to choose from. Behavior is in `workflows.rs`.
use super::{BOLD, Message, Tone, Wise, card_style, muted_text, outline, tone};
use crate::ui::components::editor_style;
use crate::workflows::{DiffState, DiffStatus, FindingsState, Gate, GateBody, Msg, SummaryState};
use crate::workflows_view::node_style;
use iced::{
    Color, Element, Font,
    Length::{self, Fill},
    Theme,
    widget::{
        button, checkbox, column, container, markdown, responsive, row, scrollable, text,
        text_editor, toggler,
    },
};
use wise_domain::{
    diff::{DiffLine, FileDiff, LineKind},
    review::Severity,
};

/// A file's diff shows at most this many lines; the rest stays in the working copy.
const MAX_LINES: usize = 1500;
/// Width of one monospace character at the diff's text size, and of the line-number gutter.
const CHAR_WIDTH: f32 = 7.4;
const GUTTER: f32 = 112.0;

fn m(msg: Msg) -> Message {
    Message::Workflow(msg)
}

/// A translucent wash that reads on both the light and the dark theme.
fn line_wash(kind: LineKind) -> Option<Color> {
    match kind {
        LineKind::Add => Some(Color::from_rgba(0.18, 0.64, 0.27, 0.22)),
        LineKind::Del => Some(Color::from_rgba(0.97, 0.32, 0.29, 0.22)),
        LineKind::Hunk => Some(Color::from_rgba(0.34, 0.55, 1.0, 0.14)),
        LineKind::Context | LineKind::Note => None,
    }
}

fn severity_tone(severity: Severity) -> Tone {
    match severity {
        Severity::Critical => Tone::Bad,
        Severity::Major => Tone::Warn,
        Severity::Minor => Tone::Active,
        Severity::Trivial | Severity::Info => Tone::Neutral,
    }
}

fn diff_row(line: &DiffLine, width: f32) -> Element<'_, Message> {
    let number = |n: Option<u32>| {
        text(n.map(|n| n.to_string()).unwrap_or_default())
            .size(11)
            .font(Font::MONOSPACE)
            .style(muted_text)
            .width(40)
            .align_x(iced::alignment::Horizontal::Right)
    };
    let content: Element<'_, Message> = match line.kind {
        LineKind::Add | LineKind::Del | LineKind::Context => {
            let (mark, level) = match line.kind {
                LineKind::Add => ("+", Tone::Good),
                LineKind::Del => ("−", Tone::Bad),
                _ => (" ", Tone::Neutral),
            };
            row![
                number(line.old),
                number(line.new),
                tone(mark.into(), level)
                    .size(12)
                    .font(Font::MONOSPACE)
                    .width(10),
                text(&line.text)
                    .size(12)
                    .font(Font::MONOSPACE)
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(8)
            .into()
        }
        LineKind::Hunk | LineKind::Note => text(&line.text)
            .size(12)
            .font(Font::MONOSPACE)
            .style(muted_text)
            .wrapping(text::Wrapping::None)
            .into(),
    };
    let wash = line_wash(line.kind);
    container(content)
        .padding([1, 8])
        .width(Length::Fixed(width))
        .style(move |_: &Theme| container::Style {
            background: wash.map(Into::into),
            ..Default::default()
        })
        .into()
}

impl Wise {
    /// The agent's written result, editable: what is here when you approve is what the next agent
    /// reads. Preview shows it as rendered Markdown.
    fn summary_panel<'a>(&'a self, name: &str, state: &'a SummaryState) -> Element<'a, Message> {
        let note = if state.text.is_none() {
            format!(
                "\"{name}\" wrote no summary. You can write the result here for the next agent."
            )
        } else {
            "Edit the result if it needs changes; the next agent reads this version.".to_owned()
        };
        let body: Element<'_, Message> = if state.preview {
            scrollable(
                container(markdown::view(&state.items, self.theme()).map(Message::Link))
                    .padding(12)
                    .width(Fill),
            )
            .height(Fill)
            .into()
        } else {
            text_editor(&state.editor)
                .placeholder("Write the result for the next agent (Markdown)")
                .on_action(|a| m(Msg::SummaryEdit(a)))
                .font(Font::MONOSPACE)
                .size(13)
                .padding(10)
                .height(Fill)
                .style(editor_style)
                .into()
        };
        column![
            row![
                text(note).size(12).style(muted_text).width(Fill),
                toggler(state.preview)
                    .label("Preview")
                    .text_size(12)
                    .on_toggle(|on| m(Msg::SummaryPreview(on))),
            ]
            .spacing(10)
            .padding([0, 12])
            .align_y(iced::Center),
            body
        ]
        .spacing(6)
        .into()
    }

    /// The title row's text for a gate, and the gate's body.
    pub(crate) fn gate_panel<'a>(&'a self, gate: &'a Gate) -> (String, Element<'a, Message>) {
        match &gate.body {
            GateBody::Summary(state) => (
                format!("Result of \"{}\"", gate.name),
                self.summary_panel(&gate.name, state),
            ),
            GateBody::Diff(state) => (diff_title(state), diff_panel(state)),
            GateBody::Findings(state) => (
                format!("Review comments from \"{}\"", gate.name),
                findings_panel(state),
            ),
        }
    }
}

pub(crate) fn diff_title(state: &DiffState) -> String {
    match state.status {
        DiffStatus::Ready => {
            let (added, removed) = state
                .files
                .iter()
                .fold((0, 0), |(a, d), f| (a + f.additions, d + f.deletions));
            format!(
                "Code changes · {} file{} · +{added} −{removed}",
                state.files.len(),
                if state.files.len() == 1 { "" } else { "s" }
            )
        }
        _ => "Code changes".into(),
    }
}

pub(crate) fn centered_note<'a>(message: String) -> Element<'a, Message> {
    container(text(message).size(13).style(muted_text))
        .padding(16)
        .into()
}

pub(crate) fn diff_panel(state: &DiffState) -> Element<'_, Message> {
    match &state.status {
        DiffStatus::Loading => return centered_note("Reading the changes…".into()),
        DiffStatus::Failed(error) => return centered_note(error.clone()),
        DiffStatus::Ready => {}
    }
    if state.files.is_empty() {
        return centered_note("The run has not changed any files yet.".into());
    }
    let mut files = column![].spacing(4).padding(8);
    for (i, file) in state.files.iter().enumerate() {
        files = files.push(file_button(i, file, i == state.selected));
    }
    let sidebar = container(scrollable(files).height(Fill))
        .width(280)
        .height(Fill)
        .style(|t: &Theme| card_style(t, false));
    let shown = &state.files[state.selected.min(state.files.len() - 1)];
    row![
        sidebar,
        file_diff(shown, state.selected.min(state.files.len() - 1))
    ]
    .spacing(10)
    .height(Fill)
    .into()
}

fn file_button(index: usize, file: &FileDiff, selected: bool) -> Element<'_, Message> {
    let (dir, name) = file
        .path
        .rsplit_once('/')
        .map_or(("", file.path.as_str()), |(d, n)| (d, n));
    let level = match file.status {
        wise_domain::diff::FileStatus::Added => Tone::Good,
        wise_domain::diff::FileStatus::Deleted => Tone::Bad,
        wise_domain::diff::FileStatus::Renamed => Tone::Active,
        wise_domain::diff::FileStatus::Modified => Tone::Warn,
    };
    // A hash has no spaces to break at, so long names wrap inside the word.
    let wraps = iced::widget::text::Wrapping::WordOrGlyph;
    let mut names = column![text(name).size(13).font(BOLD).wrapping(wraps)].spacing(1);
    if !dir.is_empty() {
        names = names.push(text(dir).size(11).style(muted_text).wrapping(wraps));
    }
    button(
        row![
            tone(file.status.letter().into(), level)
                .size(12)
                .font(BOLD)
                .width(14),
            names.width(Fill),
            column![
                tone(format!("+{}", file.additions), Tone::Good).size(11),
                tone(format!("−{}", file.deletions), Tone::Bad).size(11),
            ]
        ]
        .spacing(8)
        .align_y(iced::Center),
    )
    .on_press(m(Msg::SelectFile(index)))
    .width(Fill)
    .padding([6, 8])
    .style(node_style(selected))
    .into()
}

fn file_diff(file: &FileDiff, index: usize) -> Element<'_, Message> {
    let shown = &file.lines[..file.lines.len().min(MAX_LINES)];
    let longest = shown
        .iter()
        .map(|l| l.text.chars().count())
        .max()
        .unwrap_or(0);
    let content = GUTTER + 24.0 + longest.min(400) as f32 * CHAR_WIDTH;
    let more = file.lines.len() - shown.len();
    let mut title = column![text(&file.path).size(13).font(BOLD)].spacing(2);
    if let Some(from) = &file.old_path {
        title = title.push(
            text(format!("renamed from {from}"))
                .size(11)
                .style(muted_text),
        );
    }
    let opens = file.status != wise_domain::diff::FileStatus::Deleted;
    let header = row![
        title.width(Fill),
        tone(format!("+{}", file.additions), Tone::Good).size(12),
        tone(format!("−{}", file.deletions), Tone::Bad).size(12),
        button(text("Open in VS Code").size(12))
            .on_press_maybe(opens.then(|| m(Msg::OpenInEditor(Some(index)))))
            .style(outline),
        button(text("Open folder").size(12))
            .on_press(m(Msg::OpenInEditor(None)))
            .style(outline),
    ]
    .spacing(10)
    .padding([8, 12])
    .align_y(iced::Center);
    let body: Element<'_, Message> = if file.lines.is_empty() {
        centered_note("No line changes in this file (a rename or a mode change).".into())
    } else {
        // A scrolled child cannot fill its parent, so the pane's width is measured and every line
        // is made at least that wide: the green and red washes then reach the pane's right edge.
        responsive(move |size| {
            let width = content.max(size.width - 16.0);
            let mut lines = column![].width(Length::Shrink);
            for line in shown {
                lines = lines.push(diff_row(line, width));
            }
            if more > 0 {
                lines = lines.push(
                    container(
                        text(format!(
                            "{more} more lines are not shown here; see the file in the working copy."
                        ))
                        .size(12)
                        .style(muted_text),
                    )
                    .padding(8),
                );
            }
            scrollable(lines)
                .direction(scrollable::Direction::Both {
                    vertical: scrollable::Scrollbar::new().width(6).scroller_width(6),
                    horizontal: scrollable::Scrollbar::new().width(6).scroller_width(6),
                })
                .width(Fill)
                .height(Fill)
                .into()
        })
        .into()
    };
    container(column![header, body])
        .width(Fill)
        .height(Fill)
        .style(|t: &Theme| card_style(t, false))
        .into()
}

fn findings_panel(state: &FindingsState) -> Element<'_, Message> {
    if state.missing {
        return centered_note(
            "No CodeRabbit output was found. Add a CodeRabbit step before this confirm.".into(),
        );
    }
    let review = &state.review;
    let mut top = column![].spacing(6).padding([8, 12]);
    if let Some(error) = &review.error {
        top = top.push(tone(format!("CodeRabbit reported: {error}"), Tone::Bad).size(13));
    } else if !review.complete {
        top = top.push(
            tone(
                "The review did not finish, so these comments may be incomplete.".into(),
                Tone::Warn,
            )
            .size(13),
        );
    }
    if review.findings.is_empty() {
        let message = if review.complete {
            "CodeRabbit found nothing to fix."
        } else {
            "No comments yet."
        };
        return column![top, centered_note(message.into())].into();
    }
    top = top.push(
        row![
            text(format!(
                "{} of {} selected. Approve sends only the selected comments to the next agent.",
                state.count(),
                review.findings.len()
            ))
            .size(12)
            .style(muted_text)
            .width(Fill),
            button(text("All").size(12))
                .on_press(m(Msg::SelectFindings(true)))
                .style(outline),
            button(text("None").size(12))
                .on_press(m(Msg::SelectFindings(false)))
                .style(outline),
        ]
        .spacing(6)
        .align_y(iced::Center),
    );
    let mut list = column![].spacing(8).padding([4, 12]);
    for (i, finding) in review.findings.iter().enumerate() {
        let checked = state.checked.get(i).copied().unwrap_or(false);
        let mut text_column = column![
            row![
                tone(
                    finding.severity.label().into(),
                    severity_tone(finding.severity)
                )
                .size(12)
                .font(BOLD),
                text(&finding.title).size(14).font(BOLD),
            ]
            .spacing(8),
            text(finding.place())
                .size(11)
                .font(Font::MONOSPACE)
                .style(muted_text),
        ]
        .spacing(3)
        .width(Fill);
        if let Some(edit) = state.edits.get(i) {
            // The comment can be reworded before it goes to the next agent.
            text_column = text_column.push(
                text_editor(edit)
                    .on_action(move |a| m(Msg::FindingEdit(i, a)))
                    .size(13)
                    .padding(6)
                    .style(editor_style),
            );
        }
        list = list.push(
            container(
                row![
                    checkbox(checked).on_toggle(move |_| m(Msg::ToggleFinding(i))),
                    text_column,
                ]
                .spacing(10),
            )
            .padding(10)
            .width(Fill)
            .style(move |t: &Theme| card_style(t, checked)),
        );
    }
    column![top, scrollable(list).height(Fill)].into()
}
