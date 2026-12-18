//! ClickUp and Trello task sync: credentials live in Settings → Services (kept in the system
//! keychain by `wise_runtime::sync`), the project, schedule and "Sync now" live on the Auto → Board
//! sync page. Sync is one way and never writes to the boards.
use super::{
    BOLD, Choice, Message, Page, Tone, Wise, card, muted_text, outline, picker_menu, picker_style,
    tone,
};
use crate::ui::components::{group_box, input_style, primary};
use iced::{
    Element,
    Length::Fill,
    Task,
    widget::{button, column, container, pick_list, row, text, text_input, toggler},
};
use uuid::Uuid;
use wise_domain::{BoardConnection, BoardKind, Command, SyncCounts};
use wise_runtime::{
    prefs::{SavedState, ServicePrefs},
    sync::{self, Account},
};

/// Width shared by the form's Create/Save and Cancel buttons.
const FORM_BUTTON: f32 = 130.0;
const DEFAULT_TIME: &str = "09:00";

#[derive(Debug, Clone)]
pub enum Msg {
    Field(BoardKind, &'static str, String),
    Connect(BoardKind),
    Connected(BoardKind, Result<Account, String>),
    Disconnect(BoardKind),
    Disconnected(BoardKind, Result<(), String>),
    /// Stop syncing the chosen project from this board; the credentials stay.
    RemoveConnection(BoardKind),
    /// Open the form on this project's sync.
    Edit(BoardKind, Uuid),
    CloseForm,
    /// Start a new sync for the first project that has none for this board.
    NewSync(BoardKind),
    /// Sync or remove one project's connection from the list.
    SyncProject(BoardKind, Uuid),
    RemoveProject(BoardKind, Uuid),
    OpenUrl(String),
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
    /// The credentials were verified against the service during this run.
    checked: bool,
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
    /// The board whose form is open; the form only shows while creating or editing a sync.
    editing: Option<BoardKind>,
}

/// Key of a board's saved connection result in `ServicePrefs`.
fn pref_key(kind: BoardKind) -> &'static str {
    match kind {
        BoardKind::ClickUp => "clickup",
        BoardKind::Trello => "trello",
    }
}

impl State {
    /// Starts from what the last run remembered, so a connected board does not flash "Not
    /// connected" while its credentials are re-checked.
    pub fn remembered(prefs: &ServicePrefs) -> Self {
        let mut state = Self::default();
        for kind in BoardKind::ALL {
            if let Some(saved) = prefs.state(pref_key(kind)).filter(|s| s.ok) {
                state.sides[index(kind)].account = Some(Ok(Account {
                    name: saved.account.clone(),
                    choices: saved.choices.clone(),
                }));
            }
        }
        state
    }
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
    /// The connection of the project chosen in `kind`'s form, if one is saved.
    fn saved_board(&self, kind: BoardKind) -> Option<&BoardConnection> {
        let project = self.side(kind).project?;
        self.snapshot
            .boards
            .iter()
            .find(|b| b.kind == kind && b.project_id == project)
    }

    /// Fills the form from the connection saved for `project`, or with the defaults.
    fn load_draft(&mut self, kind: BoardKind, project: Option<Uuid>) {
        let saved = self
            .snapshot
            .boards
            .iter()
            .find(|b| b.kind == kind && Some(b.project_id) == project)
            .cloned();
        let side = self.side_mut(kind);
        side.project = project;
        match saved {
            Some(b) => {
                side.scope = b.scope;
                side.daily = b.daily_minutes.map(format_time).unwrap_or_default();
                side.enabled = b.enabled;
            }
            None => {
                side.scope = String::new();
                side.daily = DEFAULT_TIME.into();
                side.enabled = true;
            }
        }
    }

    /// Remembers (or forgets) a board's last connection result for the next start.
    fn remember_board(&mut self, kind: BoardKind, account: Option<&Account>) {
        match account {
            Some(a) => self.prefs.remember(
                pref_key(kind),
                SavedState {
                    ok: true,
                    account: a.name.clone(),
                    choices: a.choices.clone(),
                    ..Default::default()
                },
            ),
            None => self.prefs.forget(pref_key(kind)),
        }
        if let Err(e) = self.prefs.save(self.engine.root()) {
            self.error = e;
        }
    }

