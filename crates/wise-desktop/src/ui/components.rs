//! Shared widget styles and small presentational components. Presentation only: no app state.
use crate::ui::theme::*;
use crate::*;
use iced::{
    Color, Element,
    Length::Fill,
    Theme,
    widget::{self, button, column, container, pick_list, row, text, text_editor, text_input},
};
use wise_domain::*;
use wise_runtime::connect::Connection;

pub(crate) const PROMPT_HEIGHT: f32 = 380.0;

/// A light outline around a group of related controls.
pub(crate) fn group_box(theme: &Theme) -> container::Style {
    let p = theme.extended_palette();
    container::Style {
        border: iced::Border {
            color: p.background.base.text.scale_alpha(0.5),
            width: 1.0,
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}

/// winit delivers file drops only to X11 windows, not to native Wayland ones.
pub(crate) fn native_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var("WINIT_UNIX_BACKEND").map_or(true, |b| b != "x11")
}
pub(crate) fn drop_zone_style(theme: &Theme, active: bool) -> container::Style {
    let p = theme.extended_palette();
    container::Style {
        background: active.then(|| p.primary.base.color.scale_alpha(0.12).into()),
        border: iced::Border {
            color: if active {
                p.primary.base.color
            } else {
                p.background.base.text.scale_alpha(0.3)
            },
            width: if active { 2.0 } else { 1.0 },
            radius: 10.0.into(),
        },
        ..Default::default()
    }
}
pub(crate) fn first_of_month(day: chrono::NaiveDate) -> chrono::NaiveDate {
    day.with_day(1).unwrap_or(day)
}
pub(crate) fn shift_month(first: chrono::NaiveDate, delta: i32) -> chrono::NaiveDate {
    let months = first.year() * 12 + first.month0() as i32 + delta;
    chrono::NaiveDate::from_ymd_opt(months.div_euclid(12), months.rem_euclid(12) as u32 + 1, 1)
        .unwrap_or(first)
}
/// A due day ends at its last second (UTC), so a task is only overdue once the day is over.
pub(crate) fn end_of_day(day: chrono::NaiveDate) -> DateTime<Utc> {
    day.and_hms_opt(23, 59, 59).unwrap_or_default().and_utc()
}
/// Unfinished and past its due day. A due day is stored as its last second in UTC, so its UTC
/// date is the day that was picked.
pub(crate) fn overdue(issue: &Issue, today: chrono::NaiveDate) -> bool {
    issue.status != Status::Done && issue.due_at.is_some_and(|d| d.date_naive() < today)
}
/// Whether a folder belongs to a Git checkout (a plain file-system check, cheap enough for a view).
pub(crate) fn git_folder(location: &str) -> bool {
    wise_runtime::git::toplevel(std::path::Path::new(location)).is_some()
}
pub(crate) fn card(theme: &Theme) -> container::Style {
    let p = theme.extended_palette();
    container::Style {
        background: Some(p.background.base.color.into()),
        border: iced::Border {
            color: p.background.weak.color,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// Card chrome; `highlight` outlines the dragged card or the lane it would drop into.
pub(crate) fn card_style(theme: &Theme, highlight: bool) -> container::Style {
    let mut style = card(theme);
    if highlight {
        style.border.color = tokens(theme).accent;
    }
    style
}

/// Parses `#rrggbb`; anything else renders as neutral gray.
pub(crate) fn hex_color(hex: &str) -> Color {
    u32::from_str_radix(hex.trim_start_matches('#'), 16)
        .ok()
        .filter(|_| hex.len() == 7)
        .map_or(Color::from_rgb8(0x8e, 0x99, 0xa8), |rgb| {
            Color::from_rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
        })
}

/// An agent's round picture: its character, or else its initials.
pub(crate) fn face<'a>(
    name: &str,
    avatar: &wise_domain::Avatar,
    size: f32,
) -> Element<'a, Message> {
    if !avatar.character.is_empty() {
        return iced::widget::image(crate::avatar::handle(&avatar.character, &avatar.color))
            .width(size)
            .height(size)
            .into();
    }
    let initials: String = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| word.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    // The chosen colour, or else one that follows the name.
    let color = if avatar.color.is_empty() {
        label_color(name)
    } else {
        hex_color(&avatar.color)
    };
    container(
        text(initials)
            .size(size * 0.4)
            .font(BOLD)
            .color(Color::WHITE),
    )
    .center(size)
    .style(move |_: &Theme| container::Style {
        background: Some(color.into()),
        border: iced::border::rounded(size / 2.0),
        ..Default::default()
    })
    .into()
}

/// A colour picked from the palette, the same every time for the same name.
pub(crate) fn label_color(label: &str) -> Color {
    let sum: usize = label.bytes().map(usize::from).sum();
    hex_color(PROJECT_COLORS[sum % PROJECT_COLORS.len()])
}

/// A row of color squares; the one matching `current` gets a ring.
pub(crate) fn swatches<'a>(
    current: &str,
    on_pick: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    let mut colors = row![].spacing(8);
    for hex in PROJECT_COLORS {
        let selected = current.eq_ignore_ascii_case(hex);
        colors = colors.push(
            button(widget::Space::new().width(18).height(18))
                .on_press(on_pick(hex.into()))
                .padding(2)
                .style(move |theme: &Theme, _| button::Style {
                    background: Some(hex_color(hex).into()),
                    border: iced::Border {
                        color: theme.palette().text,
                        width: if selected { 2.0 } else { 0.0 },
                        radius: 5.0.into(),
                    },
                    ..Default::default()
                }),
        );
    }
    colors.into()
}

/// Empty outlined box showing where the dragged card will land.
pub(crate) fn drop_slot<'a>() -> Element<'a, Message> {
    container(widget::Space::new())
        .width(Fill)
        .height(46)
        .style(|theme: &Theme| container::Style {
            border: iced::Border {
                color: theme.palette().primary,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        })
        .into()
}

pub(crate) fn modal_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(tokens(theme).raised.into()),
        border: iced::Border {
            color: tokens(theme).border,
            width: 1.0,
            radius: 12.0.into(),
        },
        ..Default::default()
    }
}

