#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod app_icon;
mod avatar;
mod boards;
mod docs;
mod gates_view;
mod pet;
mod sessions;
mod tray;
mod ui;
mod workflows;
mod workflows_view;
use chrono::{DateTime, Datelike, Utc};
use iced::{
    Animation, Color, Element,
    Length::Fill,
    Point, Subscription, Task, Theme,
    animation::Easing,
    keyboard, mouse,
    time::Instant,
    widget::{
        self, button, checkbox, column, container, markdown, mouse_area, pick_list, row,
        scrollable, text, text_editor, text_input, toggler,
    },
    window,
};
use std::{collections::HashMap, path::PathBuf, sync::atomic::Ordering, time::Duration};
use ui::components::*;
use uuid::Uuid;
use wise_domain::*;
use wise_runtime::{
    Engine, catalog,
    connect::{self, Connection, ServiceStatus},
    hosting::{self, Host, HostStatus},
    manage::{self, McpServer, Plugin, PluginAction},
    place,
    prefs::{SavedState, ServicePrefs},
};

/// The last saved results of the agent CLIs, shown until a fresh check replaces them.
fn remembered_services(prefs: &ServicePrefs) -> Vec<ServiceStatus> {
    connect::SERVICES
        .iter()
        .filter_map(|p| {
            let saved = prefs.state(p.executable())?;
            Some(ServiceStatus {
                provider: *p,
                path: Some(PathBuf::from(&saved.path)),
                version: saved.version.clone(),
                connection: saved_connection(saved),
            })
        })
        .collect()
}

fn remembered_hosts(prefs: &ServicePrefs) -> Vec<HostStatus> {
    Host::ALL
        .iter()
        .filter_map(|h| {
            let saved = prefs.state(h.executable())?;
            Some(HostStatus {
                host: *h,
                path: Some(PathBuf::from(&saved.path)),
                version: saved.version.clone(),
                connection: saved_connection(saved),
            })
        })
        .collect()
}

fn saved_connection(saved: &SavedState) -> Connection {
    if saved.ok {
        Connection::Connected
    } else {
        Connection::Failed(saved.message.clone())
    }
}