    /// Called when a page that shows boards opens: fills the draft from what is saved and
    /// re-checks any stored credentials once.
    pub(super) fn boards_opened(&mut self) -> Task<Message> {
        let mut tasks = vec![];
        for kind in BoardKind::ALL {
            if !self.side(kind).loaded {
                // Open on a project that already has a connection, else the first project.
                let project = self
                    .snapshot
                    .boards
                    .iter()
                    .find(|b| b.kind == kind)
                    .map(|b| b.project_id)
                    .or_else(|| self.snapshot.projects.first().map(|p| p.id));
                self.load_draft(kind, project);
                self.side_mut(kind).loaded = true;
            }
            let side = self.side_mut(kind);
            if !side.checking && !side.checked {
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
                    side.checked = true;
                }
                let account = result.as_ref().ok().cloned();
                side.account = Some(result);
                if account.is_some() {
                    self.remember_board(kind, account.as_ref());
                }
            }
            Msg::Checked(kind, result) => {
                let side = self.side_mut(kind);
                side.checking = false;
                side.checked = true;
                // "Not connected yet" is the normal first state, not an error to show.
                let account = result.as_ref().ok().cloned();
                let not_connected = result
                    .as_ref()
                    .is_err_and(|e| e.starts_with("Not connected yet"));
                side.account = Some(result);
                if account.is_some() {
                    self.remember_board(kind, account.as_ref());
                } else if not_connected {
                    self.remember_board(kind, None);
                }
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
                    self.remember_board(kind, None);
                    // Without its token the daily sync could only fail every morning, for every
                    // project that follows this board.
                    let ids: Vec<Uuid> = self
                        .snapshot
                        .boards
                        .iter()
                        .filter(|b| b.kind == kind)
                        .map(|b| b.id)
                        .collect();
                    if ids.is_empty() || self.busy {
                        return Task::none();
                    }
                    self.busy = true;
                    let engine = self.engine.clone();
                    return Task::perform(
                        async move {
                            for id in ids {
                                engine
                                    .execute(Command::RemoveBoard(id))
                                    .await
                                    .map_err(|e| e.0)?;
                            }
                            Ok(())
                        },
                        Message::Applied,
                    );
                }
                Err(e) => self.error = e,
            },
            Msg::Project(kind, choice) => self.load_draft(kind, Some(choice.id)),
            Msg::RemoveConnection(kind) => {
                if let Some(id) = self.saved_board(kind).map(|b| b.id) {
                    return self.apply(Command::RemoveBoard(id));
                }
            }
            Msg::OpenUrl(url) => open_url(&url),
            Msg::NewSync(kind) => {
                let free = self.snapshot.projects.iter().map(|p| p.id).find(|id| {
                    !self
                        .snapshot
                        .boards
                        .iter()
                        .any(|b| b.kind == kind && b.project_id == *id)
                });
                match free {
                    Some(id) => {
                        self.load_draft(kind, Some(id));
                        self.boards.editing = Some(kind);
                    }
                    None => self.error = format!("Every project already has a {kind} sync."),
                }
            }
            Msg::SyncProject(kind, project) => {
                self.load_draft(kind, Some(project));
                return self.boards_update(Msg::SyncNow(kind));
            }
            Msg::Edit(kind, project) => {
                self.load_draft(kind, Some(project));
                self.boards.editing = Some(kind);
            }
            Msg::CloseForm => self.boards.editing = None,
            Msg::RemoveProject(kind, project) => {
                self.confirm = None;
                self.load_draft(kind, Some(project));
                return self.boards_update(Msg::RemoveConnection(kind));
            }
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
                self.boards.editing = None;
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
            None if side.checking => ("Checking…".into(), Tone::Neutral),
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
            let mut head = row![
                tone("●".into(), level).size(13),
                text(kind.label()).size(17).font(BOLD),
                tone(label, level).size(13),
                iced::widget::Space::new().width(Fill),
            ]
            .spacing(8)
            .align_y(iced::Center);
            let mut body = column![].spacing(10);
            if connected {
                head = head.push(
                    button("Disconnect")
                        .on_press(Message::Boards(Msg::Disconnect(kind)))
                        .style(outline),
                );
            } else {
                body = body.push(guide(kind, &side.key));
                let input = |placeholder: &'static str, value: &str, key: &'static str| {
                    text_input(placeholder, value)
                        .secure(true)
                        .on_input(move |s| Message::Boards(Msg::Field(kind, key, s)))
                        .on_submit_maybe(
                            ready(kind, side).then_some(Message::Boards(Msg::Connect(kind))),
                        )
                        .padding(10)
                        .style(input_style)
                };
                let connect = button(if side.connecting {
                    "Connecting…"
                } else {
                    "Connect"
                })
                .on_press_maybe(
                    (ready(kind, side) && !side.connecting)
                        .then_some(Message::Boards(Msg::Connect(kind))),
                )
                .padding([9, 18])
                .style(primary);
                body = match kind {
                    // One field and its button share a line.
                    BoardKind::ClickUp => body.push(
                        row![
                            input("Personal API token (pk_…)", &side.token, "token").width(Fill),
                            connect
                        ]
                        .spacing(10)
                        .align_y(iced::Center),
                    ),
                    BoardKind::Trello => body
                        .push(input("API key", &side.key, "key"))
                        .push(input("Token", &side.token, "token"))
                        .push(connect),
                };
            }
            out = out.push(
                container(column![head, body].spacing(12))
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
        page = page.push(self.sync_list());
        if let Some(kind) = self.boards.editing {
            page = page.push(self.board_card(kind));
        }
        iced::widget::scrollable(page.padding([0, 4]))
            .height(Fill)
            .into()
    }