/// The card that follows the pointer while dragging. No shadow: the software renderer draws blur as blocky steps.
pub(crate) fn ghost_style(theme: &Theme) -> container::Style {
    let mut style = card_style(theme, true);
    style.background = Some(tokens(theme).raised.into());
    style
}

pub(crate) const BOLD: iced::Font = iced::Font {
    weight: iced::font::Weight::Bold,
    ..iced::Font::DEFAULT
};

pub(crate) fn panel(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(theme.palette().background.into()),
        border: iced::Border {
            color: tokens(theme).border_soft,
            width: 1.0,
            radius: RADIUS_LG.into(),
        },
        ..Default::default()
    }
}

pub(crate) fn muted_text(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).muted),
    }
}

/// Titled card used by the Settings tabs.
pub(crate) fn group_owned<'a>(title: String, body: Element<'a, Message>) -> Element<'a, Message> {
    column![
        text(title).size(12).font(BOLD).style(muted_text),
        container(body).padding(16).width(Fill).style(card)
    ]
    .spacing(8)
    .into()
}

pub(crate) fn group<'a>(title: &'a str, body: Element<'a, Message>) -> Element<'a, Message> {
    column![
        text(title).size(12).font(BOLD).style(muted_text),
        container(body).padding(16).width(Fill).style(card)
    ]
    .spacing(8)
    .into()
}

/// Label and hint on the left, the control on the right.
pub(crate) fn setting_row<'a>(
    title: &'a str,
    hint: &'a str,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    row![
        column![text(title), text(hint).size(12).style(muted_text)]
            .spacing(2)
            .width(Fill),
        control
    ]
    .spacing(16)
    .align_y(iced::Center)
    .into()
}

/// A fixed-width outlined button with its label centered; `None` disables it.
pub(crate) fn action_button<'a>(
    label: &'a str,
    width: f32,
    message: Option<Message>,
) -> Element<'a, Message> {
    button(text(label).width(Fill).align_x(iced::Center))
        .width(width)
        .padding([9, 12])
        .on_press_maybe(message)
        .style(primary)
        .into()
}

