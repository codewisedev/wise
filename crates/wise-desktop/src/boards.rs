//! ClickUp and Trello task sync: credentials live in Settings → Services (kept in the system
//! keychain by `wise_runtime::sync`), the project, schedule and "Sync now" live on the Auto → Board
//! sync page. Sync is one way and never writes to the boards.
use crate::ui::components::{input_style, primary};
use super::{
    BOLD, Choice, Message, Page, Tone, Wise, card, muted_text, outline, picker_menu, picker_style,
    tone,
};
use iced::{
    Element,
    Length::Fill,
    Task,
    widget::{button, column, container, pick_list, row, text, text_input, toggler},
};
use uuid::Uuid;
use wise_domain::{BoardConnection, BoardKind, Command, SyncCounts};
use wise_runtime::sync::{self, Account};

const DEFAULT_TIME: &str = "09:00";

#[derive(Debug, Clone)]
pub enum Msg {
    Field(BoardKind, &'static str, String),
    Connect(BoardKind),
    Connected(BoardKind, Result<Account, String>),
    Disconnect(BoardKind),
    Disconnected(BoardKind, Result<(), String>),
    /// The stored credentials were re-checked (page open).
    Checked(BoardKind, Result<Account, String>),
    Project(BoardKind, Choice),
    Scope(BoardKind, Scope),
    Enabled(BoardKind, bool),
    Save(BoardKind),
    SyncNow(BoardKind),
    Synced(BoardKind, Result<SyncCounts, String>),
}

/// A ClickUp workspace or Trello board the sync can be narrowed to; an empty id means "all".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    id: String,
    label: String,
}
impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Default)]
pub struct Side {
    account: Option<Result<Account, String>>,
    checking: bool,
    connecting: bool,
    syncing: bool,
    key: String,
    token: String,
    project: Option<Uuid>,
    scope: String,
    daily: String,
    enabled: bool,
    loaded: bool,
}

#[derive(Default)]
pub struct State {
    sides: [Side; 2],
}

fn index(kind: BoardKind) -> usize {
    match kind {
        BoardKind::ClickUp => 0,
        BoardKind::Trello => 1,
    }
}

fn parse_time(text: &str) -> Result<Option<u16>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let bad =
        || "Use the 24-hour form HH:MM, for example 09:00, or leave it empty for manual sync only.";
    let (h, m) = text.split_once(':').ok_or_else(bad)?;
    let (h, m): (u16, u16) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if h < 24 && m < 60 {
        Ok(Some(h * 60 + m))
    } else {
        Err(bad().into())
    }
}