/// Pixels the pointer must travel before a press on a card counts as a drag rather than a click.
const DRAG_THRESHOLD: f32 = 6.0;
const GHOST_WIDTH: f32 = 190.0;
const MODAL_WIDTH: f32 = 720.0;
const MODAL_MAX_HEIGHT: f32 = 780.0;
/// How far (px) the modal rises while it fades in.
const MODAL_SLIDE: f32 = 28.0;

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    // Prefer the low-power GPU: Wise stays in the tray all day, and on a hybrid laptop the
    // integrated GPU drives the screen and is as smooth here. `WGPU_POWER_PREF=high` overrides.
    if std::env::var_os("WGPU_POWER_PREF").is_none() {
        // SAFETY: first statement of `main`, before any other thread exists.
        unsafe { std::env::set_var("WGPU_POWER_PREF", "low") };
    }
    let args: Vec<_> = std::env::args().collect();
    if args.iter().any(|a| a == "--help") {
        println!(
            "Wise — local Rust agent workspace\n\ncargo run -p wise-desktop\nWISE_DATA_DIR=/path/to/data wise\nwise --restore-backup /path/to/backup.db\nwise --smoke-test (temporary UI verification; exits automatically)\nwise --pet /path/to/pet.json (started by Wise itself: the robot on the desktop)\n\nBackups include a .attachments sibling directory. Restore requires a new data directory."
        );
        return Ok(());
    }
    // The pet is a second process of this program; it must not touch the data directory, which the
    // main window holds.
    if let Some(position) = args.iter().position(|a| a == "--pet") {
        let file = args.get(position + 1).ok_or("Missing pet file")?;
        return Ok(pet::run(PathBuf::from(file))?);
    }
    let root = wise_runtime::data_directory()?;
    if let Some(position) = args.iter().position(|a| a == "--restore-backup") {
        let source = PathBuf::from(args.get(position + 1).ok_or("Missing backup path")?);
        wise_runtime::restore_backup(&source, &root)?;
        println!("Restored to {}", root.display());
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let engine = Engine::open(root, runtime.handle().clone())?;
    engine.start_scheduler();
    let tray = tray::TrayState::default();
    runtime.spawn(tray::start(tray.clone()));
    let smoke = args.iter().any(|a| a == "--smoke-test");
    let app_engine = engine.clone();
    let result = iced::application(
        move || Wise::boot(app_engine.clone(), tray.clone(), smoke),
        Wise::update,
        Wise::view,
    )
    .title("Wise — your local agent workspace")
    .theme(Wise::theme)
    .settings(iced::Settings {
        default_text_size: 14.into(),
        ..Default::default()
    })
    // After `.settings`, which would otherwise replace the fonts.
    .font(include_bytes!("../../../assets/fonts/lucide.ttf").as_slice())
    .subscription(Wise::subscription)
    .window(window::Settings {
        size: iced::Size::new(1360., 900.),
        min_size: Some(iced::Size::new(640., 480.)),
        exit_on_close_request: false,
        icon: window::icon::from_rgba(app_icon::app_icon_rgba(128), 128, 128).ok(),
        // Must match wise.desktop (and its StartupWMClass), or the dock shows a second, generic
        // app next to the pinned one.
        platform_specific: window::settings::PlatformSpecific {
            application_id: "wise".into(),
            ..Default::default()
        },
        ..Default::default()
    })
    .run();
    let stopped = runtime.block_on(engine.shutdown());
    // Dropping the runtime would wait for every background task (the tray, a stuck blocking
    // call), so a window that had already closed could leave Wise running. Do not wait.
    runtime.shutdown_background();
    stopped?;
    result?;
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Projects,
    Board,
    Issues,
    Runs,
    Agents,
    Skills,
    Schedules,
    Mcp,
    Plugins,
    Workflows,
    BoardSync,
    Documents,
    Inbox,
    Settings,
}
/// What the overlay panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalKind {
    Issue,
    Mcp,
    Project,
    Document,
}
/// Which skills the Skills page lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkillScope {
    All,
    Service(Provider),
    Custom,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InboxTab {
    All,
    Unread,
    Read,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Appearance,
    Board,
    Services,
    Data,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Work,
    Runs,
    Team,
    Auto,
}
impl Page {
    fn section(self) -> Option<Section> {
        match self {
            Self::Overview
            | Self::Projects
            | Self::Board
            | Self::Issues
            | Self::Inbox
            | Self::Documents => {
                Some(Section::Work)
            }
            Self::Runs => Some(Section::Runs),
            Self::Agents | Self::Skills | Self::Mcp | Self::Plugins => Some(Section::Team),
            Self::Schedules | Self::Workflows | Self::BoardSync => Some(Section::Auto),
            Self::Settings => None,
        }
    }
    const ALL: [Self; 15] = [
        Self::Overview,
        Self::Projects,
        Self::Board,
        Self::Issues,
        Self::Runs,
        Self::Agents,
        Self::Skills,
        Self::Schedules,
        Self::Mcp,
        Self::Plugins,
        Self::Workflows,
        Self::BoardSync,
        Self::Inbox,
        Self::Documents,
        Self::Settings,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Projects => "Projects",
            Self::Board => "Board",
            Self::Issues => "Issues",
            Self::Runs => "Runs & review",
            Self::Agents => "Agents",
            Self::Skills => "Skills",
            Self::Schedules => "Schedules",
            Self::Mcp => "MCP servers",
            Self::Plugins => "Plugins",
            Self::Workflows => "Workflows",
            Self::BoardSync => "Board sync",
            Self::Inbox => "Inbox",
            Self::Documents => "Documents",
            Self::Settings => "Settings",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    id: Uuid,
    label: String,
}
impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}
/// How an issue is run: by one agent, or by a workflow of agents and confirmations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RunHow {
    #[default]
    Agent,
    Workflow,
}
#[derive(Default)]
struct Form {
    avatar: wise_domain::Avatar,
    name: String,
    color: String,
    title: String,
    body: text_editor::Content,
    /// Labels ticked on the task being edited or created.
    labels: Vec<String>,
    /// A new label typed in Settings → Board.
    new_label: String,
    /// RFC 3339 end of the chosen due day, or empty for none.
    due: String,
    /// The reminder picked for a task not created yet.
    remind: Option<DateTime<Utc>>,
    /// The reminder date and time picker, while it is open.
    picker: Option<ui::views::issues::Pick>,
    /// A note typed in the task's activity.
    note: String,
    source: String,
    executable: String,
    args: String,
    model: String,
    agent_prompt: text_editor::Content,
    service_skills: Vec<String>,
    mcp_servers: Vec<String>,
    lean_context: bool,
    skill_filter: String,
    /// Search box on the Skills page (the agent form has its own).
    skills_search: String,
    schedule_title: String,
    schedule_body: text_editor::Content,
    /// Title typed for a new subtask of the open issue.
    subtask: String,
    skill_ids: Vec<Uuid>,
    interval: String,
    /// The "Every N unit" the interval is typed as; `interval` holds the minutes they make.
    interval_count: String,
    interval_unit: ui::views::schedules::IntervalUnit,
    backup: String,
    mcp_name: String,
    mcp_target: String,
    plugin_id: String,
    resource_title: String,
    resource_location: String,
}
/// Whether a task matches the search box; `search` is already lower case.
fn matches_search(issue: &Issue, search: &str) -> bool {
    format!(
        "{} {} {} {}",
        issue.number,
        issue.title,
        issue.description,
        issue.labels.join(" ")
    )
    .to_lowercase()
    .contains(search)
}
struct Wise {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    native_tray: Option<tray::NativeTray>,
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    native_tray_attempted: bool,
    engine: Engine,
    tray: tray::TrayState,
    snapshot: Snapshot,
    page: Page,
    project: Option<Uuid>,
    issue: Option<Uuid>,
    run: Option<Uuid>,
    agent: Option<Uuid>,
    assigned_agent: Option<Uuid>,
    run_how: RunHow,
    run_workflow: Option<Uuid>,
    skill: Option<Uuid>,
    provider: Provider,
    form: Form,
    search: String,
    prompt: String,
    events: Vec<RunEvent>,
    transcript: text_editor::Content,
    parsed: Vec<markdown::Item>,
    diff: Vec<wise_domain::diff::FileDiff>,
    /// Index into `diff` of the file whose lines are shown.
    diff_file: usize,
    markdown: bool,
    /// The agent prompt shown rendered instead of editable; parsed only while it is shown.
    prompt_preview: bool,
    prompt_parsed: Vec<markdown::Item>,
    following: bool,
    error: String,
    busy: bool,
    polling: bool,
    event_polling: bool,
    event_generation: u64,
    diff_generation: u64,
    status: String,
    smoke: bool,
    ticks: u32,
    flash_until: u32,
    creating_project: bool,
    /// The project the modal is changing; `None` while it creates one.
    editing_project: Option<Uuid>,
    select_newest_project: bool,
    /// Board/Issues/Overview show every project unless a project filter is chosen.
    show_all: bool,
    /// Issue being dragged on the board, and the lane the pointer is over.
    drag: Option<Uuid>,
    drop_lane: Option<Status>,
    /// Where in the lane the card would land: before this card, or (`drop_end`) after the last one.
    drop_before: Option<Uuid>,
    drop_end: bool,
    filter_restored: bool,
    services: Vec<ServiceStatus>,
    /// The user's own CLI paths and the last connection results, kept between runs.
    prefs: ServicePrefs,
    /// Path fields in Settings → Services, by service key, until the user saves them.
    path_drafts: HashMap<String, String>,
    testing: Option<Provider>,
    hosts: Vec<HostStatus>,
    /// Per provider: the models and skills its own CLI already has.
    catalog: Vec<(
        Provider,
        Vec<catalog::ModelChoice>,
        Vec<catalog::ServiceSkill>,
    )>,
    testing_host: Option<Host>,
    resource_kind: ResourceKind,
    adding_resource: bool,
    /// Issue modal: `modal_open` is the target state, `modal_anim` eases toward it.
    modal_open: bool,
    /// What the open modal shows; the issue modal unless something else opened it.
    modal_kind: ModalKind,
    /// Service shown on the MCP page; `None` is every service.
    mcp_filter: Option<Provider>,
    skill_scope: SkillScope,
    /// A Codex or Claude Code skill shown read-only on the Skills page.
    viewing_skill: Option<(Provider, String)>,
    skill_preview: bool,
    skill_parsed: Vec<markdown::Item>,
    wf: workflows::State,
    sessions: sessions::State,
    /// The run whose terminal the Runs page shows instead of a transcript.
    terminal_run: Option<Uuid>,
    /// The Runs page shows the running workflow's step wizard.
    show_workflow: bool,
    boards: boards::State,
    modal_anim: Animation<bool>,
    inbox_tab: InboxTab,
    settings_tab: SettingsTab,
    docs: docs::State,
    editor: Option<connect::ToolStatus>,
    /// One eased 0..1 value per hovered menu item, so hover fades instead of snapping.
    hover: HashMap<String, Animation<bool>>,
    mcp: Vec<McpServer>,
    /// claude.ai connectors, shown read-only; `None` until the CLI has answered.
    connectors: Option<Vec<McpServer>>,
    /// Tokens of terminal and workflow runs, from the CLIs' own logs.
    usage: std::collections::HashMap<Uuid, (u64, u64)>,
    /// Finished runs at the last scan; a new one means reading the logs again.
    usage_scanned: Option<usize>,
    plugins: Vec<Plugin>,
    /// False until the first load finishes, so an empty list is not mistaken for "none".
    manage_loaded: (bool, bool),
    mcp_provider: Provider,
    managing: bool,
    /// Set by the Recheck button so the next detection result is announced.
    rechecking: bool,
    /// Key of the Remove/Uninstall button waiting for its second click.
    confirm: Option<String>,
    now: Instant,
    creating_issue: bool,
    creating_schedule: bool,
    cal_open: bool,
    /// First day of the month the calendar shows.
    cal_month: chrono::NaiveDate,
    /// Files waiting to be attached, one at a time.
    files: std::collections::VecDeque<(Uuid, PathBuf)>,
    adding_label: bool,
    /// Files are being dragged over the window.
    drop_hover: bool,
    /// Drag ghost: pointer position, where the drag began, and whether it moved enough to be a drag.
    cursor: Option<Point>,
    drag_origin: Option<Point>,
    drag_moved: bool,
    quitting: bool,
    pet: pet::Watch,
    window: Option<window::Id>,
    /// Logical window width; the dock sizes its buttons from it.
    win_width: f32,
}
#[derive(Debug, Clone)]
enum Message {
    Tick,
    Snapshot(std::result::Result<Snapshot, String>),
    Applied(std::result::Result<(), String>),
    Page(Page),
    InboxTab(InboxTab),
    Workflow(workflows::Msg),
    Session(sessions::Msg),
    OpenTerminal,
    SettingsTab(SettingsTab),
    Hover(String, bool),
    McpLoaded(Vec<McpServer>),
    ConnectorsLoaded(Vec<McpServer>),
    UsageLoaded(std::collections::HashMap<Uuid, (u64, u64)>),
    PluginsLoaded(Vec<Plugin>),
    McpProvider(Provider),
    McpFilter(Option<Provider>),
    SkillScopeChoice(SkillScope),
    ViewServiceSkill(Provider, String),
    SkillPreview(bool),
    ImportSkill,
    SkillImported(Option<std::result::Result<(String, String), String>>),
    OpenMcpModal,
    OpenProjectModal,
    EditProject(Uuid),
    Confirm(String),
    Recheck,
    Boards(boards::Msg),
    BrowseBackup,
    BackupPicked(Option<PathBuf>),
    BrowseExport,
    ExportPicked(Option<PathBuf>),
    Exported(std::result::Result<PathBuf, String>),
    ReopenChat(Uuid),
    /// Open the Runs page on the running workflow's step wizard.
    ShowWorkflowRun,
    RunHow(RunHow),
    /// Add or remove a folder from the open task's sources; the nil id is "no folder".
    ToggleSource(Uuid),
    RunWorkflow(Choice),
    StartWorkflow,
    ResourceKind(ResourceKind),
    AddResource,
    BrowseResource,
    ResourcePicked(Option<PathBuf>),
    CheckEditor,
    EditorDetected(connect::ToolStatus),
    HostsDetected(Vec<HostStatus>),
    TestHost(Host),
    HostTested(HostStatus),
    AddMcp,
    RemoveMcp(Provider, String),
    PluginDo(PluginAction, String),
    /// Result of an MCP/plugin change; the flag says whether to clear the input fields.
    ManageDone(std::result::Result<String, String>, bool),
    Project(Choice),
    SelectIssue(Uuid),
    SelectRun(Uuid),
    SelectAgent(Uuid),
    SelectSkill(Uuid),
    Field(&'static str, String),
    Body(text_editor::Action),
    Transcript(text_editor::Action),
    DiffFile(usize),
    IntervalUnit(ui::views::schedules::IntervalUnit),
    IntervalPreset(u32, ui::views::schedules::IntervalUnit),
    Provider(Provider),
    AgentChoice(Choice),
    ToggleSkill(Uuid, bool),
    ToggleServiceSkill(String, bool),
    ToggleMcpServer(String, bool),
    LeanContext(bool),
    AvatarCharacter(&'static str),
    AvatarColor(String),
    PromptPreview(bool),
    AgentPrompt(text_editor::Action),
    Model(String),
    CatalogLoaded(
        Vec<(
            Provider,
            Vec<catalog::ModelChoice>,
            Vec<catalog::ServiceSkill>,
        )>,
    ),
    CreateProject,
    NewColor(String),
    IssueProject(Choice),
    OpenIssue(Uuid),
    CloseModal,
    Frame(Instant),
    CursorMoved(Point),
    Noop,
    Detected(Vec<ServiceStatus>),
    /// A service's path field changed: its key and the text.
    PathEdit(String, String),
    /// Use the typed path for this service key and look again.
    PathSave(String),
    TestService(Provider),
    ServiceTested(ServiceStatus),
    DragStart(Uuid),
    LaneEnter(Status),
    LaneExit(Status),
    CardEnter(Uuid),
    EndEnter,
    DragEnd,
    NewIssue,
    CreateIssue,
    AddSubtask,
    SaveIssue,
    SetReminder(Option<DateTime<Utc>>),
    /// Opens, changes or closes (`None`) the reminder picker.
    RemindPicker(Option<ui::views::issues::Pick>),
    Advance(Uuid),
    Start,
    SaveAgent,
    NewAgent,
    DeleteAgent(Uuid),
    SaveSkill,
    NewSkill,
    AddComment,
    ToggleLabel(String),
    AddLabel,
    RemoveLabel(String),
    OpenBoardSettings,
    CalToggle,
    CalMonth(i32),
    CalPick(chrono::NaiveDate),
    CalClear,
    AttachBrowse,
    AttachPicked(Vec<PathBuf>),
    FileDropped(PathBuf),
    Schedule,
    ScheduleBody(text_editor::Action),
    ToggleSchedule(Uuid),
    ReadNotices,
    Execute(Command),
    Events(Uuid, u64, std::result::Result<Vec<RunEvent>, String>),
    OlderEvents,
    LatestEvents,
    Diff,
    DiffLoaded(Uuid, u64, std::result::Result<String, String>),
    CopyTranscript,
    Export,
    /// Open a folder in VS Code.
    OpenEditor(PathBuf),
    Markdown(bool),
    Link(String),
    Docs(docs::Msg),
    /// The colour theme, and whether it is a dark one.
    Appearance(ColorTheme, bool),
    Notifications(bool),
    /// The desktop pet: on or off, staying when idle, and back to its corner.
    Pet(bool),
    PetStays(bool),
    PetHome,
    Backup,
    Quit,
    QuitDone(std::result::Result<(), String>),
    Window(window::Id, window::Event),
    Key(keyboard::Key, keyboard::Modifiers),
    WindowId(Option<window::Id>),
    Screenshot(window::Screenshot, String),
}
impl Wise {
    fn boot(engine: Engine, tray: tray::TrayState, smoke: bool) -> (Self, Task<Message>) {
        let load = engine.clone();
        let prefs = ServicePrefs::load(engine.root());
        (
            Self {
                #[cfg(any(target_os = "windows", target_os = "macos"))]
                native_tray: None,
                #[cfg(any(target_os = "windows", target_os = "macos"))]
                native_tray_attempted: false,
                engine,
                tray,
                snapshot: Snapshot::default(),
                page: Page::Overview,
                project: None,
                issue: None,
                run: None,
                agent: None,
                assigned_agent: None,
                run_how: RunHow::default(),
                run_workflow: None,
                skill: None,
                provider: Provider::Codex,
                form: Form {
                    interval: "60".into(),
                    interval_count: "1".into(),
                    interval_unit: ui::views::schedules::IntervalUnit::Hours,
                    args: "[]".into(),
                    ..Default::default()
                },
                search: String::new(),
                prompt: String::new(),
                events: vec![],
                transcript: text_editor::Content::new(),
                parsed: vec![],
                diff: vec![],
                diff_file: 0,
                markdown: false,
                prompt_preview: false,
                prompt_parsed: vec![],
                following: true,
                error: String::new(),
                busy: false,
                polling: true,
                event_polling: false,
                event_generation: 0,
                diff_generation: 0,
                status: "Opening local workspace…".into(),
                smoke,
                ticks: 0,
                flash_until: 0,
                creating_project: false,
                editing_project: None,
                select_newest_project: false,
                show_all: true,
                drag: None,
                drop_lane: None,
                drop_before: None,
                drop_end: false,
                filter_restored: false,
                services: remembered_services(&prefs),
                testing: None,
                hosts: remembered_hosts(&prefs),
                path_drafts: HashMap::new(),
                catalog: vec![],
                testing_host: None,
                resource_kind: ResourceKind::Folder,
                adding_resource: false,
                modal_open: false,
                modal_kind: ModalKind::Issue,
                mcp_filter: None,
                skill_scope: SkillScope::All,
                viewing_skill: None,
                skill_preview: false,
                skill_parsed: vec![],
                wf: workflows::State::default(),
                sessions: sessions::State::default(),
                terminal_run: None,
                show_workflow: false,
                boards: boards::State::remembered(&prefs),
                prefs,
                inbox_tab: InboxTab::All,
                settings_tab: SettingsTab::General,
                docs: Default::default(),
                editor: None,
                hover: HashMap::new(),
                mcp: vec![],
                connectors: None,
                usage: Default::default(),
                usage_scanned: None,
                plugins: vec![],
                manage_loaded: (false, false),
                mcp_provider: Provider::Claude,
                managing: false,
                rechecking: false,
                confirm: None,
                modal_anim: Animation::new(false)
                    .duration(Duration::from_millis(220))
                    .easing(Easing::EaseOutCubic),
                now: Instant::now(),
                creating_issue: false,
                creating_schedule: false,
                cal_open: false,
                cal_month: first_of_month(Utc::now().date_naive()),
                files: Default::default(),
                adding_label: false,
                drop_hover: false,
                cursor: None,
                drag_origin: None,
                drag_moved: false,
                quitting: false,
                pet: pet::Watch::default(),
                window: None,
                win_width: 1360.0,
            },
            Task::batch([
                Task::perform(
                    async move { load.snapshot().await.map_err(|e| e.0) },
                    Message::Snapshot,
                ),
                window::oldest().map(Message::WindowId),
            ]),
        )
    }
    fn theme(&self) -> Theme {
        let settings = &self.snapshot.settings;
        ui::theme::build(settings.dark_mode, settings.color_theme)
    }
    fn subscription(&self) -> Subscription<Message> {
        let animating = self.modal_anim.is_animating(self.now)
            || self.hover.values().any(|a| a.is_animating(self.now));
        let frames = if animating {
            // Display frames follow the monitor's refresh rate; the timer is a fallback for
            // setups that never deliver frame events (such as a virtual display).
            Subscription::batch([
                window::frames().map(Message::Frame),
                iced::time::every(Duration::from_millis(16)).map(Message::Frame),
            ])
        } else {
            Subscription::none()
        };
        // Pointer tracking only while a card is held, so idle redraws stay free.
        let pointer = if self.drag.is_some() {
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::CursorMoved(position))
                }
                _ => None,
            })
        } else {
            Subscription::none()
        };
        // Notes change outside Wise, so the open Documents page keeps itself up to date.
        let documents = if self.page == Page::Documents {
            iced::time::every(Duration::from_secs(3)).map(|_| Message::Docs(docs::Msg::Sync))
        } else {
            Subscription::none()
        };
        Subscription::batch([
            frames,
            documents,
            pointer,
            self.wf.subscription(),
            self.sessions.subscription(),
            iced::time::every(Duration::from_millis(600)).map(|_| Message::Tick),
            window::events().map(|(id, e)| Message::Window(id, e)),
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    Some(Message::DragEnd)
                }
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    Some(Message::Key(key, modifiers))
                }
                _ => None,
            }),
        ])
    }
    fn apply(&mut self, command: Command) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        self.busy = true;
        self.error.clear();
        let engine = self.engine.clone();
        Task::perform(
            async move { engine.execute(command).await.map_err(|e| e.0) },
            Message::Applied,
        )
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        // Opening a page that shows tokens re-reads them; a snapshot does when a run has finished.
        if matches!(message, Message::Page(Page::Overview | Page::Runs)) {
            self.usage_scanned = None;
        }
        let scan = matches!(
            message,
            Message::Snapshot(Ok(_)) | Message::Page(Page::Overview | Page::Runs)
        );
        let task = self.handle(message);
        if scan {
            Task::batch([task, self.scan_usage()])
        } else {
            task
        }
    }
    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.ticks += 1;
                #[cfg(any(target_os = "windows", target_os = "macos"))]
                {
                    if !self.native_tray_attempted {
                        self.native_tray_attempted = true;
                        match tray::NativeTray::new(&self.tray) {
                            Ok(tray) => self.native_tray = Some(tray),
                            Err(e) => self.error = format!("Tray unavailable: {e}"),
                        }
                    }
                    if let Some(tray) = &self.native_tray {
                        tray.poll(&self.tray);
                    }
                }
                if self.smoke {
                    // WISE_SMOKE_WORKFLOW=1 adds frames that open Workflows and start the first
                    // workflow (use it with WISE_CLAUDE_BIN pointing at a stand-in `claude`).
                    let workflow_frames = std::env::var_os("WISE_SMOKE_WORKFLOW").is_some();
                    if self.ticks > if workflow_frames { 60 } else { 42 } {
                        return self.update(Message::Quit);
                    }
                    if self.ticks.is_multiple_of(2) {
                        self.page = match self.ticks {
                            2 => Page::Overview,
                            4 => Page::Board,
                            6 => Page::Issues,
                            8 | 10 => Page::Runs,
                            12 => Page::Agents,
                            14 => Page::Skills,
                            16 => Page::Schedules,
                            18 => Page::Inbox,
                            20 => Page::Projects,
                            22 | 24 | 26 | 28 => Page::Mcp,
                            30 => Page::Plugins,
                            _ => Page::Settings,
                        };
                        if workflow_frames && self.ticks >= 44 {
                            // A started workflow is followed on the Runs page.
                            self.page = if self.ticks >= 48 {
                                Page::Runs
                            } else {
                                Page::Workflows
                            };
                            if self.ticks == 44 {
                                let _ = self.workflows_opened();
                            }
                            if self.ticks == 46 {
                                self.wf.task = "Smoke test".into();
                                return self.workflow_update(workflows::Msg::Start);
                            }
                        }
                        if self.ticks == 22 {
                            return self.load_manage();
                        }
                        if self.ticks == 32 {
                            self.settings_tab = SettingsTab::Services;
                            return self.detect_services();
                        }
                        if self.ticks == 40 {
                            // Last frame: the Inbox's Read tab.
                            self.page = Page::Inbox;
                            self.inbox_tab = InboxTab::Read;
                        }
                        if self.ticks == 36 || self.ticks == 38 {
                            self.close_modal();
                            self.settings_tab = if self.ticks == 36 {
                                SettingsTab::General
                            } else {
                                SettingsTab::Data
                            };
                        }
                        if self.ticks == 34 {
                            // Last frame: the issue modal, to check it is centered.
                            if let Some(id) = self.snapshot.issues.first().map(|i| i.id) {
                                self.page = Page::Board;
                                return self.update(Message::OpenIssue(id));
                            }
                        }
                        if self.ticks == 6
                            && let Some(id) = self.snapshot.issues.first().map(|i| i.id)
                        {
                            let _ = self.update(Message::SelectIssue(id));
                        }
                        if self.ticks == 8
                            && let Some(id) = self.snapshot.runs.first().map(|r| r.id)
                        {
                            let events = self.update(Message::SelectRun(id));
                            let diff = self.update(Message::Diff);
                            return Task::batch([events, diff]);
                        }
                        if self.ticks == 10 {
                            self.markdown = true;
                        }
                        if self.ticks == 12
                            && let Some(id) = self.snapshot.agents.first().map(|a| a.id)
                        {
                            let _ = self.update(Message::SelectAgent(id));
                        }
                        if self.ticks == 14
                            && let Some(id) = self.snapshot.skills.first().map(|s| s.id)
                        {
                            let _ = self.update(Message::SelectSkill(id));
                        }
                    } else if self.ticks >= 3
                        && let Some(id) = self.window
                    {
                        let label = format!("{:02}-{:?}", self.ticks, self.page);
                        return Task::future(async {
                            tokio::time::sleep(Duration::from_millis(450)).await;
                        })
                        .then(move |_| window::screenshot(id))
                        .map(move |s| Message::Screenshot(s, label.clone()));
                    }
                }
                match self.tray.action.swap(0, Ordering::SeqCst) {
                    1 => return self.show_window(),
                    2 => return self.update(Message::Quit),
                    _ => {}
                }
                if let Some(task) = self.pet_tick() {
                    return task;
                }
                if !self.polling && !self.quitting {
                    self.polling = true;
                    let engine = self.engine.clone();
                    return Task::perform(
                        async move { engine.snapshot().await.map_err(|e| e.0) },
                        Message::Snapshot,
                    );
                }
            }
            Message::Snapshot(result) => {
                self.polling = false;
                match result {
                    Ok(snapshot) => {
                        // Keep a locally changed filter until the saved copy catches up.
                        let local_filter = self.snapshot.settings.project_filter;
                        self.snapshot = snapshot;
                        if !std::mem::replace(&mut self.filter_restored, true) {
                            if let Some(id) = self.snapshot.settings.project_filter
                                && self.snapshot.projects.iter().any(|p| p.id == id)
                            {
                                self.project = Some(id);
                                self.show_all = false;
                            }
                        } else {
                            self.snapshot.settings.project_filter = local_filter;
                        }
                        if std::mem::take(&mut self.select_newest_project)
                            && let Some(p) = self.snapshot.projects.last()
                        {
                            self.project = Some(p.id);
                        }
                        if self.project.is_none() {
                            self.project = self.snapshot.projects.first().map(|p| p.id);
                        }
                        if self.ticks >= self.flash_until {
                            self.status = format!(
                                "Local workspace  ·  {} active runs  ·  Ctrl+K find issues  ·  Ctrl+1-9 pages",
                                self.snapshot
                                    .runs
                                    .iter()
                                    .filter(|r| !r.state.terminal())
                                    .count()
                            );
                        }
                    }
                    Err(e) => self.error = e,
                }
                if let Some(id) = self.run
                    && !self.event_polling
                    && self.following
                {
                    self.event_polling = true;
                    self.event_generation += 1;
                    let generation = self.event_generation;
                    let engine = self.engine.clone();
                    return Task::perform(
                        async move { engine.events(id, None).await.map_err(|e| e.0) },
                        move |result| Message::Events(id, generation, result),
                    );
                }
            }
            Message::Applied(result) => {
                self.busy = false;
                match result {
                    Ok(()) => {
                        self.status = "Saved locally".into();
                        self.flash_until = self.ticks + 4;
                        if std::mem::take(&mut self.creating_schedule) {
                            self.form.schedule_title.clear();
                            self.form.schedule_body = text_editor::Content::new();
                        }
                        if std::mem::take(&mut self.creating_issue) {
                            self.form.title.clear();
                            self.form.body = text_editor::Content::new();
                            self.form.labels.clear();
                            self.form.due.clear();
                            self.form.remind = None;
                            self.cal_open = false;
                            self.close_modal();
                        }
                        if std::mem::take(&mut self.adding_label) {
                            self.form.new_label.clear();
                        }
                        if std::mem::take(&mut self.adding_resource) {
                            self.form.resource_title.clear();
                            self.form.resource_location.clear();
                        }
                        if std::mem::take(&mut self.creating_project) {
                            self.form.name.clear();
                            self.form.color.clear();
                            self.form.body = text_editor::Content::new();
                            self.select_newest_project = self.editing_project.take().is_none();
                            if self.modal_kind == ModalKind::Project {
                                self.close_modal();
                            }
                        }
                        let engine = self.engine.clone();
                        self.polling = true;
                        let snapshot = Task::perform(
                            async move { engine.snapshot().await.map_err(|e| e.0) },
                            Message::Snapshot,
                        );
                        return Task::batch([snapshot, self.next_file()]);
                    }
                    Err(e) => {
                        let lost = std::mem::take(&mut self.files).len();
                        self.creating_issue = false;
                        self.creating_schedule = false;
                        self.adding_label = false;
                        self.creating_project = false;
                        self.adding_resource = false;
                        self.error = if lost > 0 {
                            format!("{e} ({lost} queued file(s) were not attached)")
                        } else {
                            e
                        };
                        // Reload so an optimistic change (a dropped card) cannot linger after a failed save.
                        let engine = self.engine.clone();
                        self.polling = true;
                        return Task::perform(
                            async move { engine.snapshot().await.map_err(|e| e.0) },
                            Message::Snapshot,
                        );
                    }
                }
            }
            Message::Page(page) => {
                self.close_modal();
                // A shortcut can change the menu under a stationary pointer, so no on_exit fires.
                self.hover.clear();
                self.confirm = None;
                self.page = page;
                self.error.clear();
                match page {
                    Page::Workflows => return self.workflows_opened(),
                    Page::Documents => return self.docs_opened(),
                    Page::BoardSync => return self.boards_opened(),
                    Page::Runs => return self.open_latest_run(),
                    Page::Agents => {
                        let _ = self.update(Message::NewAgent);
                        return Task::batch([
                            self.detect_services(),
                            Task::perform(manage::list_mcp(), Message::McpLoaded),
                        ]);
                    }
                    Page::Mcp | Page::Plugins => return self.load_manage(),
                    Page::Settings if self.settings_tab == SettingsTab::Services => {
                        return Task::batch([
                            self.detect_services(),
                            self.boards_opened(),
                            self.docs_check(),
                        ]);
                    }
                    Page::Skills => {
                        let _ = self.update(Message::NewSkill);
                        if self.catalog.is_empty() {
                            return self.detect_services();
                        }
                    }
                    Page::Issues | Page::Board => {
                        if let Some(id) = self.issue {
                            let _ = self.update(Message::SelectIssue(id));
                        } else {
                            self.form.title.clear();
                            self.form.body = text_editor::Content::new();
                        }
                    }
                    Page::Projects => {
                        self.form.name.clear();
                        self.form.color.clear();
                        self.form.body = text_editor::Content::new();
                    }
                    _ => {}
                }
            }
            Message::Project(choice) => {
                // The nil id is the "All projects" entry of the filter.
                // On the Projects page a click only selects; elsewhere it sets the filter.
                let mut save = Task::none();
                if self.page != Page::Projects {
                    self.show_all = choice.id.is_nil();
                    let filter = (!self.show_all).then_some(choice.id);
                    if self.snapshot.settings.project_filter != filter {
                        self.snapshot.settings.project_filter = filter;
                        let engine = self.engine.clone();
                        let settings = self.snapshot.settings.clone();
                        // Silent: a remembered preference should not flash "Saved locally".
                        save = Task::perform(
                            async move { engine.execute(Command::SaveSettings(settings)).await },
                            |_| Message::Tick,
                        )
                        .discard();
                    }
                }
                if !choice.id.is_nil() {
                    self.project = Some(choice.id);
                }
                self.issue = None;
                self.run = None;
                return save;
            }
            Message::SelectIssue(id) => {
                if id.is_nil() {
                    self.issue = None;
                    self.form.title.clear();
                    self.form.body = text_editor::Content::new();
                    // A new task must not inherit these from the last one opened.
                    self.form.labels.clear();
                    self.form.due.clear();
                    self.form.remind = None;
                    self.form.picker = None;
                    self.cal_open = false;
                    return Task::none();
                }
                if let Some(issue) = self.snapshot.issues.iter().find(|i| i.id == id) {
                    self.issue = Some(id);
                    self.form.title = issue.title.clone();
                    self.form.body = text_editor::Content::with_text(&issue.description);
                    self.form.labels = issue.labels.clone();
                    self.form.note.clear();
                    self.form.subtask.clear();
                    self.cal_open = false;
                    self.form.picker = None;
                    self.form.due = issue.due_at.map(|d| d.to_rfc3339()).unwrap_or_default();
                    self.assigned_agent = issue
                        .agent_id
                        .or_else(|| self.snapshot.agents.first().map(|a| a.id));
                    let next_run = self
                        .snapshot
                        .runs
                        .iter()
                        .rev()
                        .find(|r| r.issue_id == id)
                        .map(|r| r.id);
                    if self.run != next_run {
                        self.diff = vec![];
                        self.diff_file = 0;
                        self.diff_generation += 1;
                    }
                    self.run = next_run;
                    self.events.clear();
                    self.following = true;
                    self.rebuild_transcript();
                }
            }
            Message::ShowWorkflowRun => {
                self.wf.history = None;
                self.show_workflow = self.wf.run.is_some() || self.wf.starting;
                self.terminal_run = None;
                self.page = Page::Runs;
            }
            Message::SelectRun(id) => {
                self.wf.history = None;
                self.show_workflow = false;
                self.diff = vec![];
                self.diff_file = 0;
                self.run = Some(id);
                self.terminal_run = self.sessions.get(id).map(|_| id);
                if let Some(run) = self.snapshot.runs.iter().find(|r| r.id == id) {
                    self.issue = Some(run.issue_id);
                }
                self.close_modal();
                self.page = Page::Runs;
                self.events.clear();
                self.following = true;
                self.rebuild_transcript();
                return self.update(Message::LatestEvents);
            }
            Message::Field(field, value) => match field {
                "name" => self.form.name = value,
                "title" => self.form.title = value,
                "label_new" => self.form.new_label = value,
                "note" => self.form.note = value,
                "subtask" => self.form.subtask = value,
                "source" => self.form.source = value,
                "executable" => self.form.executable = value,
                "args" => self.form.args = value,
                "model" => self.form.model = value,
                "skill_filter" => self.form.skill_filter = value,
                "skills_search" => self.form.skills_search = value,
                "schedule_title" => self.form.schedule_title = value,
                "interval_count" => {
                    self.form.interval_count = value;
                    self.sync_interval();
                }
                "backup" => self.form.backup = value,
                "mcp_name" => self.form.mcp_name = value,
                "mcp_target" => self.form.mcp_target = value,
                "plugin_id" => self.form.plugin_id = value,
                "res_title" => self.form.resource_title = value,
                "res_location" => self.form.resource_location = value,
                "search" => self.search = value,
                "prompt" => self.prompt = value,
                _ => {}
            },
            Message::Body(action) => self.form.body.perform(action),
            Message::Transcript(action) => {
                if !action.is_edit() {
                    self.transcript.perform(action)
                }
            }
            Message::DiffFile(index) => self.diff_file = index,
            Message::IntervalUnit(unit) => {
                self.form.interval_unit = unit;
                self.sync_interval();
            }
            Message::IntervalPreset(count, unit) => {
                self.form.interval_count = count.to_string();
                self.form.interval_unit = unit;
                self.sync_interval();
            }
            Message::Provider(provider) => {
                if provider != self.provider {
                    // A model or skill of the old provider means nothing to the new one.
                    self.form.model.clear();
                    self.form.service_skills.clear();
                    self.form.mcp_servers.clear();
                    self.form.lean_context = false;
                }
                self.provider = provider;
                self.form.executable = self.executable_for(provider);
            }
            Message::Detected(found) => {
                if std::mem::take(&mut self.rechecking) {
                    let n = found
                        .iter()
                        .filter(|s| s.connection != Connection::NotInstalled)
                        .count();
                    self.status = format!("Rechecked: {n} of {} found", found.len());
                }
                // Keep a finished test result when a plain re-detection arrives.
                self.services = found
                    .into_iter()
                    .map(|new| match self.service(new.provider) {
                        Some(old)
                            if matches!(
                                old.connection,
                                Connection::Connected | Connection::Failed(_)
                            ) && new.connection == Connection::Detected
                                && old.path == new.path =>
                        {
                            ServiceStatus {
                                connection: old.connection.clone(),
                                ..new
                            }
                        }
                        _ => new,
                    })
                    .collect();
                self.persist_services();
            }
            Message::PathEdit(key, value) => {
                self.path_drafts.insert(key, value);
            }
            Message::PathSave(key) => {
                let value = self.path_drafts.get(&key).cloned().unwrap_or_default();
                self.prefs.set_path(&key, &value);
                if let Err(e) = self.prefs.save(self.engine.root()) {
                    self.error = e;
                }
                // The old results belonged to the old path.
                self.services.clear();
                self.hosts.clear();
                self.rechecking = true;
                return self.detect_services();
            }
            Message::TestService(provider) => {
                if self.testing.is_none() {
                    self.testing = Some(provider);
                    let root = self.engine.root().to_path_buf();
                    let custom = self.custom_path(provider.executable());
                    return Task::perform(
                        async move { connect::test(&root, provider, custom.as_deref()).await },
                        Message::ServiceTested,
                    );
                }
            }
            Message::ServiceTested(status) => {
                self.testing = None;
                self.services.retain(|s| s.provider != status.provider);
                self.services.push(status);
                self.services.sort_by_key(|s| s.provider != Provider::Codex);
                self.persist_services();
            }
            Message::AgentChoice(choice) => self.assigned_agent = Some(choice.id),
            Message::ToggleServiceSkill(name, enabled) => {
                self.form.service_skills.retain(|n| *n != name);
                if enabled {
                    self.form.service_skills.push(name);
                }
            }
            Message::LeanContext(on) => self.form.lean_context = on,
            Message::AvatarCharacter(character) => {
                self.form.avatar.character = character.into();
                if self.form.avatar.color.is_empty() {
                    self.form.avatar.color = PROJECT_COLORS[0].into();
                }
            }
            Message::AvatarColor(color) => self.form.avatar.color = color,
            Message::ToggleMcpServer(name, enabled) => {
                self.form.mcp_servers.retain(|n| *n != name);
                if enabled {
                    self.form.mcp_servers.push(name);
                }
            }
            Message::PromptPreview(on) => {
                self.prompt_preview = on;
                self.prompt_parsed = if on {
                    markdown::parse(&self.form.agent_prompt.text()).collect()
                } else {
                    vec![]
                };
            }
            Message::AgentPrompt(action) => self.form.agent_prompt.perform(action),
            Message::Model(id) => self.form.model = id,
            Message::CatalogLoaded(found) => self.catalog = found,
            Message::ToggleSkill(id, enabled) => {
                self.form.skill_ids.retain(|i| *i != id);
                if enabled {
                    self.form.skill_ids.push(id);
                }
            }
            Message::CreateProject => {
                self.creating_project = true;
                if let Some(project_id) = self.editing_project {
                    return self.apply(Command::UpdateProject {
                        project_id,
                        name: self.form.name.clone(),
                        description: self.form.body.text(),
                    });
                }
                return self.apply(Command::CreateProject {
                    name: self.form.name.clone(),
                    description: self.form.body.text(),
                    color: self.form.color.clone(),
                });
            }
            Message::NewColor(color) => self.form.color = color,
            // Picks the project for a new issue without touching the board filter.
            Message::OpenIssue(id) => {
                let task = self.update(Message::SelectIssue(id));
                self.open_modal(ModalKind::Issue);
                return task;
            }
            Message::CloseModal => self.close_modal(),
            // Two sources (display frames and a timer) arrive in no fixed order; never go back.
            Message::Frame(now) => self.now = self.now.max(now),
            Message::InboxTab(tab) => self.inbox_tab = tab,
            Message::Workflow(msg) => return self.workflow_update(msg),
            Message::Session(msg) => return self.session_update(msg),
            Message::OpenTerminal => return self.open_terminal(),
            Message::Boards(msg) => return self.boards_update(msg),
            Message::SettingsTab(tab) => {
                self.settings_tab = tab;
                if tab == SettingsTab::Services {
                    return Task::batch([
                        self.detect_services(),
                        self.boards_opened(),
                        self.docs_check(),
                    ]);
                }
            }
            Message::Hover(key, on) => {
                self.now = Instant::now();
                self.hover
                    .entry(key)
                    .or_insert_with(|| {
                        Animation::new(false)
                            .duration(Duration::from_millis(140))
                            .easing(Easing::EaseOutCubic)
                    })
                    .go_mut(on, self.now);
            }
            Message::McpLoaded(list) => {
                self.mcp = list;
                self.manage_loaded.0 = true;
            }
            Message::ConnectorsLoaded(list) => self.connectors = Some(list),
            Message::UsageLoaded(usage) => self.usage = usage,
            Message::PluginsLoaded(list) => {
                self.plugins = list;
                self.manage_loaded.1 = true;
            }
            Message::McpProvider(provider) => self.mcp_provider = provider,
            Message::McpFilter(filter) => self.mcp_filter = filter,
            Message::OpenProjectModal => {
                self.error.clear();
                // What an abandoned edit left in the form is not a new project's draft.
                if self.editing_project.take().is_some() {
                    self.form.name.clear();
                    self.form.body = text_editor::Content::new();
                }
                self.open_modal(ModalKind::Project);
            }
            Message::EditProject(id) => {
                if let Some(project) = self.snapshot.projects.iter().find(|p| p.id == id) {
                    self.form.name = project.name.clone();
                    self.form.body = text_editor::Content::with_text(&project.description);
                    self.editing_project = Some(id);
                    self.error.clear();
                    self.open_modal(ModalKind::Project);
                }
            }
            Message::OpenMcpModal => {
                self.error.clear();
                self.open_modal(ModalKind::Mcp);
            }
            Message::Confirm(key) => self.confirm = Some(key),
            Message::Recheck => {
                // Clearing shows "Checking…" so the click visibly does something.
                self.services.clear();
                self.hosts.clear();
                self.editor = None;
                self.rechecking = true;
                return Task::batch([self.detect_services(), self.docs_check()]);
            }
            Message::BrowseBackup => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Save backup as")
                            .set_file_name("wise-backup.db")
                            .save_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::BackupPicked,
                );
            }
            Message::BackupPicked(path) => {
                if let Some(path) = path {
                    self.form.backup = path.display().to_string();
                }
            }
            Message::ResourceKind(kind) => self.resource_kind = kind,
            Message::AddResource => {
                let Some(project_id) = self.project else {
                    return Task::none();
                };
                if self.busy {
                    return Task::none();
                }
                self.adding_resource = true;
                return self.apply(Command::AddResource {
                    project_id,
                    title: self.form.resource_title.clone(),
                    kind: self.resource_kind,
                    location: self.form.resource_location.clone(),
                });
            }
            Message::BrowseResource => {
                let document = self.resource_kind == ResourceKind::Document;
                return Task::perform(
                    async move {
                        let dialog = rfd::AsyncFileDialog::new();
                        if document {
                            dialog.set_title("Choose a document").pick_file().await
                        } else {
                            dialog.set_title("Choose a folder").pick_folder().await
                        }
                        .map(|f| f.path().to_path_buf())
                    },
                    Message::ResourcePicked,
                );
            }
            Message::ResourcePicked(path) => {
                if let Some(path) = path {
                    self.form.resource_location = path.display().to_string();
                }
            }
            Message::CheckEditor => {
                self.editor = None;
                return self.detect_editor();
            }
            Message::EditorDetected(found) => self.editor = Some(found),
            Message::HostsDetected(found) => {
                // Keep a finished test result when a plain re-detection arrives.
                self.hosts = found
                    .into_iter()
                    .map(|new| match self.hosts.iter().find(|h| h.host == new.host) {
                        Some(old)
                            if matches!(
                                old.connection,
                                Connection::Connected | Connection::Failed(_)
                            ) && new.connection == Connection::Detected
                                && old.path == new.path =>
                        {
                            HostStatus {
                                connection: old.connection.clone(),
                                ..new
                            }
                        }
                        _ => new,
                    })
                    .collect();
                self.persist_services();
            }
            Message::TestHost(host) => {
                if self.testing_host.is_none() {
                    self.testing_host = Some(host);
                    let custom = self.custom_path(host.executable());
                    return Task::perform(
                        async move { hosting::test(host, custom.as_deref()).await },
                        Message::HostTested,
                    );
                }
            }
            Message::HostTested(status) => {
                self.testing_host = None;
                self.hosts.retain(|h| h.host != status.host);
                self.hosts.push(status);
                self.hosts.sort_by_key(|h| h.host != Host::GitHub);
                self.persist_services();
            }
            Message::AddMcp => {
                let (provider, name, target) = (
                    self.mcp_provider,
                    self.form.mcp_name.trim().to_owned(),
                    self.form.mcp_target.clone(),
                );
                self.managing = true;
                return Task::perform(
                    async move { manage::add_mcp(provider, &name, &target).await },
                    |r| Message::ManageDone(r, true),
                );
            }
            Message::RemoveMcp(provider, name) => {
                self.managing = true;
                return Task::perform(
                    async move { manage::remove_mcp(provider, &name).await },
                    |r| Message::ManageDone(r, false),
                );
            }
            Message::PluginDo(action, id) => {
                self.managing = true;
                let clear = action == PluginAction::Install;
                return Task::perform(
                    async move { manage::plugin_action(action, &id).await },
                    move |r| Message::ManageDone(r, clear),
                );
            }
            Message::ManageDone(result, clear) => {
                self.managing = false;
                self.confirm = None;
                match result {
                    Ok(_) => {
                        self.error.clear();
                        self.status = "Done".into();
                        if clear {
                            self.form.mcp_name.clear();
                            self.form.mcp_target.clear();
                            self.form.plugin_id.clear();
                            // Closed only now that the add worked; a failure stays in the form.
                            if self.modal_kind == ModalKind::Mcp {
                                self.close_modal();
                            }
                        }
                        return self.load_manage();
                    }
                    Err(e) => self.error = e,
                }
            }
            Message::Noop => {}
            Message::CursorMoved(point) => {
                self.cursor = Some(point);
                let origin = *self.drag_origin.get_or_insert(point);
                if point.distance(origin) > DRAG_THRESHOLD {
                    self.drag_moved = true;
                }
            }
            Message::IssueProject(choice) => self.project = Some(choice.id),
            Message::DragStart(id) => {
                self.drag = Some(id);
                self.cursor = None;
                self.drag_origin = None;
                self.drag_moved = false;
                self.drop_before = None;
                self.drop_end = false;
                self.drop_lane = self
                    .snapshot
                    .issues
                    .iter()
                    .find(|i| i.id == id)
                    .map(|i| i.status);
            }
            Message::LaneEnter(status) => self.drop_lane = Some(status),
            // Only clear if still the current lane: enter/exit arrive in tree order.
            Message::LaneExit(status) => {
                if self.drop_lane == Some(status) {
                    self.drop_lane = None;
                    self.drop_before = None;
                    self.drop_end = false;
                }
            }
            Message::CardEnter(id) => {
                self.drop_before = Some(id);
                self.drop_end = false;
            }
            Message::EndEnter => {
                self.drop_before = None;
                self.drop_end = true;
            }
            Message::DragEnd => {
                let Some(id) = self.drag.take() else {
                    return Task::none();
                };
                let target = self.drop_lane;
                let moved = std::mem::take(&mut self.drag_moved);
                self.cursor = None;
                self.drag_origin = None;
                let slot = target.and_then(|lane| self.drop_target(id, lane));
                self.drop_before = None;
                self.drop_end = false;
                if let Some(issue) = self.snapshot.issues.iter().find(|i| i.id == id) {
                    match target {
                        // Another lane: land where the slot was, or last when the pointer
                        // was not over a card.
                        Some(status) if status != issue.status => {
                            return self.move_issue(id, status, slot.flatten());
                        }
                        // Pressed and released without dragging: a plain click opens the issue.
                        Some(_) if !moved => return self.update(Message::OpenIssue(id)),
                        // Same lane: only an explicit card or end-of-lane target reorders.
                        Some(status) => {
                            if let Some(before) = slot {
                                return self.move_issue(id, status, before);
                            }
                        }
                        None => {}
                    }
                }
            }
            Message::NewIssue => {
                let _ = self.update(Message::SelectIssue(Uuid::nil()));
                self.open_modal(ModalKind::Issue);
            }
            Message::AddSubtask => {
                let title = self.form.subtask.trim().to_owned();
                let Some(parent_id) = self.issue.filter(|_| !title.is_empty() && !self.busy) else {
                    return Task::none();
                };
                self.form.subtask.clear();
                return self.apply(Command::CreateSubtask {
                    parent_id,
                    title,
                    description: String::new(),
                });
            }
            Message::CreateIssue => {
                if self.unset_reminder() {
                    return Task::none();
                }
                if let Some(project_id) = self.project {
                    self.creating_issue = true;
                    return self.apply(Command::CreateIssue {
                        project_id,
                        title: self.form.title.clone(),
                        description: self.form.body.text(),
                        due_at: self.due_value(),
                        remind_at: self.form.remind,
                        labels: self.form.labels.clone(),
                    });
                } else {
                    self.error = "Create a project first".into();
                }
            }
            Message::SetReminder(at) => {
                // `apply` drops a command while busy; keep what was typed.
                if self.issue.is_some() && self.busy {
                    return Task::none();
                }
                self.form.picker = None;
                match self.issue {
                    Some(issue_id) => return self.apply(Command::SetReminder { issue_id, at }),
                    None => self.form.remind = at,
                }
            }
            Message::RemindPicker(pick) => self.form.picker = pick,
            Message::SaveIssue => {
                if self.unset_reminder() {
                    return Task::none();
                }
                if let Some(mut issue) = self.current_issue().cloned() {
                    issue.title = self.form.title.clone();
                    issue.description = self.form.body.text();
                    issue.labels = self.form.labels.clone();
                    issue.agent_id = self.assigned_agent;
                    issue.due_at = self.due_value();
                    return self.apply(Command::SaveIssue(issue));
                }
            }
            Message::Advance(id) => {
                if let Some(issue) = self.snapshot.issues.iter().find(|i| i.id == id) {
                    return self.move_issue(id, issue.status.next(), None);
                }
            }
            Message::RunHow(how) => self.run_how = how,
            Message::ToggleSource(id) => {
                let Some(issue) = self.current_issue().cloned() else {
                    return Task::none();
                };
                let (main, extras) = self.issue_places(&issue);
                let mut chosen: Vec<Uuid> = main.into_iter().chain(extras).collect();
                if id.is_nil() {
                    // No folder is exclusive: it means the private scratch space.
                    chosen = vec![Uuid::nil()];
                } else if let Some(at) = chosen.iter().position(|c| *c == id) {
                    chosen.remove(at);
                } else {
                    chosen.push(id);
                }
                if chosen.is_empty() {
                    chosen = vec![Uuid::nil()];
                }
                let mut updated = issue;
                updated.resource_ids = chosen;
                return self.apply(Command::SaveIssue(updated));
            }
            Message::RunWorkflow(choice) => self.run_workflow = Some(choice.id),
            Message::StartWorkflow => {
                let issue = self.current_issue().cloned();
                let flow = self
                    .run_workflow
                    .and_then(|id| self.snapshot.workflows.iter().find(|w| w.id == id))
                    .cloned();
                let (Some(issue), Some(flow)) = (issue, flow) else {
                    self.error = "Choose a workflow first".into();
                    return Task::none();
                };
                if self.wf.run.is_some() || self.wf.starting {
                    self.error = "A workflow is already running. Finish or stop it on the Workflows page first.".into();
                    return Task::none();
                }
                if self.wf.dirty {
                    self.error =
                        "Save or revert your workflow changes first (Auto → Workflows).".into();
                    return Task::none();
                }
                self.wf.open(flow);
                self.wf.task = format!(
                    "{}\n\n{}\n\n{}",
                    issue.title, issue.description, self.prompt
                )
                .trim()
                .to_owned();
                self.wf.issue = Some(issue.id);
                self.close_modal();
                self.page = Page::Workflows;
                return self.workflow_update(workflows::Msg::Start);
            }
            Message::OpenEditor(folder) => {
                if let Err(error) = workflows::open_in_editor(&folder, None, self.prefs.path("code")) {
                    self.error = error;
                }
            }
            Message::Start => {
                if let (Some(issue_id), Some(agent_id)) = (self.issue, self.assigned_agent) {
                    let issue = self.current_issue().cloned();
                    let project = issue.as_ref().map(|i| i.project_id).unwrap_or_default();
                    // A background run works in the main folder only; the others need the
                    // terminal run or a workflow.
                    let resource_id = issue
                        .as_ref()
                        .map_or_else(|| self.default_place(project), |i| self.issue_places(i).0);
                    if let Some(message) = self.folder_conflict(project, resource_id) {
                        self.error = message;
                        return Task::none();
                    }
                    return self.apply(Command::StartRun {
                        issue_id,
                        agent_id,
                        prompt: self.prompt.clone(),
                        resource_id,
                    });
                } else {
                    self.error = "Select an issue and agent first".into();
                }
            }
            Message::SelectAgent(id) => {
                if let Some(a) = self.snapshot.agents.iter().find(|a| a.id == id) {
                    self.agent = Some(id);
                    self.provider = a.provider;
                    self.form.name = a.name.clone();
                    self.form.executable = a.executable.clone();
                    self.form.args = serde_json::to_string(&a.arguments).unwrap_or_default();
                    self.form.model = a.model.clone();
                    self.form.agent_prompt = text_editor::Content::with_text(&a.prompt);
                    self.prompt_preview = false;
                    self.prompt_parsed.clear();
                    self.form.service_skills = a.service_skills.clone();
                    self.form.mcp_servers = a.mcp_servers.clone();
                    self.form.lean_context = a.lean_context;
                    self.form.avatar = a.avatar.clone();
                    self.form.skill_ids = a.skill_ids.clone();
                }
            }
            Message::DeleteAgent(id) => {
                self.confirm = None;
                let task = self.apply(Command::DeleteAgent(id));
                let _ = self.update(Message::NewAgent);
                return task;
            }
            Message::NewAgent => {
                self.agent = None;
                self.form.name.clear();
                self.form.executable = self.executable_for(self.provider);
                self.form.args = "[]".into();
                self.form.lean_context = false;
                self.form.avatar = Default::default();
                self.form.model.clear();
                self.form.agent_prompt = text_editor::Content::new();
                self.prompt_preview = false;
                self.prompt_parsed.clear();
                self.form.service_skills.clear();
                self.form.mcp_servers.clear();
                self.form.skill_ids.clear();
            }
            Message::SaveAgent => {
                let arguments = match serde_json::from_str::<Vec<String>>(&self.form.args) {
                    Ok(args) => args,
                    Err(_) => {
                        self.error = "Arguments must be a JSON string array".into();
                        return Task::none();
                    }
                };
                return self.apply(Command::SaveAgent(Agent {
                    id: self.agent.unwrap_or_else(Uuid::new_v4),
                    name: self.form.name.clone(),
                    provider: self.provider,
                    // A known service names its own program; only other CLIs are typed.
                    executable: match self.provider {
                        Provider::Codex | Provider::Claude => self.executable_for(self.provider),
                        _ => self.form.executable.clone(),
                    },
                    arguments,
                    model: self.form.model.clone(),
                    prompt: self.form.agent_prompt.text().trim().to_owned(),
                    service_skills: self.form.service_skills.clone(),
                    mcp_servers: self.form.mcp_servers.clone(),
                    lean_context: self.form.lean_context && self.provider == Provider::Claude,
                    avatar: self.form.avatar.clone(),
                    skill_ids: self.form.skill_ids.clone(),
                }));
            }
            Message::SkillScopeChoice(scope) => self.skill_scope = scope,
            Message::ViewServiceSkill(provider, name) => {
                self.viewing_skill = Some((provider, name));
                self.skill = None;
                self.skill_preview = false;
                self.skill_parsed.clear();
            }
            Message::SkillPreview(on) => {
                self.skill_preview = on;
                self.skill_parsed = if on {
                    markdown::parse(&self.form.body.text()).collect()
                } else {
                    vec![]
                };
            }
            Message::ImportSkill => {
                return Task::perform(
                    async {
                        let file = rfd::AsyncFileDialog::new()
                            .set_title("Import a Markdown skill")
                            .add_filter("Markdown", &["md", "markdown"])
                            .pick_file()
                            .await?;
                        let path = file.path().to_path_buf();
                        Some(
                            tokio::task::spawn_blocking(move || read_skill_file(&path))
                                .await
                                .unwrap_or_else(|e| Err(e.to_string())),
                        )
                    },
                    Message::SkillImported,
                );
            }
            Message::SkillImported(result) => match result {
                Some(Ok((name, body))) => {
                    self.error.clear();
                    self.skill = None;
                    self.viewing_skill = None;
                    self.skill_preview = false;
                    self.skill_parsed.clear();
                    self.form.name = name;
                    self.form.body = text_editor::Content::with_text(&body);
                    self.status = "Imported. Review it, then Save skill.".into();
                }
                Some(Err(e)) => self.error = e,
                None => {}
            },
            Message::SelectSkill(id) => {
                if let Some(s) = self.snapshot.skills.iter().find(|s| s.id == id) {
                    self.viewing_skill = None;
                    self.skill_preview = false;
                    self.skill_parsed.clear();
                    self.skill = Some(id);
                    self.form.name = s.name.clone();
                    self.form.body = text_editor::Content::with_text(&s.instructions);
                }
            }
            Message::NewSkill => {
                self.skill = None;
                self.viewing_skill = None;
                self.skill_preview = false;
                self.skill_parsed.clear();
                self.form.name.clear();
                self.form.body = text_editor::Content::new();
            }
            Message::SaveSkill => {
                return self.apply(Command::SaveSkill(Skill {
                    id: self.skill.unwrap_or_else(Uuid::new_v4),
                    name: self.form.name.clone(),
                    instructions: self.form.body.text(),
                }));
            }
            Message::AddComment => {
                if let Some(issue_id) = self.issue {
                    let text = std::mem::take(&mut self.form.note);
                    return self.apply(Command::Comment { issue_id, text });
                }
            }
            Message::AttachBrowse => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Attach files")
                            .pick_files()
                            .await
                            .map(|files| files.iter().map(|f| f.path().to_path_buf()).collect())
                            .unwrap_or_default()
                    },
                    Message::AttachPicked,
                );
            }
            Message::AttachPicked(paths) => {
                if let Some(issue_id) = self.issue {
                    for path in paths {
                        self.queue_file(issue_id, path);
                    }
                    return self.next_file();
                }
            }
            Message::FileDropped(path) => {
                self.drop_hover = false;
                if self.modal_open
                    && self.modal_kind == ModalKind::Issue
                    && let Some(issue_id) = self.issue
                {
                    self.queue_file(issue_id, path);
                    return self.next_file();
                }
            }
            Message::ToggleLabel(label) => {
                match self.form.labels.iter().position(|l| *l == label) {
                    Some(i) => {
                        self.form.labels.remove(i);
                    }
                    None => self.form.labels.push(label),
                }
            }
            Message::AddLabel => {
                let mut settings = self.snapshot.settings.clone();
                settings.labels.push(self.form.new_label.clone());
                self.adding_label = true;
                return self.apply(Command::SaveSettings(settings));
            }
            Message::RemoveLabel(label) => {
                let mut settings = self.snapshot.settings.clone();
                settings.labels.retain(|l| *l != label);
                return self.apply(Command::SaveSettings(settings));
            }
            Message::OpenBoardSettings => {
                self.close_modal();
                self.settings_tab = SettingsTab::Board;
                return self.update(Message::Page(Page::Settings));
            }
            Message::CalToggle => {
                self.cal_open = !self.cal_open;
                if self.cal_open {
                    let day = self.due_day().unwrap_or_else(|| Utc::now().date_naive());
                    self.cal_month = first_of_month(day);
                }
            }
            Message::CalMonth(delta) => self.cal_month = shift_month(self.cal_month, delta),
            Message::CalPick(day) => {
                self.form.due = end_of_day(day).to_rfc3339();
                self.cal_open = false;
            }
            Message::CalClear => {
                self.form.due.clear();
                self.cal_open = false;
            }
            Message::Schedule => {
                let (Some(project_id), Some(agent_id)) = (self.project, self.assigned_agent) else {
                    self.error = "Choose a project and an agent".into();
                    return Task::none();
                };
                match self.form.interval.parse::<u32>() {
                    Ok(interval_minutes) if interval_minutes > 0 => {
                        self.creating_schedule = !self.busy;
                        return self.apply(Command::CreateSchedule {
                            project_id,
                            title: self.form.schedule_title.clone(),
                            description: self.form.schedule_body.text(),
                            agent_id,
                            interval_minutes,
                        });
                    }
                    _ => {
                        self.error = "Enter how often it repeats, as a whole number above zero".into()
                    }
                }
            }
            Message::ScheduleBody(action) => self.form.schedule_body.perform(action),
            Message::ToggleSchedule(id) => {
                if let Some(mut s) = self.snapshot.schedules.iter().find(|s| s.id == id).cloned() {
                    s.enabled = !s.enabled;
                    return self.apply(Command::SaveSchedule(s));
                }
            }
            Message::ReadNotices => return self.apply(Command::ReadNotices),
            Message::Execute(command) => return self.apply(command),
            Message::LatestEvents => {
                if let Some(id) = self.run {
                    self.following = true;
                    self.event_polling = true;
                    self.event_generation += 1;
                    let generation = self.event_generation;
                    let engine = self.engine.clone();
                    return Task::perform(
                        async move { engine.events(id, None).await.map_err(|e| e.0) },
                        move |result| Message::Events(id, generation, result),
                    );
                }
            }
            Message::OlderEvents => {
                if let Some(id) = self.run {
                    self.following = false;
                    let before = self.events.first().map(|e| e.sequence);
                    self.event_polling = true;
                    self.event_generation += 1;
                    let generation = self.event_generation;
                    let engine = self.engine.clone();
                    return Task::perform(
                        async move { engine.events(id, before).await.map_err(|e| e.0) },
                        move |result| Message::Events(id, generation, result),
                    );
                }
            }
            Message::Events(id, generation, result) => {
                if self.run != Some(id) || generation != self.event_generation {
                    return Task::none();
                }
                self.event_polling = false;
                match result {
                    Ok(events) => {
                        if !events.is_empty()
                            && self.events.iter().map(|e| e.sequence).collect::<Vec<_>>()
                                != events.iter().map(|e| e.sequence).collect::<Vec<_>>()
                        {
                            self.events = events;
                            self.rebuild_transcript();
                        }
                    }
                    Err(e) => self.error = e,
                }
            }
            Message::Diff => {
                if let Some(id) = self.run {
                    self.diff_generation += 1;
                    let generation = self.diff_generation;
                    let engine = self.engine.clone();
                    return Task::perform(
                        async move { engine.diff(id).await.map_err(|e| e.0) },
                        move |result| Message::DiffLoaded(id, generation, result),
                    );
                }
            }
            Message::DiffLoaded(id, generation, result) => {
                if self.run == Some(id) && generation == self.diff_generation {
                    match result {
                        Ok(diff) => {
                            self.diff = wise_domain::diff::parse(&diff);
                            self.diff_file = 0;
                        }
                        Err(e) => self.error = e,
                    }
                }
            }
            Message::CopyTranscript => return iced::clipboard::write(self.transcript.text()),
            Message::Export => {
                if let Some(id) = self.run {
                    let engine = self.engine.clone();
                    let path = PathBuf::from(self.form.source.trim());
                    return Task::perform(
                        async move {
                            engine
                                .export(id, path.clone())
                                .await
                                .map(|_| path)
                                .map_err(|e| e.0)
                        },
                        Message::Exported,
                    );
                }
            }
            Message::BrowseExport => {
                let name = self.run.map_or("wise-run.txt".into(), |id| {
                    format!("wise-run-{}.txt", &id.to_string()[..8])
                });
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title("Export transcript as")
                            .set_file_name(name)
                            .save_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    Message::ExportPicked,
                );
            }
            Message::ExportPicked(path) => {
                if let Some(path) = path {
                    self.form.source = path.display().to_string();
                }
            }
            Message::Exported(result) => match result {
                Ok(path) => {
                    self.error.clear();
                    self.status = format!("Exported to {}", path.display());
                    self.flash_until = self.ticks + 6;
                }
                Err(e) => self.error = e,
            },
            Message::ReopenChat(run_id) => {
                if self.busy {
                    return Task::none();
                }
                self.busy = true;
                let engine = self.engine.clone();
                return Task::perform(
                    async move {
                        engine
                            .reopen_terminal(run_id)
                            .await
                            .map(|launch| (run_id, launch))
                            .map_err(|e| e.0)
                    },
                    |r| Message::Session(sessions::Msg::Started(r)),
                );
            }
            Message::Markdown(enabled) => {
                self.markdown = enabled;
                self.rebuild_transcript();
            }
            Message::Docs(msg) => return self.docs_update(msg),
            Message::Link(url) => {
                self.status = format!("Link: {url} — copy from transcript to open externally")
            }
            Message::Appearance(color_theme, dark_mode) => {
                let mut settings = self.snapshot.settings.clone();
                settings.color_theme = color_theme;
                settings.dark_mode = dark_mode;
                return self.apply(Command::SaveSettings(settings));
            }
            Message::Notifications(enabled) => {
                let mut settings = self.snapshot.settings.clone();
                settings.notifications = enabled;
                return self.apply(Command::SaveSettings(settings));
            }
            Message::Pet(enabled) => {
                let mut settings = self.snapshot.settings.clone();
                settings.pet = enabled;
                return self.apply(Command::SaveSettings(settings));
            }
            Message::PetStays(enabled) => {
                let mut settings = self.snapshot.settings.clone();
                settings.pet_stays = enabled;
                return self.apply(Command::SaveSettings(settings));
            }
            Message::PetHome => self.pet_home(),
            Message::Backup => {
                return self.apply(Command::Backup(PathBuf::from(&self.form.backup)));
            }
            Message::Quit => {
                if !self.quitting {
                    self.quitting = true;
                    self.status = "Stopping owned runs…".into();
                    let engine = self.engine.clone();
                    // Close the workflow's terminals (their processes get a hangup) and record it.
                    let interrupted = self.wf.interrupt_for_quit();
                    self.terminal_run = None;
                    self.sessions.close_all();
                    return Task::perform(
                        async move {
                            if let Some(run) = interrupted {
                                engine
                                    .execute(Command::SaveWorkflowRun(run))
                                    .await
                                    .map_err(|e| e.0)?;
                            }
                            engine.shutdown().await.map_err(|e| e.0)
                        },
                        Message::QuitDone,
                    );
                }
            }
            Message::QuitDone(result) => match result {
                Ok(()) => {
                    self.pet.host.stop();
                    return iced::exit();
                }
                Err(e) => {
                    self.error = e;
                    self.quitting = false;
                }
            },
            Message::Window(id, window::Event::CloseRequested) => {
                self.window = Some(id);
                if !self.has_background_work() {
                    // Nothing to keep alive: the X button simply quits.
                    return self.update(Message::Quit);
                }
                if self.tray.ready.load(Ordering::SeqCst) {
                    return window::set_mode(id, window::Mode::Hidden);
                }
                self.error = "Runs or schedules are active and the system tray is unavailable, so Wise stays open. Use Quit to stop them and exit.".into();
            }
            Message::Window(id, window::Event::FileDropped(path)) => {
                self.window = Some(id);
                return self.update(Message::FileDropped(path));
            }
            Message::Window(id, window::Event::FileHovered(_)) => {
                self.window = Some(id);
                self.drop_hover =
                    self.modal_open && self.modal_kind == ModalKind::Issue && self.issue.is_some();
            }
            Message::Window(id, window::Event::FilesHoveredLeft) => {
                self.window = Some(id);
                self.drop_hover = false;
            }
            Message::Window(id, window::Event::Resized(size)) => {
                self.window = Some(id);
                self.win_width = size.width;
            }
            Message::Window(id, _) => self.window = Some(id),
            Message::WindowId(id) => self.window = id,
            Message::Screenshot(screenshot, label) => {
                eprintln!(
                    "UI proof {label}: body {} bytes, transcript {} bytes, diff {} files",
                    self.form.body.text().len(),
                    self.transcript.text().len(),
                    self.diff.len()
                );
                let root = PathBuf::from(
                    std::env::var_os("WISE_SCREENSHOT_DIR")
                        .unwrap_or_else(|| "/tmp/wise-ui-proof".into()),
                );
                if let Err(e) = (|| -> std::io::Result<()> {
                    std::fs::create_dir_all(&root)?;
                    std::fs::write(root.join(format!("{label}.rgba")), &screenshot.rgba)?;
                    std::fs::write(
                        root.join(format!("{label}.size")),
                        format!("{} {}", screenshot.size.width, screenshot.size.height),
                    )?;
                    Ok(())
                })() {
                    self.error = e.to_string();
                }
            }
            Message::Key(key, modifiers) => {
                // Keys typed into a live agent's terminal belong to it: Tab completes, Ctrl+K
                // edits the line, Ctrl+Q must not quit Wise under the agent.
                let typing_in_terminal = match self.page {
                    Page::Runs => {
                        self.terminal_run
                            .is_some_and(|id| self.sessions.get(id).is_some_and(|s| !s.ended))
                            || (self.show_workflow && self.wf.chat_has_keyboard())
                    }
                    Page::Workflows => self.wf.has_live_run(),
                    _ => false,
                };
                if typing_in_terminal {
                    return Task::none();
                }
                if key == keyboard::Key::Named(keyboard::key::Named::Tab) {
                    return if modifiers.shift() {
                        widget::operation::focus_previous()
                    } else {
                        widget::operation::focus_next()
                    };
                }
                if modifiers.command() && key == keyboard::Key::Character("q".into()) {
                    return self.update(Message::Quit);
                }
                if modifiers.command()
                    && let keyboard::Key::Character(c) = &key
                    && let Some(n) = c.chars().next().and_then(|c| c.to_digit(10))
                    && let Some(page) = Page::ALL.get((n as usize).wrapping_sub(1))
                {
                    return self.update(Message::Page(*page));
                }
                if key == keyboard::Key::Named(keyboard::key::Named::Escape) {
                    self.drag = None;
                    // Esc with a modal open only closes it; a filtered list stays as it was.
                    if self.modal_open {
                        self.close_modal();
                        return Task::none();
                    }
                    self.search.clear();
                    self.error.clear();
                }
                if modifiers.command() && key == keyboard::Key::Character("k".into()) {
                    // The search box lives on the Issues page; the next Ctrl+K focuses it.
                    if self.page != Page::Issues {
                        return self.update(Message::Page(Page::Issues));
                    }
                    return widget::operation::focus("search");
                }
            }
        }
        Task::none()
    }
    fn rebuild_transcript(&mut self) {
        let mut output = String::new();
        for event in &self.events {
            output.push_str(&format!(
                "[{}] {}\n{}\n\n",
                event.at.format("%H:%M:%S"),
                event.kind,
                event.text
            ));
        }
        if output.len() > 250_000 {
            let mut start = output.len() - 250_000;
            while !output.is_char_boundary(start) {
                start += 1;
            }
            output = format!(
                "[Display truncated; export the full transcript]\n{}",
                &output[start..]
            );
        }
        // Parsing up to 250 KB of Markdown is the slowest step here: only do it while it is shown.
        self.parsed = if self.markdown {
            markdown::parse(&output).collect()
        } else {
            Vec::new()
        };
        self.transcript = text_editor::Content::with_text(&output);
    }
    fn current_issue(&self) -> Option<&Issue> {
        self.snapshot
            .issues
            .iter()
            .find(|i| Some(i.id) == self.issue)
    }
    fn projects(&self) -> Vec<Choice> {
        self.snapshot
            .projects
            .iter()
            .map(|p| Choice {
                id: p.id,
                label: p.name.clone(),
            })
            .collect()
    }
    fn agents(&self) -> Vec<Choice> {
        self.snapshot
            .agents
            .iter()
            .map(|a| Choice {
                id: a.id,
                label: a.name.clone(),
            })
            .collect()
    }
    /// Active runs or enabled schedules are the only reasons to keep running after the window closes.
    /// Brings the main window back from the tray or from behind other windows.
    fn show_window(&self) -> Task<Message> {
        self.window.map_or_else(Task::none, |id| {
            Task::batch([
                window::set_mode(id, window::Mode::Windowed),
                window::gain_focus(id),
                // Wayland does not let an app take the focus; ask the desktop to point at it.
                if native_wayland() {
                    window::request_user_attention(id, Some(window::UserAttention::Informational))
                } else {
                    Task::none()
                },
            ])
        })
    }
    fn has_background_work(&self) -> bool {
        self.snapshot
            .runs
            .iter()
            .any(|r| matches!(r.state, RunState::Queued | RunState::Running))
            || self.snapshot.schedules.iter().any(|s| s.enabled)
            || self.wf.has_live_run()
            || self.sessions.has_live()
    }
    fn service(&self, provider: Provider) -> Option<&ServiceStatus> {
        self.services.iter().find(|s| s.provider == provider)
    }
    /// The detected CLI path when known, otherwise the bare command name.
    fn executable_for(&self, provider: Provider) -> String {
        self.service(provider)
            .and_then(|s| s.path.as_ref())
            .map_or_else(|| provider.executable().into(), |p| p.display().to_string())
    }
    /// A destructive button: the first click only arms it (label becomes "Confirm?").
    fn confirm_button<'a>(
        &self,
        label: &'a str,
        key: String,
        action: Message,
    ) -> widget::Button<'a, Message> {
        let armed = self.confirm.as_deref() == Some(key.as_str());
        let message = if armed { action } else { Message::Confirm(key) };
        button(text(if armed { "Confirm?" } else { label }))
            .on_press_maybe((!self.managing).then_some(message))
            .style(outline)
    }
    fn load_manage(&self) -> Task<Message> {
        Task::batch([
            Task::perform(manage::list_mcp(), Message::McpLoaded),
            Task::perform(manage::list_plugins(), Message::PluginsLoaded),
            // Its own task: the CLI health-checks every server, which takes a while.
            Task::perform(manage::list_connectors(), Message::ConnectorsLoaded),
        ])
    }
    fn hover_t(&self, key: &str) -> f32 {
        self.hover
            .get(key)
            .map_or(0.0, |a| a.interpolate(0.0_f32, 1.0, self.now))
    }
    fn detect_services(&self) -> Task<Message> {
        Task::batch([
            Task::perform(
                async {
                    // Reads a few hundred small files, so keep it off the UI thread.
                    tokio::task::spawn_blocking(|| {
                        [Provider::Codex, Provider::Claude]
                            .map(|p| (p, catalog::models(p), catalog::skills(p)))
                            .to_vec()
                    })
                    .await
                    .unwrap_or_default()
                },
                Message::CatalogLoaded,
            ),
            Task::perform(
                {
                    let (codex, claude) = (self.custom_path("codex"), self.custom_path("claude"));
                    async move {
                        let (codex, claude) = tokio::join!(
                            connect::detect(Provider::Codex, codex.as_deref()),
                            connect::detect(Provider::Claude, claude.as_deref())
                        );
                        vec![codex, claude]
                    }
                },
                Message::Detected,
            ),
            Task::perform(
                {
                    let (github, gitlab) = (self.custom_path("gh"), self.custom_path("glab"));
                    async move {
                        let (github, gitlab) = tokio::join!(
                            hosting::detect(Host::GitHub, github.as_deref()),
                            hosting::detect(Host::GitLab, gitlab.as_deref())
                        );
                        vec![github, gitlab]
                    }
                },
                Message::HostsDetected,
            ),
            self.detect_editor(),
        ])
    }
    fn detect_editor(&self) -> Task<Message> {
        let custom = self.custom_path("code");
        Task::perform(
            async move { connect::detect_tool("code", custom.as_deref()).await },
            Message::EditorDetected,
        )
    }
    /// The user's own path for a service, when they set one.
    fn custom_path(&self, key: &str) -> Option<String> {
        self.prefs.path(key).map(str::to_owned)
    }
    /// Writes the services' last results so the next start shows them at once.
    fn persist_services(&mut self) {
        let mut remember = |key: &str, path: &Option<PathBuf>, version: &str, c: &Connection| {
            let state = |ok: bool, message: String| SavedState {
                ok,
                path: path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
                version: version.to_owned(),
                message,
                ..Default::default()
            };
            match c {
                Connection::Connected => self.prefs.remember(key, state(true, String::new())),
                Connection::Failed(m) => self.prefs.remember(key, state(false, m.clone())),
                _ => self.prefs.forget(key),
            }
        };
        for s in &self.services {
            remember(s.provider.executable(), &s.path, &s.version, &s.connection);
        }
        for h in &self.hosts {
            remember(h.host.executable(), &h.path, &h.version, &h.connection);
        }
        if let Err(e) = self.prefs.save(self.engine.root()) {
            self.error = e;
        }
    }
    /// Where the dragged card would land in `lane`: `None` = no target (leave it),
    /// `Some(None)` = last, `Some(Some(card))` = just before `card`. Dragging down within
    /// a lane lands *after* the card under the pointer, so the card can move one place.
    fn drop_target(&self, dragged: Uuid, lane: Status) -> Option<Option<Uuid>> {
        if self.drop_end {
            return Some(None);
        }
        let hovered = self.drop_before.filter(|h| *h != dragged)?;
        let issues = &self.snapshot.issues;
        let source = issues.iter().find(|i| i.id == dragged)?;
        let target = issues.iter().find(|i| i.id == hovered)?;
        let below = source.status == lane
            && (target.position, target.number) > (source.position, source.number);
        if !below {
            return Some(Some(hovered));
        }
        let mut lane_cards: Vec<&Issue> = issues
            .iter()
            .filter(|i| i.status == lane && i.id != dragged)
            .collect();
        lane_cards.sort_by(|a, b| {
            a.position
                .total_cmp(&b.position)
                .then(a.number.cmp(&b.number))
        });
        let at = lane_cards.iter().position(|i| i.id == hovered)?;
        Some(lane_cards.get(at + 1).map(|i| i.id))
    }
    /// Drops an issue into a lane. It shows there at once (when no save is in flight);
    /// the reload that follows the save confirms it, or undoes it if the save fails.
    fn move_issue(&mut self, id: Uuid, status: Status, before: Option<Uuid>) -> Task<Message> {
        if !self.busy {
            for (moved, status, position) in place_issue(&self.snapshot.issues, id, status, before)
            {
                if let Some(shown) = self.snapshot.issues.iter_mut().find(|i| i.id == moved) {
                    shown.status = status;
                    shown.position = position;
                }
            }
        }
        self.apply(Command::MoveIssue { id, status, before })
    }
    /// The day chosen in the calendar, if any.
    fn due_day(&self) -> Option<chrono::NaiveDate> {
        self.form
            .due
            .parse::<DateTime<Utc>>()
            .ok()
            .map(|d| d.date_naive())
    }
    /// A picked time that was never set would be dropped without a word.
    fn unset_reminder(&mut self) -> bool {
        let unset = self.form.picker.is_some();
        if unset {
            self.error = "Press Set reminder, or close the picker".into();
        }
        unset
    }
    fn due_value(&self) -> Option<DateTime<Utc>> {
        self.form.due.parse().ok()
    }
    /// Remembers a file to attach; folders and missing paths are reported instead.
    fn queue_file(&mut self, issue_id: Uuid, path: PathBuf) {
        if path.is_file() {
            self.files.push_back((issue_id, path));
        } else {
            self.error = format!("{} is not a file: drop files, not folders", path.display());
        }
    }
    /// Attaches the next waiting file once nothing else is being saved.
    fn next_file(&mut self) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        match self.files.pop_front() {
            Some((issue_id, source)) => self.apply(Command::Attach { issue_id, source }),
            None => Task::none(),
        }
    }
    /// Turns "Every N unit" into the minutes the schedule stores; empty when N is not a number.
    fn sync_interval(&mut self) {
        self.form.interval = match self.form.interval_count.trim().parse::<u32>() {
            Ok(count) => count
                .saturating_mul(self.form.interval_unit.minutes())
                .to_string(),
            Err(_) => String::new(),
        };
    }
    /// Reads token usage off the UI thread. Runs that edited a folder in place are left out:
    /// your own sessions in that folder would be counted as theirs.
    fn scan_usage(&mut self) -> Task<Message> {
        let runs = &self.snapshot.runs;
        let flows = &self.snapshot.workflow_runs;
        let finished = runs.iter().filter(|r| r.finished_at.is_some()).count()
            + flows.iter().filter(|r| r.finished_at.is_some()).count();
        if self.usage_scanned.replace(finished) == Some(finished) {
            return Task::none();
        }
        let dirs: Vec<(Uuid, Vec<PathBuf>)> = runs
            .iter()
            .filter(|r| !r.in_place && r.input_tokens + r.output_tokens == 0)
            .map(|r| (r.id, &r.worktree, &r.workdir))
            .chain(
                flows
                    .iter()
                    .filter(|r| !r.in_place)
                    .map(|r| (r.id, &r.worktree, &r.workdir)),
            )
            .map(|(id, tree, sub)| (id, std::iter::once(tree).chain(sub).cloned().collect()))
            .collect();
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Task::none();
        };
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || wise_runtime::usage::of_dirs(&home, &dirs))
                    .await
                    .unwrap_or_default()
            },
            Message::UsageLoaded,
        )
    }
    /// A run's `(input, output)` tokens: as it reported them, else as the CLI logged them.
    fn tokens_of(&self, run: &Run) -> (u64, u64) {
        match (run.input_tokens, run.output_tokens) {
            (0, 0) => self.usage.get(&run.id).copied().unwrap_or_default(),
            reported => reported,
        }
    }
    /// Shows the newest run, whether it was a workflow or a single agent. Links to one
    /// particular run do not come through here, so they keep their own choice.
    fn open_latest_run(&mut self) -> Task<Message> {
        if self.wf.starting {
            return self.update(Message::ShowWorkflowRun);
        }
        let live = self.wf.run.as_ref().map(|r| (r.record.started_at, r.record.id));
        let flow = self
            .snapshot
            .workflow_runs
            .iter()
            .map(|r| (r.started_at, r.id))
            .chain(live)
            .max();
        let agent = self.snapshot.runs.iter().map(|r| (r.started_at, r.id)).max();
        match flow {
            Some((at, id)) if agent.is_none_or(|(agent_at, _)| at > agent_at) => {
                if live.is_some_and(|(_, live_id)| live_id == id) {
                    self.update(Message::ShowWorkflowRun)
                } else {
                    self.workflow_update(workflows::Msg::OpenHistory(id))
                }
            }
            _ => match agent {
                Some((_, id)) => {
                    let events = self.update(Message::SelectRun(id));
                    let diff = self.update(Message::Diff);
                    Task::batch([events, diff])
                }
                None => Task::none(),
            },
        }
    }
    fn open_modal(&mut self, kind: ModalKind) {
        self.now = Instant::now();
        self.modal_kind = kind;
        self.modal_open = true;
        self.modal_anim.go_mut(true, self.now);
    }
    fn close_modal(&mut self) {
        if self.modal_open {
            self.now = Instant::now();
            self.modal_open = false;
            self.modal_anim.go_mut(false, self.now);
        }
    }
    fn in_scope(&self, issue: &Issue) -> bool {
        self.show_all || Some(issue.project_id) == self.project
    }
    fn project_color(&self, id: Uuid) -> Color {
        let found = self
            .snapshot
            .projects
            .iter()
            .enumerate()
            .find(|(_, p)| p.id == id);
        found.map_or(Color::from_rgb8(0x8e, 0x99, 0xa8), |(i, p)| {
            hex_color(if p.color.is_empty() {
                PROJECT_COLORS[i % PROJECT_COLORS.len()]
            } else {
                &p.color
            })
        })
    }
    /// The subtasks of an issue, in issue order.
    fn subtasks_of(&self, id: Uuid) -> Vec<&Issue> {
        let mut found: Vec<&Issue> = self
            .snapshot
            .issues
            .iter()
            .filter(|i| i.parent_id == Some(id))
            .collect();
        found.sort_by_key(|i| i.number);
        found
    }
    /// How an issue relates to others, for a card: `↳ WISE-3 Parent`, or `2 subtasks · 1 done`.
    fn relation_line(&self, issue: &Issue) -> Option<String> {
        if let Some(parent) = issue
            .parent_id
            .and_then(|id| self.snapshot.issues.iter().find(|i| i.id == id))
        {
            let title: String = parent.title.chars().take(24).collect();
            let more = if parent.title.chars().count() > 24 {
                "…"
            } else {
                ""
            };
            return Some(format!("↳ WISE-{} {title}{more}", parent.number));
        }
        if issue.external.as_ref().is_some_and(|e| e.parent.is_some()) {
            return Some("↳ subtask of another task".into());
        }
        let subs = self.subtasks_of(issue.id);
        if subs.is_empty() {
            return None;
        }
        let done = subs.iter().filter(|i| i.status == Status::Done).count();
        Some(format!(
            "{} subtask{} · {done} done",
            subs.len(),
            if subs.len() == 1 { "" } else { "s" }
        ))
    }
    fn project_name(&self, id: Uuid) -> &str {
        self.snapshot
            .projects
            .iter()
            .find(|p| p.id == id)
            .map_or("", |p| p.name.as_str())
    }
    fn project_filter(&self) -> Vec<Choice> {
        let all = Choice {
            id: Uuid::nil(),
            label: "All projects".into(),
        };
        std::iter::once(all).chain(self.projects()).collect()
    }
    fn filtered_issues(&self) -> Vec<&Issue> {
        let search = self.search.to_lowercase();
        self.snapshot
            .issues
            .iter()
            .filter(|i| {
                self.in_scope(i)
                    && matches_search(i, &search)
            })
            .collect()
    }
    /// The folder a run starts in unless the user picks another: the project's first Git folder,
    /// else its first folder, else scratch space.
    fn default_place(&self, project: Uuid) -> Option<Uuid> {
        let folders: Vec<&Resource> = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == project)?
            .resources
            .iter()
            .filter(|r| r.kind == ResourceKind::Folder)
            .collect();
        folders
            .iter()
            .find(|r| git_folder(&r.location))
            .or(folders.first())
            .map(|r| r.id)
    }
    /// Whether a run or workflow is already editing this plain folder directly.
    fn folder_busy(&self, path: &std::path::Path) -> bool {
        // A live workflow or run holds a plain folder as its main folder or as an extra one.
        let workflow = self.wf.run.as_ref().is_some_and(|a| {
            !a.record.state.terminal()
                && ((a.record.in_place && a.record.worktree == path)
                    || a.record.extras.iter().any(|e| e.in_place && e.root == path))
        });
        workflow
            || self.snapshot.runs.iter().any(|r| {
                !r.state.terminal()
                    && ((r.in_place && r.worktree == path)
                        || r.extras.iter().any(|e| e.in_place && e.root == path))
            })
    }
    /// Why a terminal run for this task cannot start: a plain folder it would edit (the main one
    /// or any extra) is already being edited by a workflow or another run.
    fn issue_conflict(&self, issue: &Issue) -> Option<String> {
        let p = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == issue.project_id)?;
        let (main, extras) = self.issue_places(issue);
        let mut places = vec![place::resolve(p, main, self.engine.root()).ok()?];
        places.extend(
            place::resolve_extras(p, &extras, main, self.engine.root())
                .ok()?
                .into_iter()
                .map(|e| e.place),
        );
        places.iter().find_map(|place| match place {
            place::Place::InPlace(path) if self.folder_busy(path) => Some(format!(
                "Another run or workflow is already editing {} directly; finish or stop it first.",
                path.display()
            )),
            _ => None,
        })
    }
    /// Why a run cannot edit the chosen plain folder right now, if something else already is.
    fn folder_conflict(&self, project: Uuid, resource: Option<Uuid>) -> Option<String> {
        let p = self.snapshot.projects.iter().find(|p| p.id == project)?;
        let Ok(place::Place::InPlace(path)) = place::resolve(p, resource, self.engine.root())
        else {
            return None;
        };
        self.folder_busy(&path).then(|| {
            "A workflow is already editing that folder directly; finish or stop it first.".into()
        })
    }
    /// The folders a task works in: its main one (where the agent starts) and the others next to
    /// it. A task that picked none uses the project's default; picking "no folder" means scratch.
    fn issue_places(&self, issue: &Issue) -> (Option<Uuid>, Vec<Uuid>) {
        let Some(project) = self
            .snapshot
            .projects
            .iter()
            .find(|p| p.id == issue.project_id)
        else {
            return (None, vec![]);
        };
        let chosen: Vec<Uuid> = issue
            .resource_ids
            .iter()
            .copied()
            .filter(|id| {
                project
                    .resources
                    .iter()
                    .any(|r| r.id == *id && r.kind == ResourceKind::Folder)
            })
            .collect();
        match chosen.split_first() {
            Some((main, rest)) => (Some(*main), rest.to_vec()),
            None if issue.resource_ids.contains(&Uuid::nil()) => (None, vec![]),
            None => (self.default_place(project.id), vec![]),
        }
    }
    fn field<'a>(
        &self,
        label: &'static str,
        value: &'a str,
        key: &'static str,
    ) -> Element<'a, Message> {
        text_input(label, value)
            .on_input(move |s| Message::Field(key, s))
            .padding(10)
            .style(input_style)
            .into()
    }
    /// Titled folders and GitHub/GitLab repositories of a project, with a form to add more.
    fn resources_section<'a>(&'a self, project: &'a Project) -> Element<'a, Message> {
        let mut list = column![].spacing(6);
        for resource in &project.resources {
            list = list.push(
                row![
                    container(text(resource.kind.label()).size(11).style(muted_text)).width(64),
                    column![
                        text(&resource.title).size(14).font(BOLD),
                        text(&resource.location)
                            .size(12)
                            .font(iced::Font::MONOSPACE)
                            .style(muted_text),
                        text(match resource.kind {
                            ResourceKind::Folder => {
                                place::describe(std::path::Path::new(&resource.location))
                            }
                            ResourceKind::GitHub | ResourceKind::GitLab => {
                                "Remote repository: shared with agents as context"
                            }
                            ResourceKind::Link => "Shared with agents as context",
                            ResourceKind::Document =>
                                "A file on this computer: shared with agents as context",
                        })
                        .size(11)
                        .style(muted_text)
                    ]
                    .spacing(2)
                    .width(Fill),
                    button(text("Remove").size(12))
                        .on_press(Message::Execute(Command::RemoveResource {
                            project_id: project.id,
                            resource_id: resource.id,
                        }))
                        .style(outline)
                        .padding([4, 10]),
                ]
                .spacing(10)
                .align_y(iced::Center),
            );
        }
        if project.resources.is_empty() {
            list = list.push(
                text("None yet, and none are needed: runs then use a private scratch folder. Add a folder to work in an existing one.")
                .size(13)
                .style(muted_text),
            );
        }
        let (hint, folder) = match self.resource_kind {
            ResourceKind::Folder => ("Absolute folder path", true),
            ResourceKind::Document => ("Absolute file path", true),
            ResourceKind::GitHub => ("owner/repo or https://github.com/owner/repo", false),
            ResourceKind::GitLab => ("group/project or https://gitlab.com/group/project", false),
            ResourceKind::Link => ("https://…", false),
        };
        let mut add = row![
            container(self.field(
                "Title, e.g. Backend",
                &self.form.resource_title,
                "res_title"
            ))
            .width(170),
            pick_list(
                ResourceKind::ALL,
                Some(self.resource_kind),
                Message::ResourceKind
            )
            .padding([9, 12])
            .style(picker_style)
            .menu_style(picker_menu),
            self.field(hint, &self.form.resource_location, "res_location"),
        ]
        .spacing(10)
        .align_y(iced::Center);
        if folder {
            add = add.push(action_button(
                "Browse…",
                110.0,
                Some(Message::BrowseResource),
            ));
        }
        add = add.push(action_button("Add", 90.0, Some(Message::AddResource)));
        column![list, add].spacing(12).into()
    }
    /// How to run an issue (one agent, or a workflow), where it works, and the button to start it.
    fn issue_run_controls<'a>(&'a self, issue: &'a Issue) -> Element<'a, Message> {
        let how = |label: &'static str, value: RunHow| {
            let b = button(text(label).size(13))
                .on_press(Message::RunHow(value))
                .padding([5, 14])
                .style(primary);
            if self.run_how == value {
                b
            } else {
                b.style(outline)
            }
        };
        let start: Element<'_, Message> = match self.run_how {
            RunHow::Agent => {
                let in_terminal = self.assigned_agent.is_some_and(|id| {
                    self.snapshot.agents.iter().any(|a| {
                        a.id == id && matches!(a.provider, Provider::Codex | Provider::Claude)
                    })
                });
                row![
                    button("Run agent")
                        .on_press_maybe(in_terminal.then_some(Message::OpenTerminal))
                        .padding([8, 16])
                        .style(primary),
                    button("Run in background")
                        .on_press(Message::Start)
                        .padding([8, 16])
                        .style(outline),
                ]
                .spacing(8)
                .into()
            }
            RunHow::Workflow => {
                let flows: Vec<Choice> = self
                    .snapshot
                    .workflows
                    .iter()
                    .map(|w| Choice {
                        id: w.id,
                        label: w.name.clone(),
                    })
                    .collect();
                let selected = flows
                    .iter()
                    .find(|c| Some(c.id) == self.run_workflow)
                    .cloned();
                row![
                    pick_list(flows, selected, Message::RunWorkflow)
                        .placeholder("Choose a workflow")
                        .padding([6, 12])
                        .style(picker_style)
                        .menu_style(picker_menu),
                    button("Run workflow")
                        .on_press_maybe(self.run_workflow.map(|_| Message::StartWorkflow))
                        .padding([8, 16])
                        .style(primary),
                ]
                .spacing(10)
                .align_y(iced::Center)
                .into()
            }
        };
        // The switch comes first. One agent needs an agent; a workflow does not, because each of
        // its steps names its own.
        let mut controls = column![
            text("Run this issue with").size(13).style(muted_text),
            row![
                how("One agent", RunHow::Agent),
                how("Workflow", RunHow::Workflow)
            ]
            .spacing(8),
        ]
        .spacing(12);
        if self.run_how == RunHow::Agent {
            let agent = self
                .agents()
                .into_iter()
                .find(|a| Some(a.id) == self.assigned_agent);
            controls = controls.push(
                pick_list(self.agents(), agent, Message::AgentChoice)
                    .placeholder("Assign agent")
                    .padding([8, 14])
                    .style(picker_style)
                    .menu_style(picker_menu),
            );
        }
        controls
            .push(self.field("Optional prompt for this run", &self.prompt, "prompt"))
            .push(self.sources_picker(issue))
            .push(start)
            .into()
    }
    /// The live agent: the real CLI in a terminal, with the run list on the left.
    fn terminal_panel<'a>(
        &'a self,
        list: iced::widget::Column<'a, Message>,
        run_id: Uuid,
        terminal: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let run = self.snapshot.runs.iter().find(|r| r.id == run_id);
        let title = run
            .and_then(|r| self.snapshot.issues.iter().find(|i| i.id == r.issue_id))
            .map_or("Agent", |i| i.title.as_str());
        let ended = self.sessions.get(run_id).is_none_or(|s| s.ended);
        let header = row![
            column![
                text(title).size(16).font(BOLD),
                text(if ended {
                    "The agent has exited. Close this tab when you have read it; the review is in the run list."
                } else {
                    "Type into the agent directly. Closing this tab stops it."
                })
                .size(12)
                .style(muted_text),
            ]
            .spacing(2)
            .width(Fill),
            button(text("Reopen chat").size(13))
                .on_press_maybe(
                    (ended
                        && !self.busy
                        && run.is_some_and(|r| {
                            r.provider == Provider::Codex
                                || (r.provider == Provider::Claude && r.session_id.is_some())
                        }))
                    .then_some(Message::ReopenChat(run_id))
                )
                .style(outline),
            button(text(if ended { "Close" } else { "Stop and close" }).size(13))
                .on_press(Message::Session(sessions::Msg::Close(run_id)))
                .style(outline),
        ]
        .align_y(iced::Center)
        .spacing(12);
        row![
            scrollable(list).width(260),
            column![header, container(terminal).width(Fill).height(Fill)]
                .spacing(10)
                .width(Fill)
                .height(Fill)
        ]
        .spacing(20)
        .height(Fill)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_card_switch_keeps_the_open_sync_form_in_step() {
        use wise_domain::{BoardConnection, BoardKind};
        let (_tmp, mut app) = app();
        let project = Uuid::new_v4();
        app.snapshot.boards.push(BoardConnection {
            id: Uuid::new_v4(),
            kind: BoardKind::Trello,
            project_id: project,
            scope: String::new(),
            daily_minutes: Some(540),
            enabled: true,
            next_at: None,
            last: None,
        });
        let _ = app.boards_update(boards::Msg::Edit(BoardKind::Trello, project));
        app.busy = true;
        let _ = app.boards_update(boards::Msg::Toggle(BoardKind::Trello, project));
        assert!(app.boards.form_enabled(BoardKind::Trello));
        app.busy = false;
        let _ = app.boards_update(boards::Msg::Toggle(BoardKind::Trello, project));
        assert!(!app.boards.form_enabled(BoardKind::Trello));
        assert!(app.busy, "the switch is being saved");
    }

    fn app() -> (tempfile::TempDir, Wise) {
        let tmp = tempfile::tempdir().unwrap();
        let engine = Engine::open(tmp.path().into(), tokio::runtime::Handle::current()).unwrap();
        let (mut app, _) = Wise::boot(engine, tray::TrayState::default(), false);
        app.polling = false;
        let project = Uuid::new_v4();
        let issue = Issue {
            id: Uuid::new_v4(),
            project_id: project,
            number: 1,
            title: "Task".into(),
            description: "Original issue body".into(),
            status: Status::Backlog,
            labels: vec![],
            agent_id: None,
            due_at: None,
            remind_at: None,
            created_at: Utc::now(),
            position: 0.0,
            external: None,
            parent_id: None,
            resource_ids: vec![],
            scheduled: false,
        };
        app.project = Some(project);
        app.snapshot.issues.push(issue);
        app.snapshot.skills.push(Skill {
            id: Uuid::new_v4(),
            name: "Skill".into(),
            instructions: "Different skill instructions".into(),
        });
        (tmp, app)
    }
    #[tokio::test]
    async fn editor_navigation_reloads_issue_and_keeps_agent_editor_identity_separate() {
        let (_tmp, mut app) = app();
        let issue = app.snapshot.issues[0].id;
        let skill = app.snapshot.skills[0].id;
        let _ = app.update(Message::SelectIssue(issue));
        let _ = app.update(Message::SelectSkill(skill));
        assert!(app.form.body.text().contains("skill"));
        let _ = app.update(Message::Page(Page::Issues));
        assert_eq!(app.form.body.text(), "Original issue body");
        let _ = app.update(Message::Page(Page::Agents));
        assert!(app.agent.is_none());
        assert!(app.form.name.is_empty());
    }
    #[tokio::test]
    async fn historical_page_survives_poll_and_stale_events_are_ignored() {
        let (_tmp, mut app) = app();
        let id = Uuid::new_v4();
        app.run = Some(id);
        app.following = false;
        app.event_generation = 2;
        app.event_polling = true;
        let event = RunEvent {
            run_id: id,
            sequence: 9,
            at: Utc::now(),
            kind: "output".into(),
            text: "Historical page".into(),
        };
        let _ = app.update(Message::Events(id, 2, Ok(vec![event.clone()])));
        let _ = app.update(Message::Snapshot(Ok(app.snapshot.clone())));
        assert_eq!(app.event_generation, 2);
        assert!(!app.event_polling);
        assert_eq!(app.events[0].sequence, 9);
        app.event_polling = true;
        let _ = app.update(Message::Events(id, 1, Ok(vec![])));
        assert!(app.event_polling);
        assert_eq!(app.events[0].sequence, 9);
        let _ = app.update(Message::Events(Uuid::new_v4(), 2, Ok(vec![event])));
        assert_eq!(app.events[0].sequence, 9);
    }
    #[tokio::test]
    async fn stale_diff_never_renders_under_another_run() {
        let (_tmp, mut app) = app();
        let id = Uuid::new_v4();
        app.run = Some(id);
        app.diff_generation = 3;
        let _ = app.update(Message::DiffLoaded(
            Uuid::new_v4(),
            3,
            Ok("wrong run".into()),
        ));
        assert!(app.diff.is_empty());
        let one = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
        let _ = app.update(Message::DiffLoaded(id, 2, Ok(one.into())));
        assert!(app.diff.is_empty());
        let _ = app.update(Message::DiffLoaded(id, 3, Ok(one.into())));
        assert_eq!(app.diff.len(), 1);
    }
    #[tokio::test]
    async fn runs_page_opens_on_the_latest_run() {
        let (_tmp, mut app) = app();
        let issue = app.snapshot.issues[0].id;
        let run = Run {
            id: Uuid::new_v4(),
            issue_id: issue,
            agent_id: Uuid::new_v4(),
            provider: Provider::Fixture,
            state: RunState::Completed,
            prompt: String::new(),
            worktree: PathBuf::new(),
            base_commit: String::new(),
            started_at: Utc::now(),
            finished_at: None,
            session_id: None,
            error: None,
            input_tokens: 0,
            output_tokens: 0,
            in_place: false,
            resource_id: None,
            workdir: None,
            extras: vec![],
        };
        app.snapshot.runs.push(run.clone());
        let _ = app.update(Message::Page(Page::Runs));
        assert_eq!(app.run, Some(run.id));
        assert_eq!(app.page, Page::Runs);
    }

    #[tokio::test]
    async fn editing_a_project_fills_the_form_and_does_not_leak_into_a_new_one() {
        let (_tmp, mut app) = app();
        let id = Uuid::new_v4();
        let name = "Shop".to_owned();
        app.snapshot.projects = vec![Project {
            id,
            name: name.clone(),
            description: String::new(),
            color: String::new(),
            repository: None,
            resources: vec![],
            created_at: Utc::now(),
        }];
        let _ = app.update(Message::EditProject(id));
        assert_eq!(app.editing_project, Some(id));
        assert_eq!(app.form.name, name);
        let _ = app.update(Message::CloseModal);
        let _ = app.update(Message::OpenProjectModal);
        assert_eq!(app.editing_project, None);
        assert!(app.form.name.is_empty());
    }

    #[tokio::test]
    async fn opening_runs_shows_the_newest_one_whatever_was_picked_before() {
        let (_tmp, mut app) = app();
        let run = |minutes: i64| {
            let id = Uuid::new_v4();
            let at = Utc::now() - chrono::Duration::minutes(minutes);
            serde_json::from_value::<Run>(serde_json::json!({
                "id": id, "issue_id": id, "agent_id": id, "provider": "Fixture",
                "state": "Completed", "prompt": "", "worktree": "/w", "base_commit": "",
                "started_at": at, "finished_at": null, "session_id": null,
                "pid": null, "error": null, "input_tokens": 0, "output_tokens": 0
            }))
            .unwrap()
        };
        let (newest, older) = (run(1), run(60));
        app.snapshot.runs = vec![newest.clone(), older.clone()];
        let _ = app.update(Message::SelectRun(older.id));
        let _ = app.update(Message::Page(Page::Board));
        let _ = app.update(Message::Page(Page::Runs));
        assert_eq!(app.run, Some(newest.id));
    }

    #[tokio::test]
    async fn ctrl_digit_switches_pages_and_escape_clears_search() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::Key(
            keyboard::Key::Character("4".into()),
            keyboard::Modifiers::CTRL,
        ));
        assert_eq!(app.page, Page::Issues);
        app.search = "abc".into();
        let _ = app.update(Message::Key(
            keyboard::Key::Named(keyboard::key::Named::Escape),
            keyboard::Modifiers::empty(),
        ));
        assert!(app.search.is_empty());
    }

    #[tokio::test]
    async fn created_project_clears_the_form_and_is_selected_afterwards() {
        let (_tmp, mut app) = app();
        app.form.name = "Marketing".into();
        app.form.body = text_editor::Content::with_text("Campaigns");
        let _ = app.update(Message::CreateProject);
        assert!(app.creating_project);
        let _ = app.update(Message::Applied(Ok(())));
        assert!(app.form.name.is_empty() && app.form.body.text().is_empty());
        let newest = Project {
            id: Uuid::new_v4(),
            name: "Marketing".into(),
            description: "Campaigns".into(),
            color: String::new(),
            repository: None,
            resources: vec![],
            created_at: Utc::now(),
        };
        let mut snapshot = app.snapshot.clone();
        snapshot.projects.push(newest.clone());
        let _ = app.update(Message::Snapshot(Ok(snapshot)));
        assert_eq!(app.project, Some(newest.id));
    }

    #[tokio::test]
    async fn failed_project_creation_keeps_the_form() {
        let (_tmp, mut app) = app();
        app.form.name = "Marketing".into();
        let _ = app.update(Message::CreateProject);
        let _ = app.update(Message::Applied(
            Err("Project title cannot be empty".into()),
        ));
        assert_eq!(app.form.name, "Marketing");
        assert!(!app.creating_project && !app.select_newest_project);
        assert!(!app.error.is_empty());
    }

    #[tokio::test]
    async fn opening_projects_page_starts_with_a_blank_form() {
        let (_tmp, mut app) = app();
        app.form.name = "left over from the skills page".into();
        app.form.body = text_editor::Content::with_text("old skill text");
        let _ = app.update(Message::Page(Page::Projects));
        assert!(app.form.name.is_empty() && app.form.body.text().is_empty());
    }

    #[tokio::test]
    async fn markdown_is_only_parsed_while_it_is_shown() {
        let (_tmp, mut app) = app();
        let id = Uuid::new_v4();
        app.events = vec![RunEvent {
            run_id: id,
            sequence: 1,
            at: Utc::now(),
            kind: "assistant".into(),
            text: "# Title".into(),
        }];
        app.rebuild_transcript();
        assert!(app.parsed.is_empty());
        assert!(app.transcript.text().contains("# Title"));
        let _ = app.update(Message::Markdown(true));
        assert!(!app.parsed.is_empty());
    }

    #[tokio::test]
    async fn dropping_a_card_on_another_lane_saves_the_new_status() {
        let (_tmp, mut app) = app();
        let id = app.snapshot.issues[0].id;
        let _ = app.update(Message::DragStart(id));
        assert_eq!(app.drop_lane, Some(Status::Backlog));
        let _ = app.update(Message::LaneExit(Status::Backlog));
        let _ = app.update(Message::LaneEnter(Status::Done));
        let _ = app.update(Message::DragEnd);
        assert!(app.drag.is_none());
        assert!(app.busy, "a save command should have been issued");
        assert_eq!(app.issue, None);
    }

    #[tokio::test]
    async fn releasing_on_the_start_lane_opens_the_issue_and_outside_does_nothing() {
        let (_tmp, mut app) = app();
        let id = app.snapshot.issues[0].id;
        let _ = app.update(Message::DragStart(id));
        let _ = app.update(Message::DragEnd);
        assert_eq!(app.issue, Some(id));
        assert!(!app.busy);
        app.issue = None;
        let _ = app.update(Message::DragStart(id));
        let _ = app.update(Message::LaneExit(Status::Backlog));
        let _ = app.update(Message::DragEnd);
        assert!(app.issue.is_none() && !app.busy);
        let _ = app.update(Message::DragEnd);
    }

    #[tokio::test]
    async fn lane_exit_from_an_old_lane_does_not_clear_the_new_one() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::LaneEnter(Status::Review));
        let _ = app.update(Message::LaneExit(Status::Ready));
        assert_eq!(app.drop_lane, Some(Status::Review));
    }

    #[tokio::test]
    async fn project_filter_is_optional_and_does_not_change_on_the_projects_page() {
        let (_tmp, mut app) = app();
        let other = Issue {
            id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            number: 2,
            title: "Elsewhere".into(),
            ..app.snapshot.issues[0].clone()
        };
        app.snapshot.issues.push(other);
        assert_eq!(app.filtered_issues().len(), 2, "all projects by default");
        let mine = Choice {
            id: app.project.unwrap(),
            label: "Mine".into(),
        };
        app.page = Page::Board;
        let _ = app.update(Message::Project(mine.clone()));
        assert_eq!(app.filtered_issues().len(), 1);
        let all = Choice {
            id: Uuid::nil(),
            label: "All projects".into(),
        };
        let _ = app.update(Message::Project(all));
        assert_eq!(app.filtered_issues().len(), 2);
        app.page = Page::Projects;
        let _ = app.update(Message::Project(mine));
        assert_eq!(
            app.filtered_issues().len(),
            2,
            "selecting there is not filtering"
        );
    }

    #[test]
    fn hex_colors_parse_and_bad_values_fall_back_to_gray() {
        assert_eq!(hex_color("#ff0000"), Color::from_rgb8(255, 0, 0));
        assert_eq!(hex_color("nonsense"), Color::from_rgb8(0x8e, 0x99, 0xa8));
        assert_eq!(hex_color(""), Color::from_rgb8(0x8e, 0x99, 0xa8));
    }

    #[tokio::test]
    async fn new_issue_project_is_chosen_in_the_form_and_leaves_the_filter_alone() {
        let (_tmp, mut app) = app();
        assert!(app.show_all);
        let other = Uuid::new_v4();
        let _ = app.update(Message::IssueProject(Choice {
            id: other,
            label: "Other".into(),
        }));
        assert_eq!(app.project, Some(other));
        assert!(app.show_all, "the board filter must not change");
        app.form.title = "Filed where the form says".into();
        let _ = app.update(Message::CreateIssue);
        assert!(app.busy);
    }

    #[tokio::test]
    async fn close_button_quits_unless_work_must_keep_running() {
        let (_tmp, mut idle) = app();
        assert!(!idle.has_background_work());
        let _ = idle.update(Message::Window(
            window::Id::unique(),
            window::Event::CloseRequested,
        ));
        assert!(idle.quitting, "idle app must quit on X");
        let (_tmp2, mut busy) = app();
        busy.snapshot.schedules.push(Schedule {
            id: Uuid::new_v4(),
            issue_id: Uuid::new_v4(),
            agent_id: Uuid::new_v4(),
            interval_minutes: 60,
            next_at: Utc::now(),
            enabled: true,
            missed: 0,
            resource_id: None,
        });
        let _ = busy.update(Message::Window(
            window::Id::unique(),
            window::Event::CloseRequested,
        ));
        assert!(!busy.quitting, "enabled schedule keeps Wise alive");
        assert!(
            !busy.error.is_empty(),
            "no tray in tests: tell the user why"
        );
    }

    #[tokio::test]
    async fn project_filter_is_remembered_and_restored_once() {
        let (_tmp, mut first) = app();
        let mine = first.project.unwrap();
        first.page = Page::Board;
        let _ = first.update(Message::Project(Choice {
            id: mine,
            label: "Mine".into(),
        }));
        assert_eq!(first.snapshot.settings.project_filter, Some(mine));
        let _ = first.update(Message::Project(Choice {
            id: Uuid::nil(),
            label: "All projects".into(),
        }));
        assert_eq!(first.snapshot.settings.project_filter, None);
        // A fresh start with a saved filter opens on that project, not on all projects.
        let (_tmp, mut fresh) = app();
        assert!(fresh.show_all);
        let mut snapshot = fresh.snapshot.clone();
        snapshot.projects.push(Project {
            id: mine,
            name: "Mine".into(),
            description: String::new(),
            color: String::new(),
            repository: None,
            resources: vec![],
            created_at: Utc::now(),
        });
        snapshot.settings.project_filter = Some(mine);
        let _ = fresh.update(Message::Snapshot(Ok(snapshot)));
        assert!(!fresh.show_all);
        assert_eq!(fresh.project, Some(mine));
    }

    fn status(provider: Provider, connection: Connection, path: Option<&str>) -> ServiceStatus {
        ServiceStatus {
            provider,
            path: path.map(PathBuf::from),
            version: "1.0".into(),
            connection,
        }
    }

    #[tokio::test]
    async fn re_detection_keeps_a_finished_test_result_for_the_same_cli() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::ServiceTested(status(
            Provider::Codex,
            Connection::Connected,
            Some("/bin/codex"),
        )));
        let _ = app.update(Message::Detected(vec![
            status(Provider::Codex, Connection::Detected, Some("/bin/codex")),
            status(Provider::Claude, Connection::NotInstalled, None),
        ]));
        assert_eq!(
            app.service(Provider::Codex).unwrap().connection,
            Connection::Connected
        );
        // A different install path means the old result no longer applies.
        let _ = app.update(Message::Detected(vec![status(
            Provider::Codex,
            Connection::Detected,
            Some("/opt/codex"),
        )]));
        assert_eq!(
            app.service(Provider::Codex).unwrap().connection,
            Connection::Detected
        );
    }

    #[tokio::test]
    async fn choosing_a_provider_fills_in_the_detected_path() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::Detected(vec![status(
            Provider::Claude,
            Connection::Detected,
            Some("/home/me/.local/bin/claude"),
        )]));
        let _ = app.update(Message::Provider(Provider::Claude));
        assert_eq!(app.form.executable, "/home/me/.local/bin/claude");
        let _ = app.update(Message::Provider(Provider::Codex));
        assert_eq!(
            app.form.executable, "codex",
            "undetected falls back to the command name"
        );
        assert_eq!(connect::SERVICES, [Provider::Codex, Provider::Claude]);
    }

    #[tokio::test]
    async fn only_one_connection_test_runs_at_a_time() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::TestService(Provider::Codex));
        assert_eq!(app.testing, Some(Provider::Codex));
        let _ = app.update(Message::TestService(Provider::Claude));
        assert_eq!(app.testing, Some(Provider::Codex));
    }

    #[tokio::test]
    async fn issue_modal_opens_closes_and_stays_on_the_current_page() {
        let (_tmp, mut app) = app();
        app.page = Page::Board;
        let id = app.snapshot.issues[0].id;
        let _ = app.update(Message::OpenIssue(id));
        assert!(app.modal_open && app.issue == Some(id));
        assert!(app.modal_anim.is_animating(app.now), "fade-in is running");
        assert_eq!(app.page, Page::Board, "no page switch");
        let _ = app.update(Message::Key(
            keyboard::Key::Named(keyboard::key::Named::Escape),
            keyboard::Modifiers::empty(),
        ));
        assert!(!app.modal_open);
        let _ = app.update(Message::NewIssue);
        assert!(app.modal_open && app.issue.is_none(), "blank form");
        let _ = app.update(Message::Page(Page::Overview));
        assert!(!app.modal_open, "leaving the page closes it");
    }

    #[tokio::test]
    async fn a_new_issue_starts_blank_after_one_with_details_was_open() {
        let (_tmp, mut app) = app();
        let issue = &mut app.snapshot.issues[0];
        let id = issue.id;
        issue.labels = vec!["bug".into()];
        issue.due_at = Some(Utc::now());
        let _ = app.update(Message::OpenIssue(id));
        app.cal_open = true;
        let _ = app.update(Message::NewIssue);
        assert!(app.form.labels.is_empty() && app.form.due.is_empty() && !app.cal_open);
        // With no task open, a picked reminder waits in the form for Create.
        let at = Some(Utc::now());
        let _ = app.update(Message::SetReminder(at));
        assert_eq!(app.form.remind, at);
        app.form.title = "New".into();
        let pick = ui::views::issues::Pick::at_time(chrono::NaiveDateTime::default());
        let _ = app.update(Message::RemindPicker(Some(pick)));
        let _ = app.update(Message::CreateIssue);
        assert!(!app.creating_issue && app.error.starts_with("Press Set"));
        // Midnight and noon are 12 AM and 12 PM.
        assert_eq!((pick.hour, pick.pm), (12, false));
        assert_eq!(pick.time_of_day(), (0, 0));
        let noon = ui::views::issues::Pick { pm: true, ..pick };
        assert_eq!(noon.time_of_day(), (12, 0));
    }

    #[tokio::test]
    async fn creating_an_issue_closes_the_modal_only_on_success() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::NewIssue);
        app.form.title = "New".into();
        let _ = app.update(Message::CreateIssue);
        assert!(app.creating_issue);
        let _ = app.update(Message::Applied(Err("nope".into())));
        assert!(
            app.modal_open && !app.creating_issue,
            "failure keeps the form"
        );
        let _ = app.update(Message::CreateIssue);
        let _ = app.update(Message::Applied(Ok(())));
        assert!(!app.modal_open && app.form.title.is_empty());
    }

    #[tokio::test]
    async fn dragging_past_the_threshold_is_not_a_click() {
        let (_tmp, mut app) = app();
        let id = app.snapshot.issues[0].id;
        let _ = app.update(Message::DragStart(id));
        let _ = app.update(Message::CursorMoved(Point::new(100.0, 100.0)));
        assert!(!app.drag_moved, "the first point only sets the origin");
        let _ = app.update(Message::CursorMoved(Point::new(103.0, 100.0)));
        assert!(!app.drag_moved, "a small jitter is still a click");
        let _ = app.update(Message::CursorMoved(Point::new(160.0, 120.0)));
        assert!(app.drag_moved && app.cursor.is_some());
        let _ = app.update(Message::DragEnd);
        assert!(
            !app.modal_open,
            "dropping back on the start lane does not open it"
        );
        assert!(app.cursor.is_none() && !app.drag_moved);
    }

    #[tokio::test]
    async fn opening_a_run_from_the_modal_closes_it_and_esc_keeps_the_search() {
        let (_tmp, mut app) = app();
        let id = app.snapshot.issues[0].id;
        let run = Run {
            id: Uuid::new_v4(),
            issue_id: id,
            agent_id: Uuid::new_v4(),
            provider: Provider::Fixture,
            state: RunState::Completed,
            prompt: String::new(),
            worktree: PathBuf::new(),
            base_commit: String::new(),
            started_at: Utc::now(),
            finished_at: None,
            session_id: None,
            error: None,
            input_tokens: 0,
            output_tokens: 0,
            in_place: false,
            resource_id: None,
            workdir: None,
            extras: vec![],
        };
        let run_id = run.id;
        app.snapshot.runs.push(run);
        let _ = app.update(Message::OpenIssue(id));
        let _ = app.update(Message::SelectRun(run_id));
        assert!(!app.modal_open && app.page == Page::Runs);
        app.page = Page::Issues;
        app.search = "keep me".into();
        let _ = app.update(Message::OpenIssue(id));
        let esc = || {
            Message::Key(
                keyboard::Key::Named(keyboard::key::Named::Escape),
                keyboard::Modifiers::empty(),
            )
        };
        let _ = app.update(esc());
        assert!(!app.modal_open && app.search == "keep me");
        let _ = app.update(esc());
        assert!(app.search.is_empty(), "a second Esc clears the search");
    }

    #[tokio::test]
    async fn a_dropped_card_stays_in_its_new_lane_until_the_reload() {
        let (_tmp, mut app) = app();
        let id = app.snapshot.issues[0].id;
        let _ = app.update(Message::DragStart(id));
        let _ = app.update(Message::LaneEnter(Status::Review));
        let _ = app.update(Message::DragEnd);
        assert_eq!(app.snapshot.issues[0].status, Status::Review);
        let _ = app.update(Message::Applied(Err("disk full".into())));
        assert!(
            app.polling,
            "a failed save triggers a reload to undo the optimism"
        );
    }

    #[tokio::test]
    async fn dropping_on_a_card_reorders_and_the_end_zone_moves_to_last() {
        let (_tmp, mut board) = app();
        let project = board.project.unwrap();
        let first = board.snapshot.issues[0].id;
        let mut ids = vec![first];
        for n in 2..=3 {
            let issue = Issue {
                id: Uuid::new_v4(),
                number: n,
                position: n as f64,
                project_id: project,
                ..board.snapshot.issues[0].clone()
            };
            ids.push(issue.id);
            board.snapshot.issues.push(issue);
        }
        board.snapshot.issues[0].position = 1.0;
        // Drag the last card onto the first one: it becomes first.
        let _ = board.update(Message::DragStart(ids[2]));
        let _ = board.update(Message::LaneEnter(Status::Backlog));
        let _ = board.update(Message::CardEnter(ids[0]));
        board.drag_moved = true;
        let _ = board.update(Message::DragEnd);
        assert!(board.busy, "a MoveIssue was issued");
        let pos = |id: Uuid| {
            board
                .snapshot
                .issues
                .iter()
                .find(|i| i.id == id)
                .unwrap()
                .position
        };
        assert!(pos(ids[2]) < pos(ids[0]) && pos(ids[0]) < pos(ids[1]));
        // Dragging a little inside its own lane over itself changes nothing.
        let (_tmp, mut quiet) = app();
        let id = quiet.snapshot.issues[0].id;
        let _ = quiet.update(Message::DragStart(id));
        let _ = quiet.update(Message::LaneEnter(Status::Backlog));
        let _ = quiet.update(Message::CardEnter(id));
        quiet.drag_moved = true;
        let _ = quiet.update(Message::DragEnd);
        assert!(!quiet.busy);
    }

    #[tokio::test]
    async fn menu_hover_starts_an_animation_and_new_pages_belong_to_team() {
        let (_tmp, mut tabs) = app();
        let _ = tabs.update(Message::Hover("side:Board".into(), true));
        assert!(
            tabs.hover["side:Board"].is_animating(tabs.now),
            "hover fades in"
        );
        assert_eq!(Page::Mcp.section(), Some(Section::Team));
        assert_eq!(Page::Plugins.section(), Some(Section::Team));
        assert_eq!(Page::Workflows.section(), Some(Section::Auto));
        assert_eq!(Page::Schedules.section(), Some(Section::Auto));
        assert!(Page::ALL.contains(&Page::Mcp) && Page::ALL.contains(&Page::Plugins));
        let _ = tabs.update(Message::InboxTab(InboxTab::Read));
        assert_eq!(tabs.inbox_tab, InboxTab::Read);
        let _ = tabs.update(Message::SettingsTab(SettingsTab::Data));
        assert_eq!(tabs.settings_tab, SettingsTab::Data);
        let _ = tabs.update(Message::ManageDone(Err("nope".into()), false));
        assert!(!tabs.managing && tabs.error == "nope");
    }

    /// Three Backlog cards A, B, C in that order; returns their ids.
    fn three_cards(board: &mut Wise) -> [Uuid; 3] {
        let project = board.project.unwrap();
        board.snapshot.issues[0].position = 1.0;
        board.snapshot.issues[0].status = Status::Backlog;
        let mut ids = vec![board.snapshot.issues[0].id];
        for n in 2..=3_u64 {
            let issue = Issue {
                id: Uuid::new_v4(),
                number: n,
                position: n as f64,
                project_id: project,
                ..board.snapshot.issues[0].clone()
            };
            ids.push(issue.id);
            board.snapshot.issues.push(issue);
        }
        let ids: [Uuid; 3] = ids.try_into().unwrap();
        ids
    }
    fn lane_order(board: &Wise, ids: [Uuid; 3]) -> Vec<usize> {
        let mut order: Vec<(f64, usize)> = ids
            .iter()
            .enumerate()
            .map(|(n, id)| {
                (
                    board
                        .snapshot
                        .issues
                        .iter()
                        .find(|i| i.id == *id)
                        .unwrap()
                        .position,
                    n,
                )
            })
            .collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        order.into_iter().map(|(_, n)| n).collect()
    }

    #[tokio::test]
    async fn dragging_a_card_down_lands_after_the_card_it_is_dropped_on() {
        let (_tmp, mut down) = app();
        let ids = three_cards(&mut down);
        // A onto B: [B, A, C].
        let _ = down.update(Message::DragStart(ids[0]));
        let _ = down.update(Message::LaneEnter(Status::Backlog));
        let _ = down.update(Message::CardEnter(ids[1]));
        down.drag_moved = true;
        let _ = down.update(Message::DragEnd);
        assert_eq!(lane_order(&down, ids), [1, 0, 2]);
        // Then A onto C, the last card: [B, C, A].
        down.busy = false;
        let _ = down.update(Message::DragStart(ids[0]));
        let _ = down.update(Message::LaneEnter(Status::Backlog));
        let _ = down.update(Message::CardEnter(ids[2]));
        down.drag_moved = true;
        let _ = down.update(Message::DragEnd);
        assert_eq!(lane_order(&down, ids), [1, 2, 0]);
    }

    #[tokio::test]
    async fn page_switch_clears_hover_and_destructive_buttons_need_two_clicks() {
        let (_tmp, mut menus) = app();
        let _ = menus.update(Message::Hover("side:Board".into(), true));
        let _ = menus.update(Message::Confirm("rm:Codex:x".into()));
        assert_eq!(menus.confirm.as_deref(), Some("rm:Codex:x"));
        let _ = menus.update(Message::Page(Page::Issues));
        assert!(menus.hover.is_empty() && menus.confirm.is_none());
    }

    #[tokio::test]
    async fn recheck_clears_results_and_picked_paths_fill_the_fields() {
        let (_tmp, mut prefs) = app();
        prefs.services = vec![ServiceStatus {
            provider: Provider::Codex,
            path: None,
            version: String::new(),
            connection: Connection::Connected,
        }];
        let _ = prefs.update(Message::Recheck);
        assert!(
            prefs.services.is_empty() && prefs.rechecking,
            "shows Checking…"
        );
        let _ = prefs.update(Message::Detected(vec![]));
        assert!(!prefs.rechecking && prefs.status.starts_with("Rechecked"));
        let _ = prefs.update(Message::BackupPicked(Some(PathBuf::from("/tmp/x.db"))));
        assert_eq!(prefs.form.backup, "/tmp/x.db");
        let _ = prefs.update(Message::BackupPicked(None));
        assert_eq!(
            prefs.form.backup, "/tmp/x.db",
            "cancelling keeps the old path"
        );
    }

    fn host(host: Host, connection: Connection) -> HostStatus {
        HostStatus {
            host,
            path: (connection != Connection::NotInstalled).then(|| PathBuf::from("/usr/bin/x")),
            version: "x 1".into(),
            connection,
        }
    }

    #[tokio::test]
    async fn host_services_keep_test_results_across_redetection_and_clear_on_recheck() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::HostsDetected(vec![
            host(Host::GitHub, Connection::Detected),
            host(Host::GitLab, Connection::NotInstalled),
        ]));
        let _ = app.update(Message::TestHost(Host::GitHub));
        assert_eq!(app.testing_host, Some(Host::GitHub));
        let _ = app.update(Message::TestHost(Host::GitLab));
        assert_eq!(app.testing_host, Some(Host::GitHub), "one test at a time");
        let _ = app.update(Message::HostTested(host(
            Host::GitHub,
            Connection::Connected,
        )));
        assert_eq!(app.testing_host, None);
        assert_eq!(app.hosts[0].connection, Connection::Connected);

        // A plain re-detection must not erase the finished test...
        let _ = app.update(Message::HostsDetected(vec![
            host(Host::GitHub, Connection::Detected),
            host(Host::GitLab, Connection::NotInstalled),
        ]));
        assert_eq!(app.hosts[0].connection, Connection::Connected);
        // ...but Recheck starts from "Checking…".
        let _ = app.update(Message::Recheck);
        assert!(app.hosts.is_empty() && app.services.is_empty());
    }

    #[tokio::test]
    async fn a_failed_host_test_is_shown_and_sorted_after_github() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::HostTested(host(
            Host::GitLab,
            Connection::Failed("not logged in".into()),
        )));
        let _ = app.update(Message::HostTested(host(
            Host::GitHub,
            Connection::Connected,
        )));
        let order: Vec<_> = app.hosts.iter().map(|h| h.host).collect();
        assert_eq!(order, [Host::GitHub, Host::GitLab]);
        assert_eq!(
            app.hosts[1].connection,
            Connection::Failed("not logged in".into())
        );
    }

    #[tokio::test]
    async fn resource_form_clears_only_after_a_successful_add() {
        let (_tmp, mut app) = app();
        app.engine
            .execute(Command::CreateProject {
                name: "Shop".into(),
                description: String::new(),
                color: String::new(),
            })
            .await
            .unwrap();
        app.snapshot = app.engine.snapshot().await.unwrap();
        app.project = Some(app.snapshot.projects[0].id);

        let _ = app.update(Message::ResourceKind(ResourceKind::GitHub));
        let _ = app.update(Message::Field("res_title", "Repo".into()));
        let _ = app.update(Message::Field("res_location", "nope".into()));
        let _ = app.update(Message::AddResource);
        assert!(app.busy && app.adding_resource);
        let _ = app.update(Message::Applied(Err("GitHub address: bad".into())));
        assert!(!app.adding_resource);
        assert_eq!(
            app.form.resource_title, "Repo",
            "a failed add keeps what was typed"
        );
        assert!(app.error.contains("GitHub address"));

        let _ = app.update(Message::Field("res_location", "acme/shop".into()));
        let _ = app.update(Message::AddResource);
        assert!(app.adding_resource);
        let _ = app.update(Message::Applied(Ok(())));
        assert!(app.form.resource_title.is_empty() && app.form.resource_location.is_empty());
        assert_eq!(
            app.resource_kind,
            ResourceKind::GitHub,
            "the chosen kind stays for the next one"
        );

        let _ = app.update(Message::ResourcePicked(Some(PathBuf::from("/tmp/x"))));
        assert_eq!(app.form.resource_location, "/tmp/x");
        let _ = app.update(Message::ResourcePicked(None));
        assert_eq!(
            app.form.resource_location, "/tmp/x",
            "cancelling the dialog keeps the field"
        );
    }

    #[tokio::test]
    async fn agent_form_keeps_prompt_model_and_provider_skills_when_reselected() {
        let (_tmp, mut app) = app();
        let model = |id: &str| catalog::ModelChoice {
            id: id.into(),
            label: id.into(),
        };
        let skill = |name: &str| catalog::ServiceSkill {
            name: name.into(),
            description: "d".into(),
        };
        let _ = app.update(Message::CatalogLoaded(vec![(
            Provider::Claude,
            vec![model("opus")],
            vec![skill("tdd"), skill("review")],
        )]));
        let _ = app.update(Message::Provider(Provider::Claude));
        let _ = app.update(Message::Model("opus".into()));
        let _ = app.update(Message::ToggleServiceSkill("tdd".into(), true));
        let _ = app.update(Message::ToggleServiceSkill("review".into(), true));
        let _ = app.update(Message::ToggleServiceSkill("review".into(), false));
        let _ = app.update(Message::AgentPrompt(text_editor::Action::Edit(
            text_editor::Edit::Paste(std::sync::Arc::new("Be careful".to_owned())),
        )));
        assert_eq!(app.form.service_skills, ["tdd"]);
        let _ = app.update(Message::ToggleMcpServer("gitnexus".into(), true));
        let _ = app.update(Message::Provider(Provider::Codex));
        assert!(app.form.model.is_empty() && app.form.service_skills.is_empty());
        assert!(app.form.mcp_servers.is_empty());
        let _ = app.update(Message::Provider(Provider::Claude));
        let _ = app.update(Message::Model("opus".into()));
        let _ = app.update(Message::ToggleServiceSkill("tdd".into(), true));
        let _ = app.update(Message::ToggleMcpServer("gitnexus".into(), true));
        let _ = app.update(Message::ToggleMcpServer("figma".into(), true));
        let _ = app.update(Message::ToggleMcpServer("figma".into(), false));

        // What Save would store, written straight to the engine, then picked again.
        let id = Uuid::new_v4();
        app.engine
            .execute(Command::SaveAgent(Agent {
                id,
                name: "R".into(),
                provider: Provider::Claude,
                executable: "claude".into(),
                arguments: vec![],
                model: app.form.model.clone(),
                prompt: app.form.agent_prompt.text().trim().to_owned(),
                service_skills: app.form.service_skills.clone(),
                mcp_servers: app.form.mcp_servers.clone(),
                lean_context: false,
                avatar: Default::default(),
                skill_ids: vec![],
            }))
            .await
            .unwrap();
        app.snapshot = app.engine.snapshot().await.unwrap();
        let _ = app.update(Message::NewAgent);
        assert!(
            app.form.agent_prompt.text().trim().is_empty() && app.form.service_skills.is_empty()
        );
        let _ = app.update(Message::SelectAgent(id));
        assert_eq!(app.form.agent_prompt.text().trim(), "Be careful");
        assert_eq!(app.form.model, "opus");
        assert_eq!(app.form.service_skills, ["tdd"]);
        assert_eq!(app.form.mcp_servers, ["gitnexus"]);
    }

    #[tokio::test]
    async fn prompt_preview_parses_markdown_only_while_shown_and_resets_per_agent() {
        let (_tmp, mut app) = app();
        let _ = app.update(Message::AgentPrompt(text_editor::Action::Edit(
            text_editor::Edit::Paste(std::sync::Arc::new("# Role\n\n- be careful".to_owned())),
        )));
        assert!(
            app.prompt_parsed.is_empty(),
            "nothing is parsed while editing"
        );
        let _ = app.update(Message::PromptPreview(true));
        assert!(!app.prompt_parsed.is_empty());
        let _ = app.update(Message::PromptPreview(false));
        assert!(app.prompt_parsed.is_empty() && !app.prompt_preview);
        let _ = app.update(Message::PromptPreview(true));
        let _ = app.update(Message::NewAgent);
        assert!(
            !app.prompt_preview && app.prompt_parsed.is_empty(),
            "a new agent starts in edit mode"
        );
    }

    #[tokio::test]
    async fn board_sync_page_lives_under_auto_and_rejects_a_bad_time_without_saving() {
        let (_tmp, mut app) = app();
        assert_eq!(Page::BoardSync.section(), Some(Section::Auto));
        assert!(Page::ALL.contains(&Page::BoardSync));
        let project = app.project.unwrap();
        for kind in BoardKind::ALL {
            let _ = app.update(Message::Boards(boards::Msg::Project(
                kind,
                Choice {
                    id: project,
                    label: "Marketing".into(),
                },
            )));
            let _ = app.update(Message::Boards(boards::Msg::Field(
                kind,
                "daily",
                "25:99".into(),
            )));
            let _ = app.update(Message::Boards(boards::Msg::Save(kind)));
            assert!(app.error.contains("HH:MM"), "{}", app.error);
            assert!(!app.busy, "nothing was saved");
            app.error.clear();
            let _ = app.update(Message::Boards(boards::Msg::SyncNow(kind)));
            assert!(
                app.error.contains("Save the connection first"),
                "{}",
                app.error
            );
            app.error.clear();
        }
        let _ = app.update(Message::Page(Page::BoardSync));
        assert_eq!(app.page, Page::BoardSync);
    }

    #[tokio::test]
    async fn disconnecting_a_board_also_removes_its_saved_daily_sync() {
        let (_tmp, mut app) = app();
        let project = app.project.unwrap();
        app.snapshot.boards.push(BoardConnection {
            id: Uuid::new_v4(),
            kind: BoardKind::ClickUp,
            project_id: project,
            scope: String::new(),
            daily_minutes: Some(540),
            enabled: true,
            next_at: None,
            last: None,
        });
        let _ = app.update(Message::Boards(boards::Msg::Disconnected(
            BoardKind::Trello,
            Ok(()),
        )));
        assert!(!app.busy, "no saved Trello connection, nothing to remove");
        let _ = app.update(Message::Boards(boards::Msg::Disconnected(
            BoardKind::ClickUp,
            Ok(()),
        )));
        assert!(app.busy, "the saved ClickUp connection is being removed");
    }

    #[tokio::test]
    async fn runs_default_to_a_git_folder_and_the_user_can_pick_another_place_or_none() {
        let tmp = tempfile::tempdir().unwrap();
        let (git_dir, plain) = (tmp.path().join("repo"), tmp.path().join("media"));
        std::fs::create_dir_all(git_dir.join(".git")).unwrap();
        std::fs::create_dir(&plain).unwrap();
        let engine =
            wise_runtime::Engine::open(tmp.path().join("data"), tokio::runtime::Handle::current())
                .unwrap();
        let (mut app, _) = Wise::boot(engine, crate::tray::TrayState::default(), false);
        app.polling = false;
        let mut project = Project {
            id: Uuid::new_v4(),
            name: "P".into(),
            description: String::new(),
            color: String::new(),
            repository: None,
            resources: vec![],
            created_at: Utc::now(),
        };
        let folder = |title: &str, path: &std::path::Path| Resource {
            id: Uuid::new_v4(),
            title: title.into(),
            kind: ResourceKind::Folder,
            location: path.display().to_string(),
        };
        let (media, code) = (folder("Media", &plain), folder("Code", &git_dir));
        project.resources = vec![media.clone(), code.clone()];
        let id = project.id;
        app.snapshot.projects = vec![project];

        // The first Git folder wins over an earlier plain folder.
        assert_eq!(app.default_place(id), Some(code.id));
        app.snapshot.projects[0].resources.clear();
        assert_eq!(app.default_place(id), None);
    }

    fn booted(tmp: &tempfile::TempDir) -> Wise {
        let engine =
            wise_runtime::Engine::open(tmp.path().join("data"), tokio::runtime::Handle::current())
                .unwrap();
        let (mut app, _) = Wise::boot(engine, crate::tray::TrayState::default(), false);
        app.polling = false;
        app
    }

    #[tokio::test]
    async fn last_results_and_custom_paths_come_back_after_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = booted(&tmp);
        let _ = app.update(Message::ServiceTested(ServiceStatus {
            provider: Provider::Claude,
            path: Some("/opt/claude".into()),
            version: "1.0".into(),
            connection: Connection::Connected,
        }));
        let _ = app.update(Message::PathEdit("glab".into(), " /opt/glab ".into()));
        let _ = app.update(Message::PathSave("glab".into()));
        drop(app);
        let again = booted(&tmp);
        let claude = again.service(Provider::Claude).unwrap();
        assert_eq!(claude.connection, Connection::Connected);
        assert_eq!(claude.path.as_deref(), Some(std::path::Path::new("/opt/claude")));
        assert_eq!(again.prefs.path("glab"), Some("/opt/glab"));
    }

    #[tokio::test]
    async fn labels_toggle_on_the_form_and_the_calendar_sets_clears_and_pages_the_due_date() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = booted(&tmp);
        let _ = app.update(Message::ToggleLabel("bug".into()));
        let _ = app.update(Message::ToggleLabel("docs".into()));
        let _ = app.update(Message::ToggleLabel("bug".into()));
        assert_eq!(app.form.labels, ["docs"]);

        let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let _ = app.update(Message::CalToggle);
        assert!(app.cal_open);
        let _ = app.update(Message::CalPick(day));
        assert!(!app.cal_open, "picking a day closes the calendar");
        assert_eq!(app.due_day(), Some(day));
        assert_eq!(
            app.due_value().unwrap().format("%H:%M:%S").to_string(),
            "23:59:59",
            "a due day lasts until its last second"
        );
        // Opening again shows the chosen month; paging crosses year ends in both directions.
        let _ = app.update(Message::CalToggle);
        assert_eq!(
            app.cal_month,
            chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()
        );
        let _ = app.update(Message::CalMonth(1));
        assert_eq!(
            app.cal_month,
            chrono::NaiveDate::from_ymd_opt(2027, 1, 1).unwrap()
        );
        let _ = app.update(Message::CalMonth(-2));
        assert_eq!(
            app.cal_month,
            chrono::NaiveDate::from_ymd_opt(2026, 11, 1).unwrap()
        );
        let _ = app.update(Message::CalClear);
        assert!(app.form.due.is_empty() && app.due_value().is_none() && !app.cal_open);
    }

    #[tokio::test]
    async fn dropped_files_attach_one_at_a_time_only_while_an_issue_is_open() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = booted(&tmp);
        let (a, b) = (tmp.path().join("a.txt"), tmp.path().join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();

        // No issue open: a drop is ignored.
        let _ = app.update(Message::FileDropped(a.clone()));
        assert!(app.files.is_empty());

        let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
        app.issue = Some(first);
        app.modal_open = true;
        app.busy = true; // a save is in flight, so files wait their turn
        let _ = app.update(Message::FileDropped(a.clone()));
        let _ = app.update(Message::FileDropped(b.clone()));
        assert_eq!(app.files.len(), 2);

        // A folder is refused with a reason and not queued.
        let _ = app.update(Message::FileDropped(tmp.path().to_path_buf()));
        assert_eq!(app.files.len(), 2);
        assert!(app.error.contains("not a file"), "{}", app.error);

        // Opening another issue meanwhile must not redirect files already waiting.
        app.issue = Some(second);
        let _ = app.update(Message::FileDropped(b.clone()));
        let queued: Vec<Uuid> = app.files.iter().map(|(issue, _)| *issue).collect();
        assert_eq!(queued, [first, first, second]);

        // Each finished save starts the next file, in order, for its own issue.
        let _ = app.update(Message::Applied(Ok(())));
        assert_eq!(app.files.len(), 2, "the first file is now being attached");
        assert_eq!(app.files.front().map(|f| f.0), Some(first));
        assert!(app.busy);
        // A failure drops the rest and says how many were lost.
        let _ = app.update(Message::Applied(Err("disk full".into())));
        assert!(app.files.is_empty());
        assert_eq!(app.error, "disk full (2 queued file(s) were not attached)");
    }

    #[tokio::test]
    async fn hovering_files_highlights_the_drop_zone_only_with_an_issue_open() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = booted(&tmp);
        let id = iced::window::Id::unique();
        let _ = app.update(Message::Window(
            id,
            iced::window::Event::FileHovered("/x".into()),
        ));
        assert!(!app.drop_hover);
        app.issue = Some(Uuid::new_v4());
        app.modal_open = true;
        let _ = app.update(Message::Window(
            id,
            iced::window::Event::FileHovered("/x".into()),
        ));
        assert!(app.drop_hover);
        let _ = app.update(Message::Window(id, iced::window::Event::FilesHoveredLeft));
        assert!(!app.drop_hover);
    }

    #[tokio::test]
    async fn manage_labels_leads_to_the_board_settings_tab() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = booted(&tmp);
        let _ = app.update(Message::OpenBoardSettings);
        assert_eq!(app.page, Page::Settings);
        assert_eq!(app.settings_tab, SettingsTab::Board);
    }

    fn esc() -> Message {
        Message::Key(
            keyboard::Key::Named(keyboard::key::Named::Escape),
            keyboard::Modifiers::empty(),
        )
    }

    #[tokio::test]
    async fn the_mcp_page_filters_by_service_and_adds_through_a_modal_that_closes_only_on_success()
    {
        let (_tmp, mut app) = app();
        app.page = Page::Mcp;
        let _ = app.update(Message::McpFilter(Some(Provider::Codex)));
        assert_eq!(app.mcp_filter, Some(Provider::Codex));
        let _ = app.update(Message::McpFilter(None));
        assert_eq!(app.mcp_filter, None, "All shows every service");

        let _ = app.update(Message::OpenMcpModal);
        assert!(app.modal_open && app.modal_kind == ModalKind::Mcp);
        // A file dropped on the window must not attach to the issue that happens to be selected.
        app.issue = Some(app.snapshot.issues[0].id);
        let _ = app.update(Message::FileDropped(PathBuf::from("/tmp/x.txt")));
        assert!(app.files.is_empty());
        // Esc closes only the modal.
        app.search = "keep me".into();
        let _ = app.update(esc());
        assert!(!app.modal_open && app.search == "keep me");

        let _ = app.update(Message::OpenMcpModal);
        app.form.mcp_name = "docs".into();
        let _ = app.update(Message::ManageDone(Err("no such tool".into()), true));
        assert!(app.modal_open, "a failed add keeps the form open");
        assert_eq!(app.error, "no such tool");
        assert_eq!(app.form.mcp_name, "docs");
        let _ = app.update(Message::ManageDone(Ok("added".into()), true));
        assert!(!app.modal_open && app.form.mcp_name.is_empty());

        // The issue modal afterwards shows an issue again, not the MCP form.
        let id = app.snapshot.issues[0].id;
        let _ = app.update(Message::OpenIssue(id));
        assert!(app.modal_open && app.modal_kind == ModalKind::Issue);
    }

    #[tokio::test]
    async fn the_skills_page_lists_service_skills_read_only_and_edits_only_custom_ones() {
        let (_tmp, mut app) = app();
        app.catalog = vec![(
            Provider::Claude,
            vec![],
            vec![catalog::ServiceSkill {
                name: "plan".into(),
                description: "Plans work".into(),
            }],
        )];
        let _ = app.update(Message::SkillScopeChoice(SkillScope::Service(
            Provider::Claude,
        )));
        assert_eq!(app.skill_scope, SkillScope::Service(Provider::Claude));
        let _ = app.update(Message::ViewServiceSkill(Provider::Claude, "plan".into()));
        assert!(app.viewing_skill.is_some() && app.skill.is_none());
        let _ = app.view();

        // Picking a custom skill, or starting a new one, leaves the read-only view.
        app.snapshot.skills.push(Skill {
            id: Uuid::new_v4(),
            name: "Mine".into(),
            instructions: "# Mine\n- step".into(),
        });
        let mine = app.snapshot.skills[0].id;
        let _ = app.update(Message::SelectSkill(mine));
        assert!(app.viewing_skill.is_none() && app.skill == Some(mine));
        let _ = app.update(Message::SkillPreview(true));
        assert!(app.skill_preview && !app.skill_parsed.is_empty());
        let _ = app.update(Message::NewSkill);
        assert!(
            !app.skill_preview && app.skill_parsed.is_empty(),
            "preview resets"
        );
        let _ = app.update(Message::SelectSkill(mine));
        assert!(!app.skill_preview);
    }

    #[test]
    fn a_markdown_file_becomes_a_skill_with_its_front_matter_name_or_its_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let with = dir.path().join("a.md");
        std::fs::write(
            &with,
            "---\nname: \"Reviewer\"\ndescription: x\n---\n# Body\ntext",
        )
        .unwrap();
        assert_eq!(
            read_skill_file(&with).unwrap(),
            ("Reviewer".to_owned(), "# Body\ntext".to_owned())
        );
        let plain = dir.path().join("my-notes.md");
        std::fs::write(&plain, "just text").unwrap();
        assert_eq!(
            read_skill_file(&plain).unwrap(),
            ("my-notes".to_owned(), "just text".to_owned())
        );
        let big = dir.path().join("big.md");
        std::fs::write(&big, vec![b'a'; 300 * 1024]).unwrap();
        assert!(read_skill_file(&big).is_err());
        let binary = dir.path().join("b.md");
        std::fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_skill_file(&binary).is_err());
        assert!(read_skill_file(&dir.path().join("missing.md")).is_err());
    }

    #[tokio::test]
    async fn importing_a_skill_fills_the_form_and_a_failure_changes_nothing() {
        let (_tmp, mut app) = app();
        app.form.name = "keep".into();
        let _ = app.update(Message::SkillImported(Some(Err("too big".into()))));
        assert_eq!(
            (app.error.as_str(), app.form.name.as_str()),
            ("too big", "keep")
        );
        let _ = app.update(Message::SkillImported(None));
        assert_eq!(app.form.name, "keep", "cancelling the dialog does nothing");
        let _ = app.update(Message::SkillImported(Some(Ok((
            "Imp".into(),
            "# T".into(),
        )))));
        assert_eq!(app.form.name, "Imp");
        assert_eq!(app.form.body.text().trim(), "# T");
        assert!(
            app.skill.is_none(),
            "saved as a new skill, never over another"
        );
    }

    #[tokio::test]
    async fn cards_show_how_a_subtask_and_its_parent_relate() {
        let (_tmp, mut app) = app();
        let parent = app.snapshot.issues[0].clone();
        let mut child = parent.clone();
        child.id = Uuid::new_v4();
        child.number = parent.number + 100;
        child.title = "Child".into();
        child.parent_id = Some(parent.id);
        child.status = Status::Done;
        app.snapshot.issues.push(child.clone());
        assert_eq!(
            app.relation_line(&child).unwrap(),
            format!(
                "↳ WISE-{} {}",
                parent.number,
                parent.title.chars().take(24).collect::<String>()
                    + if parent.title.chars().count() > 24 {
                        "…"
                    } else {
                        ""
                    }
            )
        );
        assert_eq!(app.relation_line(&parent).unwrap(), "1 subtask · 1 done");
        // An imported subtask whose parent is not mine says so instead of showing nothing.
        let mut orphan = child.clone();
        orphan.id = Uuid::new_v4();
        orphan.parent_id = None;
        orphan.external = Some(ExternalRef {
            source: BoardKind::ClickUp,
            id: "x".into(),
            url: String::new(),
            remote_hash: String::new(),
            parent: Some("p".into()),
        });
        assert_eq!(
            app.relation_line(&orphan).unwrap(),
            "↳ subtask of another task"
        );
        // The modal of each builds: parent with its subtasks card, child with its parent card.
        app.issue = Some(parent.id);
        let _ = app.issue_detail();
        app.issue = Some(child.id);
        let _ = app.issue_detail();
        app.issue = Some(orphan.id);
        app.snapshot.issues.push(orphan);
        let _ = app.issue_detail();
    }

    #[tokio::test]
    async fn adding_a_subtask_needs_an_open_issue_a_title_and_clears_the_field() {
        let (_tmp, mut app) = app();
        app.form.subtask = "  ".into();
        app.issue = Some(app.snapshot.issues[0].id);
        let _ = app.update(Message::AddSubtask);
        assert!(!app.busy, "a blank title does nothing");
        app.form.subtask = "Write tests".into();
        let _ = app.update(Message::AddSubtask);
        assert!(app.busy && app.form.subtask.is_empty());
        let other = app.snapshot.issues[0].id;
        app.busy = false;
        app.form.subtask = "typed".into();
        let _ = app.update(Message::SelectIssue(other));
        assert!(
            app.form.subtask.is_empty(),
            "switching issues drops a half-typed title"
        );
    }
}