/// A row of tab buttons over a hairline.
pub(crate) fn tab_bar<'a>(tabs: Vec<(String, bool, Message)>) -> Element<'a, Message> {
    let mut bar = row![].spacing(2);
    for (label, active, message) in tabs {
        bar = bar.push(
            button(text(label).size(13).wrapping(text::Wrapping::None))
                .on_press(message)
                .padding([6, 12])
                .style(if active { nav_active } else { button::text }),
        );
    }
    column![bar, horizontal_rule(1)].spacing(6).into()
}

pub(crate) fn picker_style(theme: &Theme, status: pick_list::Status) -> pick_list::Style {
    let t = tokens(theme);
    let open = matches!(status, pick_list::Status::Opened { .. });
    let hover = matches!(status, pick_list::Status::Hovered) || open;
    pick_list::Style {
        text_color: theme.palette().text,
        placeholder_color: t.muted,
        handle_color: if hover { theme.palette().text } else { t.muted },
        background: if hover { t.hover } else { t.raised }.into(),
        border: iced::Border {
            color: if open { t.muted } else { t.border },
            width: 1.0,
            radius: BUTTON_RADIUS.into(),
        },
    }
}

pub(crate) fn picker_menu(theme: &Theme) -> iced::overlay::menu::Style {
    let t = tokens(theme);
    iced::overlay::menu::Style {
        background: t.raised.into(),
        border: iced::Border {
            color: t.border,
            width: 1.0,
            radius: BUTTON_RADIUS.into(),
        },
        text_color: theme.palette().text,
        selected_text_color: theme.palette().text,
        selected_background: t.active.into(),
        shadow: iced::Shadow {
            color: Color::BLACK.scale_alpha(0.35),
            offset: iced::Vector::new(0.0, 6.0),
            blur_radius: 16.0,
        },
    }
}

pub(crate) fn nav_active(theme: &Theme, _status: button::Status) -> button::Style {
    button::Style {
        background: Some(tokens(theme).active.into()),
        text_color: theme.palette().text,
        border: iced::Border {
            radius: RADIUS.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// One entry of the Skills list: name, where it comes from, and the start of its text.
pub(crate) fn skill_row<'a>(
    name: &'a str,
    source: &'static str,
    detail: &str,
    active: bool,
    on_press: Message,
) -> Element<'a, Message> {
    let line = detail
        .lines()
        .find(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
        .unwrap_or_default();
    let mut first: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        first.push('…');
    }
    let tile = container(icon_text(icon::SKILLS))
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
        });
    let sub = if first.is_empty() {
        source.to_owned()
    } else {
        format!("{source} · {first}")
    };
    button(
        row![
            tile,
            // Clipped here, not on the button, so the card's own border stays whole.
            container(
                column![
                    text(name)
                        .size(13)
                        .font(BOLD)
                        .wrapping(text::Wrapping::None),
                    text(sub)
                        .size(12)
                        .style(muted_text)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(2)
            )
            .clip(true)
            .width(Fill)
        ]
        .spacing(10)
        .align_y(iced::Center),
    )
    .on_press(on_press)
    .width(Fill)
    .padding([8, 10])
    .style(row_card_style(active))
    .into()
}

/// A Markdown file as a skill: its name (front matter `name:`, else the file name) and its text
/// without the front matter. Large or non-text files are refused.
pub(crate) fn read_skill_file(
    path: &std::path::Path,
) -> std::result::Result<(String, String), String> {
    const MAX: u64 = 200 * 1024;
    let meta = std::fs::metadata(path).map_err(|e| format!("Cannot read that file: {e}"))?;
    if !meta.is_file() || meta.len() > MAX {
        return Err("Choose a Markdown file under 200 KB.".into());
    }
    let text = std::fs::read_to_string(path).map_err(|_| "That file is not plain text.")?;
    let (front, body) = match text
        .strip_prefix("---\n")
        .and_then(|r| r.split_once("\n---"))
    {
        Some((front, rest)) => (front, rest.trim_start_matches(['\n', '\r'])),
        None => ("", text.as_str()),
    };
    let named = front
        .lines()
        .find_map(|l| l.strip_prefix("name:"))
        .map(|n| n.trim().trim_matches(['"', '\'']).to_owned())
        .filter(|n| !n.is_empty());
    let stem = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("Imported skill");
    Ok((named.unwrap_or_else(|| stem.to_owned()), body.to_owned()))
}