fn format_time(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn secret(kind: BoardKind, side: &Side) -> String {
    match kind {
        BoardKind::ClickUp => side.token.clone(),
        BoardKind::Trello => format!("{}:{}", side.key.trim(), side.token.trim()),
    }
}

impl Wise {
    fn side(&self, kind: BoardKind) -> &Side {
        &self.boards.sides[index(kind)]
    }
    fn side_mut(&mut self, kind: BoardKind) -> &mut Side {
        &mut self.boards.sides[index(kind)]
    }
    fn saved_board(&self, kind: BoardKind) -> Option<&BoardConnection> {
        self.snapshot.boards.iter().find(|b| b.kind == kind)
    }

    /// Called when a page that shows boards opens: fills the draft from what is saved and
    /// re-checks any stored credentials once.
    pub(super) fn boards_opened(&mut self) -> Task<Message> {
        let mut tasks = vec![];
        for kind in BoardKind::ALL {
            if !self.side(kind).loaded {
                let saved = self.saved_board(kind).cloned();
                let first = self.snapshot.projects.first().map(|p| p.id);
                let side = self.side_mut(kind);
                match saved {
                    Some(b) => {
                        side.project = Some(b.project_id);
                        side.scope = b.scope;
                        side.daily = b.daily_minutes.map(format_time).unwrap_or_default();
                        side.enabled = b.enabled;
                    }
                    None => {
                        side.project = first;
                        side.daily = DEFAULT_TIME.into();
                        side.enabled = true;
                    }
                }
                side.loaded = true;
            }
            let side = self.side_mut(kind);
            if side.account.is_none() && !side.checking {
                side.checking = true;
                tasks.push(Task::perform(sync::stored_account(kind), move |r| {
                    Message::Boards(Msg::Checked(kind, r))
                }));
            }
        }
        Task::batch(tasks)
    }

    pub(super) fn boards_update(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Field(kind, key, value) => {
                let side = self.side_mut(kind);
                match key {
                    "key" => side.key = value,
                    "token" => side.token = value,
                    _ => side.daily = value,
                }
            }
            Msg::Connect(kind) => {
                let side = self.side_mut(kind);
                if side.connecting {
                    return Task::none();
                }
                side.connecting = true;
                let secret = secret(kind, side);
                return Task::perform(sync::connect(kind, secret), move |r| {
                    Message::Boards(Msg::Connected(kind, r))
                });
            }
            Msg::Connected(kind, result) => {
                let side = self.side_mut(kind);
                side.connecting = false;
                if result.is_ok() {
                    // The secret now lives in the keychain only.
                    side.key.clear();
                    side.token.clear();
                }
                side.account = Some(result);
            }
            Msg::Checked(kind, result) => {
                let side = self.side_mut(kind);
                side.checking = false;
                // "Not connected yet" is the normal first state, not an error to show.
                side.account = Some(result);
            }
            Msg::Disconnect(kind) => {
                return Task::perform(sync::disconnect(kind), move |r| {
                    Message::Boards(Msg::Disconnected(kind, r))
                });
            }
            Msg::Disconnected(kind, result) => match result {
                Ok(()) => {
                    self.side_mut(kind).account =
                        Some(Err("Not connected yet: enter your credentials first".into()));
                    // Without its token the daily sync could only fail every morning.
                    if let Some(id) = self.saved_board(kind).map(|b| b.id) {
                        return self.apply(Command::RemoveBoard(id));
                    }
                }
                Err(e) => self.error = e,
            },
            Msg::Project(kind, choice) => self.side_mut(kind).project = Some(choice.id),
            Msg::Scope(kind, scope) => self.side_mut(kind).scope = scope.id,
            Msg::Enabled(kind, on) => self.side_mut(kind).enabled = on,
            Msg::Save(kind) => {
                let side = self.side(kind);
                let Some(project_id) = side.project else {
                    self.error = "Choose the project that receives the tasks.".into();
                    return Task::none();
                };
                let daily_minutes = match parse_time(&side.daily) {
                    Ok(m) => m,
                    Err(e) => {
                        self.error = e;
                        return Task::none();
                    }
                };
                let board = BoardConnection {
                    id: self.saved_board(kind).map_or_else(Uuid::new_v4, |b| b.id),
                    kind,
                    project_id,
                    scope: side.scope.clone(),
                    daily_minutes,
                    enabled: side.enabled,
                    next_at: None,
                    last: None,
                };
                return self.apply(Command::SaveBoard(board));
            }
            Msg::SyncNow(kind) => {
                let Some(id) = self.saved_board(kind).map(|b| b.id) else {
                    self.error = "Save the connection first, then sync.".into();
                    return Task::none();
                };
                let side = self.side_mut(kind);
                if side.syncing {
                    return Task::none();
                }
                side.syncing = true;
                self.error.clear();
                let engine = self.engine.clone();
                return Task::perform(
                    async move { engine.sync_board(id, false).await },
                    move |r| Message::Boards(Msg::Synced(kind, r)),
                );
            }
            Msg::Synced(kind, result) => {
                self.side_mut(kind).syncing = false;
                match result {
                    Ok(counts) => self.status = format!("{kind} sync: {counts}"),
                    Err(e) => self.error = e,
                }
                // The result and the new issues are in the store now.
                let engine = self.engine.clone();
                self.polling = true;
                return Task::perform(
                    async move { engine.snapshot().await.map_err(|e| e.0) },
                    Message::Snapshot,
                );
            }
        }
        Task::none()
    }

    fn board_status(&self, kind: BoardKind) -> (String, Tone) {
        let side = self.side(kind);
        if side.connecting {
            return ("Connecting…".into(), Tone::Neutral);
        }
        match &side.account {
            _ if side.checking => ("Checking…".into(), Tone::Neutral),
            Some(Ok(account)) => (format!("Connected as {}", account.name), Tone::Good),
            Some(Err(e)) if e.starts_with("Not connected yet") => {
                ("Not connected".into(), Tone::Neutral)
            }
            Some(Err(e)) => (e.clone(), Tone::Bad),
            None => ("Not checked yet".into(), Tone::Neutral),
        }
    }

    fn is_connected(&self, kind: BoardKind) -> bool {
        matches!(self.side(kind).account, Some(Ok(_)))
    }

    /// Settings → Services: where each board's credentials are entered.
    pub(super) fn boards_services(&self) -> Element<'_, Message> {
        let mut out = column![
            text("Task boards").size(12).font(BOLD).style(muted_text),
            text("Tokens are kept in the system keychain, never in Wise's own data or backups. Wise only reads your tasks from these services.")
                .size(12)
                .style(muted_text),
        ]
        .spacing(12);
        for kind in BoardKind::ALL {
            let side = self.side(kind);
            let (label, level) = self.board_status(kind);
            let connected = self.is_connected(kind);
            let mut body = column![
                row![
                    tone("●".into(), level).size(13),
                    text(kind.label()).size(17).font(BOLD),
                    tone(label, level).size(13)
                ]
                .spacing(8)
                .align_y(iced::Center)
            ]
            .spacing(8);
            let input = |placeholder: &'static str, value: &str, key: &'static str| {
                text_input(placeholder, value)
                    .secure(true)
                    .on_input(move |s| Message::Boards(Msg::Field(kind, key, s)))
                    .padding(10).style(input_style)
            };
            if !connected {
                body = match kind {
                    BoardKind::ClickUp => body
                        .push(
                            text("Create a personal API token in ClickUp (Settings → Apps). It can do everything you can, so keep it private.")
                                .size(12)
                                .style(muted_text),
                        )
                        .push(input("Personal API token (pk_…)", &side.token, "token")),
                    BoardKind::Trello => body
                        .push(
                            text("Make an API key (trello.com/apps/admin → your Power-Up → Trello Auth). Then open https://trello.com/1/authorize?expiration=never&scope=read&response_type=token&key=YOUR_KEY and press Allow: that token can only read.")
                                .size(12)
                                .style(muted_text),
                        )
                        .push(input("API key", &side.key, "key"))
                        .push(input("Token", &side.token, "token")),
                };
            }
            let action = if connected {
                button("Disconnect")
                    .on_press(Message::Boards(Msg::Disconnect(kind)))
                    .style(outline)
            } else {
                let ready = !side.token.trim().is_empty()
                    && (kind == BoardKind::ClickUp || !side.key.trim().is_empty());
                button(if side.connecting {
                    "Connecting…"
                } else {
                    "Connect"
                })
                .on_press_maybe(
                    (ready && !side.connecting).then_some(Message::Boards(Msg::Connect(kind))),
                ).padding([8, 16]).style(primary)
            };
            out = out.push(
                container(
                    row![body.width(Fill), action]
                        .spacing(16)
                        .align_y(iced::Center),
                )
                .padding(16)
                .width(Fill)
                .style(card),
            );
        }
        out.into()
    }

    /// Auto → Board sync.
    pub(super) fn boards_page(&self) -> Element<'_, Message> {
        let mut page = column![
            text("Board sync").size(22),
            text("Pulls only your own tasks into a project's Backlog: tasks assigned to you in ClickUp, cards you are on in Trello. It is one way: Wise never changes ClickUp or Trello.")
                .size(13)
                .style(muted_text),
            text("A task's title and description are replaced only when they change in the board, so your local edits stay until then. Status, order and labels are never touched, and nothing is deleted.")
                .size(12)
                .style(muted_text),
            text("The daily sync runs while Wise is open or in the tray. If Wise was closed at that time you get an Inbox note and can press Sync now.")
                .size(12)
                .style(muted_text),
        ]
        .spacing(10);
        for kind in BoardKind::ALL {
            page = page.push(self.board_card(kind));
        }
        iced::widget::scrollable(page.padding([0, 4]))
            .height(Fill)
            .into()
    }

    fn board_card(&self, kind: BoardKind) -> Element<'_, Message> {
        let side = self.side(kind);
        let (label, level) = self.board_status(kind);
        let mut body = column![
            row![
                tone("●".into(), level).size(13),
                text(kind.label()).size(17).font(BOLD),
                tone(label, level).size(13)
            ]
            .spacing(8)
            .align_y(iced::Center)
        ]
        .spacing(10);
        if !self.is_connected(kind) {
            body = body.push(
                row![
                    text("Connect it first in Settings → Services.")
                        .size(12)
                        .style(muted_text),
                    button("Open Settings")
                        .on_press(Message::Page(Page::Settings))
                        .style(outline)
                ]
                .spacing(12)
                .align_y(iced::Center),
            );
            return container(body).padding(16).width(Fill).style(card).into();
        }
        let projects = self.projects();
        let project = projects
            .iter()
            .find(|p| Some(p.id) == side.project)
            .cloned();
        let mut scopes = vec![Scope {
            id: String::new(),
            label: match kind {
                BoardKind::ClickUp => "First workspace".into(),
                BoardKind::Trello => "All my boards".into(),
            },
        }];
        if let Some(Ok(account)) = &side.account {
            scopes.extend(account.choices.iter().map(|(id, name)| Scope {
                id: id.clone(),
                label: name.clone(),
            }));
        }
        let scope = scopes.iter().find(|s| s.id == side.scope).cloned();
        body = body
            .push(labelled(
                "Add tasks to",
                pick_list(projects, project, move |c| {
                    Message::Boards(Msg::Project(kind, c))
                })
                .placeholder("Choose a project")
                .padding([6, 12])
                .style(picker_style)
                .menu_style(picker_menu)
                .into(),
            ))
            .push(labelled(
                match kind {
                    BoardKind::ClickUp => "Workspace",
                    BoardKind::Trello => "Board",
                },
                pick_list(scopes, scope, move |s| Message::Boards(Msg::Scope(kind, s)))
                    .padding([6, 12])
                    .style(picker_style)
                    .menu_style(picker_menu)
                    .into(),
            ))
            .push(labelled(
                "Every day at",
                text_input("HH:MM, empty = manual only", &side.daily)
                    .on_input(move |s| Message::Boards(Msg::Field(kind, "daily", s)))
                    .padding(8)
                    .width(220)
                    .style(input_style).into(),
            ))
            .push(labelled(
                "Daily sync",
                toggler(side.enabled)
                    .on_toggle(move |on| Message::Boards(Msg::Enabled(kind, on)))
                    .into(),
            ));
        let saved = self.saved_board(kind);
        let mut actions = row![
            button("Save").on_press(Message::Boards(Msg::Save(kind))).padding([8, 16]).style(primary),
            button(if side.syncing {
                "Syncing…"
            } else {
                "Sync now"
            })
            .on_press_maybe(
                (saved.is_some() && !side.syncing).then_some(Message::Boards(Msg::SyncNow(kind)))
            )
            .style(outline),
        ]
        .spacing(10);
        if saved.is_none() {
            actions = actions.push(
                text("Save first to enable Sync now.")
                    .size(12)
                    .style(muted_text),
            );
        }
        body = body.push(actions);
        if let Some(b) = saved {
            if let Some(next) = b.next_at.filter(|_| b.enabled) {
                body = body.push(
                    text(format!(
                        "Next daily sync: {}",
                        next.with_timezone(&chrono::Local).format("%a %b %d, %H:%M")
                    ))
                    .size(12)
                    .style(muted_text),
                );
            }
            if let Some(last) = &b.last {
                body = body.push(
                    tone(
                        format!(
                            "Last sync {}: {}",
                            last.at.with_timezone(&chrono::Local).format("%b %d, %H:%M"),
                            last.message
                        ),
                        if last.ok { Tone::Good } else { Tone::Bad },
                    )
                    .size(12),
                );
            }
        }
        container(body).padding(16).width(Fill).style(card).into()
    }
}

fn labelled<'a>(name: &'static str, widget: Element<'a, Message>) -> Element<'a, Message> {
    row![text(name).size(13).width(130), widget]
        .spacing(12)
        .align_y(iced::Center)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse_in_24_hour_form_and_empty_means_manual() {
        assert_eq!(parse_time("09:00"), Ok(Some(540)));
        assert_eq!(parse_time(" 9:5 "), Ok(Some(545)));
        assert_eq!(parse_time(""), Ok(None));
        assert_eq!(parse_time("23:59"), Ok(Some(1439)));
        for bad in ["24:00", "9", "09:60", "abc", "-1:00", "9:00pm"] {
            assert!(parse_time(bad).is_err(), "{bad}");
        }
        assert_eq!(format_time(540), "09:00");
        assert_eq!(format_time(1439), "23:59");
    }
}