    /// Every saved sync, each with its own Sync now and Remove, and a button to add another.
    fn sync_list(&self) -> Element<'_, Message> {
        let mut list = column![text("Your board syncs").size(17).font(BOLD)].spacing(8);
        if self.snapshot.boards.is_empty() {
            list = list.push(
                text("None yet. Connect a board in Settings → Services, then create a sync below.")
                    .size(12)
                    .style(muted_text),
            );
        }
        for b in &self.snapshot.boards {
            let project = self
                .snapshot
                .projects
                .iter()
                .find(|p| p.id == b.project_id)
                .map_or("Unknown project", |p| p.name.as_str());
            let target = if b.scope.is_empty() {
                "all"
            } else {
                side_choice_name(&self.side(b.kind).account, &b.scope)
            };
            let when = match (b.daily_minutes, b.next_at.filter(|_| b.enabled)) {
                (None, _) => "manual".to_owned(),
                (Some(m), None) => format!("daily {} (off)", format_time(m)),
                (Some(m), Some(next)) => format!(
                    "daily {} · next {}",
                    format_time(m),
                    next.with_timezone(&chrono::Local).format("%a %b %d, %H:%M")
                ),
            };
            let mut info = column![
                text(format!("{project}  ←  {} · {target}", b.kind)).size(14),
                text(when).size(12).style(muted_text),
            ]
            .spacing(2);
            if let Some(last) = &b.last {
                info = info.push(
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
            let syncing = self.side(b.kind).syncing;
            list = list.push(
                container(
                    row![
                        info.width(Fill),
                        button("Edit")
                            .on_press(Message::Boards(Msg::Edit(b.kind, b.project_id)))
                            .style(outline),
                        button(if syncing { "Syncing…" } else { "Sync now" })
                            .on_press_maybe(
                                (!syncing)
                                    .then_some(Message::Boards(Msg::SyncProject(b.kind, b.project_id)))
                            )
                            .style(outline),
                        self.confirm_button(
                            "Remove",
                            format!("board-remove-{}", b.id),
                            Message::Boards(Msg::RemoveProject(b.kind, b.project_id)),
                        ),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                )
                .padding(12)
                .width(Fill)
                .style(card),
            );
        }
        let mut add = row![].spacing(8);
        for kind in BoardKind::ALL {
            add = add.push(
                button(text(format!("+ New {kind} sync")))
                    .on_press_maybe(
                        self.is_connected(kind).then_some(Message::Boards(Msg::NewSync(kind))),
                    )
                    .padding([8, 16])
                    .style(primary),
            );
        }
        list.push(add).into()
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
        body = body.push(
            text(if self.saved_board(kind).is_some() {
                "Editing this project's sync. Pick another project to edit or add its own."
            } else {
                "New sync: choose the project and the board, then press Create sync."
            })
            .size(12)
            .style(muted_text),
        );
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
                    .style(input_style)
                    .into(),
            ))
            .push(labelled(
                "Daily sync",
                toggler(side.enabled)
                    .on_toggle(move |on| Message::Boards(Msg::Enabled(kind, on)))
                    .into(),
            ));
        let saved = self.saved_board(kind);
        let actions = row![
            button(if saved.is_some() {
                "Save changes"
            } else {
                "Create sync"
            })
            .on_press(Message::Boards(Msg::Save(kind)))
            .width(FORM_BUTTON)
            .padding([8, 16])
            .style(primary),
            button("Cancel")
                .on_press(Message::Boards(Msg::CloseForm))
                .width(FORM_BUTTON)
                .padding([8, 16])
                .style(outline),
        ]
        .spacing(10);
        body = body.push(actions);
        container(body).padding(16).width(Fill).style(card).into()
    }
}