const BUTTON_RADIUS: f32 = 10.0;

/// Shared button chrome: hovered or pressed dims or washes it; disabled fades it.
fn base_button(
    theme: &Theme,
    status: button::Status,
    fill: Option<Color>,
    text_color: Color,
    wash: Color,
    border: Option<Color>,
) -> button::Style {
    let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let disabled = matches!(status, button::Status::Disabled);
    let _ = theme;
    let fade = |c: Color| if disabled { c.scale_alpha(0.45) } else { c };
    button::Style {
        background: match (fill, hover) {
            (Some(f), true) => Some(fade(Color { a: 0.88, ..f }).into()),
            (Some(f), false) => Some(fade(f).into()),
            (None, true) => Some(wash.into()),
            (None, false) => None,
        },
        text_color: fade(text_color),
        border: iced::Border {
            color: fade(border.unwrap_or(Color::TRANSPARENT)),
            width: if border.is_some() { 1.0 } else { 0.0 },
            radius: BUTTON_RADIUS.into(),
        },
        ..Default::default()
    }
}

/// The one main action: solid, inverse of the page (white on dark, black on light).
pub(crate) fn primary(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    base_button(
        theme,
        status,
        Some(theme.palette().text),
        t.canvas,
        t.hover,
        None,
    )
}
/// A quiet filled button for the usual actions.
pub(crate) fn secondary(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    base_button(
        theme,
        status,
        Some(t.hover),
        theme.palette().text,
        t.active,
        Some(t.border_soft),
    )
}
pub(crate) fn outline(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    base_button(
        theme,
        status,
        None,
        theme.palette().text,
        t.hover,
        Some(t.border),
    )
}
/// Text only: for low-emphasis actions.
pub(crate) fn ghost(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
    let color = if hover { theme.palette().text } else { t.muted };
    base_button(theme, status, None, color, t.hover, None)
}
/// Red text on a quiet fill: for actions that stop or delete something.
pub(crate) fn destructive(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens(theme);
    base_button(
        theme,
        status,
        Some(t.hover),
        theme.palette().danger,
        t.danger_wash,
        Some(t.border_soft),
    )
}

/// One row of the Services page: status dot and label, where the CLI was found, and its test button.
#[allow(clippy::too_many_arguments)]
pub(crate) fn service_card<'a>(
    name: String,
    executable: &'a str,
    status: Option<(&'a Connection, Option<&'a std::path::Path>, &'a str)>,
    sign_in_hint: String,
    busy: bool,
    can_start: bool,
    // `None` for a tool Wise can only find, not test.
    on_test: Option<Message>,
    // Service key and the text of its "Path to the program" field.
    key: &'static str,
    path: &'a str,
) -> Element<'a, Message> {
    let (label, level) = match status.map(|s| s.0) {
        Some(Connection::Connected) => ("Connected", Tone::Good),
        Some(Connection::Detected) => ("Detected, not tested", Tone::Warn),
        Some(Connection::Failed(_)) => ("Connection failed", Tone::Bad),
        Some(Connection::NotInstalled) => ("Not installed", Tone::Neutral),
        None => ("Checking…", Tone::Neutral),
    };
    let mut head = row![
        tone("●".into(), level).size(13),
        text(name).size(17).font(BOLD),
        tone(label.into(), level).size(13),
        iced::widget::Space::new().width(Fill),
    ]
    .spacing(8)
    .align_y(iced::Center);
    let mut body = column![].spacing(6);
    if let Some((connection, path, version)) = status {
        if let Some(path) = path {
            body = body.push(
                text(format!("{}  {version}", path.display()))
                    .size(12)
                    .font(iced::Font::MONOSPACE)
                    .style(muted_text),
            );
        }
        if let Connection::Failed(reason) = connection {
            body = body.push(tone(reason.clone(), Tone::Bad).size(12));
            if !sign_in_hint.is_empty() {
                body = body.push(text(sign_in_hint).size(12).style(muted_text));
            }
        }
        if *connection == Connection::NotInstalled {
            body = body.push(
                text(format!(
                    "`{executable}` was not found on PATH or in the usual install folders. If it is installed elsewhere, enter its path below."
                ))
                .size(12)
                .style(muted_text),
            );
        }
    }
    body = body.push(
        row![
            text_input(
                &format!("Path to `{executable}`, or its folder (empty = automatic)"),
                path
            )
            .on_input(move |v| Message::PathEdit(key.to_owned(), v))
            .on_submit(Message::PathSave(key.to_owned()))
            .padding(8)
            .size(12)
            .style(input_style),
            button("Use path")
                .on_press(Message::PathSave(key.to_owned()))
                .padding([6, 12])
                .style(outline),
        ]
        .spacing(8)
        .align_y(iced::Center),
    );
    let installed = status.is_some_and(|s| s.1.is_some());
    // The button sits at the right of the title line, above the details and the path field.
    if let Some(on_test) = on_test {
        head = head.push(
            button(if busy {
                "Testing…"
            } else {
                "Test connection"
            })
            .on_press_maybe((installed && can_start).then_some(on_test))
            .padding([6, 14])
            .style(secondary),
        );
    }
    container(column![head, body].spacing(10))
        .padding(16)
        .width(Fill)
        .style(card)
        .into()
}

pub(crate) fn tone<'a>(label: String, level: Tone) -> iced::widget::Text<'a> {
    text(label).style(move |theme: &Theme| text::Style {
        color: match level {
            Tone::Neutral => None,
            Tone::Active => Some(tokens(theme).accent),
            Tone::Good => Some(theme.palette().success),
            Tone::Warn => Some(theme.palette().warning),
            Tone::Bad => Some(theme.palette().danger),
        },
    })
}

#[derive(Clone, Copy)]
pub(crate) enum Tone {
    Neutral,
    Active,
    Good,
    Warn,
    Bad,
}

pub(crate) fn status_tone(status: Status) -> Tone {
    match status {
        Status::Backlog | Status::Ready => Tone::Neutral,
        Status::Running => Tone::Warn,
        Status::Review => Tone::Active,
        Status::Done => Tone::Good,
    }
}

pub(crate) fn run_tone(state: RunState) -> Tone {
    match state {
        RunState::Queued | RunState::Cancelled => Tone::Neutral,
        RunState::Running | RunState::Interrupted => Tone::Warn,
        RunState::Completed => Tone::Good,
        RunState::Failed => Tone::Bad,
    }
}

pub(crate) fn empty_state<'a>(
    title: &'a str,
    hint: &'a str,
    action: Option<(&'a str, Message)>,
) -> Element<'a, Message> {
    let mut content = column![
        container(text("✓").size(18))
            .center(48)
            .style(|t: &Theme| container::Style {
                background: Some(tokens(t).hover.into()),
                border: iced::Border {
                    color: tokens(t).border,
                    width: 1.0,
                    radius: BUTTON_RADIUS.into(),
                },
                ..Default::default()
            }),
        text(title).size(16).font(BOLD),
        text(hint).size(13).style(muted_text).center().width(380),
    ]
    .spacing(12)
    .align_x(iced::Center);
    if let Some((label, message)) = action {
        content = content.push(
            button(label)
                .on_press(message)
                .padding([8, 16])
                .style(primary),
        );
    }
    container(content).center(Fill).into()
}

fn hairline(theme: &Theme) -> iced::widget::rule::Style {
    iced::widget::rule::Style {
        color: tokens(theme).border_soft,
        radius: 0.0.into(),
        fill_mode: iced::widget::rule::FillMode::Full,
        snap: true,
    }
}

/// A divider in the theme's soft border color.
pub(crate) fn horizontal_rule<'a>(height: impl Into<iced::Pixels>) -> iced::widget::Rule<'a> {
    iced::widget::rule::horizontal(height).style(hairline)
}