/// The name of a workspace or board id, falling back to the id itself.
fn side_choice_name<'a>(account: &'a Option<Result<Account, String>>, id: &'a str) -> &'a str {
    account
        .as_ref()
        .and_then(|a| a.as_ref().ok())
        .and_then(|a| a.choices.iter().find(|(i, _)| i == id))
        .map_or(id, |(_, name)| name.as_str())
}

/// Both fields a board needs are filled in.
fn ready(kind: BoardKind, side: &Side) -> bool {
    !side.token.trim().is_empty() && (kind == BoardKind::ClickUp || !side.key.trim().is_empty())
}

/// Opens an https page in the user's browser; anything else is ignored.
fn open_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = command.arg(url).spawn();
}

/// Numbered steps for getting the credentials, with a button for each page to visit.
fn guide<'a>(kind: BoardKind, key: &str) -> Element<'a, Message> {
    let step = |n: u8, what: &'static str| {
        row![
            text(format!("{n}.")).size(12).width(18),
            text(what).size(12).style(muted_text)
        ]
        .spacing(4)
    };
    let open = |label: &'static str, url: String| {
        button(label)
            .on_press(Message::Boards(Msg::OpenUrl(url)))
            .padding([4, 10])
            .style(outline)
    };
    let mut steps = column![text("How to connect").size(13).font(BOLD)].spacing(6);
    match kind {
        BoardKind::ClickUp => {
            steps = steps
                .push(step(1, "Open ClickUp, click your avatar, then Settings → Apps."))
                .push(open("Open ClickUp Apps", "https://app.clickup.com/settings/apps".into()))
                .push(step(2, "Under API Token press Generate (or Regenerate) and copy the token that starts with pk_."))
                .push(step(3, "Paste it below and press Connect. It can do everything you can in ClickUp, so keep it private; Wise only reads your tasks."));
        }
        BoardKind::Trello => {
            // The key is letters and digits only; anything else would be refused on Connect anyway.
            let key = key.trim();
            let token_url = format!(
                "https://trello.com/1/authorize?expiration=never&scope=read&response_type=token&key={key}"
            );
            let token_button = if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric())
            {
                button("Get my token")
                    .on_press(Message::Boards(Msg::OpenUrl(token_url)))
                    .padding([4, 10])
                    .style(outline)
            } else {
                button("Get my token (enter the API key first)")
                    .padding([4, 10])
                    .style(outline)
            };
            steps = steps
                .push(step(1, "Open the Trello Power-Up admin page, create a Power-Up (any name) and generate an API key on its API key tab."))
                .push(open("Open Trello Power-Ups", "https://trello.com/power-ups/admin".into()))
                .push(step(2, "Paste the API key below, then press Get my token, press Allow, and copy the token Trello shows. It can only read."))
                .push(token_button)
                .push(step(3, "Paste the token below and press Connect."));
        }
    }
    container(steps)
        .padding(12)
        .width(Fill)
        .style(group_box)
        .into()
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