/// Lucide (ISC, see assets/fonts/LICENSE-lucide.txt): one icon font for the dock and lists.
pub(crate) const ICON_FONT: iced::Font = iced::Font::with_name("lucide");
pub(crate) mod icon {
    pub const HOME: char = '\u{e0f5}';
    pub const BELL: char = '\u{e059}';
    pub const BOARD: char = '\u{e170}';
    pub const ISSUES: char = '\u{e345}';
    pub const PROJECTS: char = '\u{e0d7}';
    pub const RUNS: char = '\u{e13c}';
    pub const AGENTS: char = '\u{e1bb}';
    pub const SKILLS: char = '\u{e412}';
    pub const MCP: char = '\u{e37f}';
    pub const PLUGINS: char = '\u{e29c}';
    pub const SCHEDULES: char = '\u{e087}';
    pub const WORKFLOWS: char = '\u{e425}';
    pub const SYNC: char = '\u{e145}';
    pub const CHECK_ALL: char = '\u{e38e}';
    pub const CALENDAR: char = '\u{e063}';
    pub const EYE: char = '\u{e0ba}';
    pub const DOCUMENT: char = '\u{e0cc}';
    pub const SETTINGS: char = '\u{e154}';
    pub const QUIT: char = '\u{e140}';
}
/// One icon glyph at list size, in the muted colour.
pub(crate) fn icon_text<'a>(glyph: char) -> iced::widget::Text<'a> {
    text(glyph.to_string())
        .font(ICON_FONT)
        .size(16)
        .width(20)
        .style(muted_text)
}

fn field_border(theme: &Theme, focused: bool, hovered: bool) -> iced::Border {
    let t = tokens(theme);
    iced::Border {
        color: if focused {
            t.muted
        } else if hovered {
            t.border
        } else {
            t.border_soft
        },
        width: 1.0,
        radius: BUTTON_RADIUS.into(),
    }
}

/// Single-line input: raised fill, soft border that brightens on hover and focus.
pub(crate) fn input_style(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let t = tokens(theme);
    let focused = matches!(status, text_input::Status::Focused { .. });
    let hovered = matches!(status, text_input::Status::Hovered)
        || matches!(status, text_input::Status::Focused { is_hovered: true });
    let disabled = matches!(status, text_input::Status::Disabled);
    text_input::Style {
        background: t.raised.into(),
        border: field_border(theme, focused, hovered),
        icon: t.muted,
        placeholder: t.muted,
        value: if disabled {
            t.muted
        } else {
            theme.palette().text
        },
        selection: t.accent.scale_alpha(0.35),
    }
}

/// Multi-line editor with the same look as [`input_style`].
pub(crate) fn editor_style(theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let t = tokens(theme);
    let focused = matches!(status, text_editor::Status::Focused { .. });
    let hovered = matches!(status, text_editor::Status::Hovered)
        || matches!(status, text_editor::Status::Focused { is_hovered: true });
    text_editor::Style {
        background: t.raised.into(),
        border: field_border(theme, focused, hovered),
        placeholder: t.muted,
        value: theme.palette().text,
        selection: t.accent.scale_alpha(0.35),
    }
}

/// One card of a history list: a state tile, bold title and a muted detail line.
/// The selected card is washed, not filled; the others wash on hover.
pub(crate) fn history_card<'a>(
    mark: &'static str,
    level: Tone,
    title: String,
    detail: String,
    selected: bool,
    message: Message,
) -> Element<'a, Message> {
    let tile = container(tone(mark.to_owned(), level).size(14))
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
        });
    // Clipped here, not on the button, so the card's own border stays whole.
    let body = container(
        column![
            text(title)
                .size(13)
                .font(BOLD)
                .wrapping(text::Wrapping::None),
            text(detail)
                .size(12)
                .style(muted_text)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(2),
    )
    .clip(true)
    .width(Fill);
    button(row![tile, body].spacing(10).align_y(iced::Center))
        .on_press(message)
        .width(Fill)
        .padding([8, 10])
        .style(row_card_style(selected))
        .into()
}

/// Button chrome for a list card: bordered, washed when selected, lightened on hover.
pub(crate) fn row_card_style(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, status| {
        let k = tokens(t);
        let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: if selected {
                Some(k.active.into())
            } else if hover {
                Some(k.hover.into())
            } else {
                None
            },
            text_color: t.palette().text,
            border: iced::Border {
                color: k.border_soft,
                width: 1.0,
                radius: RADIUS_LG.into(),
            },
            ..Default::default()
        }
    }
}
