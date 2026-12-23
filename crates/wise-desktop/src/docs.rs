//! Documents: the Markdown notes of an Obsidian vault, one group per project and per folder.
//! A vault is a plain folder, so notes are read and written directly and Obsidian sees them.
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::workflows_view::node_style;
use crate::*;
use iced::widget::{column, row};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::result::Result;
use std::time::SystemTime;

/// The preference that overrides the vault Obsidian has open.
const PREF: &str = "obsidian";
// shortcut: a vault is listed up to this size; page or index it if one outgrows them.
const MAX_NOTES: usize = 2000;
/// The window width from which the cards sit two to a line.
const TWO_COLUMNS: f32 = 860.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub path: PathBuf,
    pub title: String,
    /// The folder under the vault's top level; empty for notes at the root.
    pub group: String,
    pub modified: SystemTime,
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    /// Every top-level folder, sorted.
    pub folders: Vec<String>,
    /// Newest first.
    pub notes: Vec<Note>,
}

#[derive(Debug, Default)]
pub struct State {
    vault: Option<PathBuf>,
    library: Library,
    /// `None` shows every note; an empty name is the vault's root.
    group: Option<String>,
    title: String,
    folder: String,
    query: String,
    /// Where the new document goes; empty is the vault's root.
    target: String,
    synced: Option<chrono::DateTime<chrono::Local>>,
    /// Whether the Obsidian app itself is on this computer; `None` until checked.
    app: Option<bool>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(PathBuf, Library),
    Sync,
    Check,
    AppChecked(bool),
    AutomaticVault,
    Group(Option<String>),
    Title(String),
    Query(String),
    New,
    Target(String),
    Create,
    Folder(String),
    OpenInObsidian(PathBuf),
    PickVault,
    VaultPicked(Option<PathBuf>),
}

/// The vault Obsidian has open, from its own settings file.
fn vault_in(json: &str) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let vaults = value["vaults"].as_object()?;
    vaults
        .values()
        .max_by_key(|v| (v["open"].as_bool().unwrap_or(false), v["ts"].as_i64()))
        .and_then(|v| v["path"].as_str())
        .map(PathBuf::from)
}

fn detect_vault() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [
        ".config/obsidian/obsidian.json",
        ".var/app/md.obsidian.Obsidian/config/obsidian/obsidian.json",
        "snap/obsidian/current/.config/obsidian/obsidian.json",
        "Library/Application Support/obsidian/obsidian.json",
    ]
    .iter()
    .find_map(|p| vault_in(&std::fs::read_to_string(home.join(p)).ok()?))
    .filter(|v| v.is_dir())
}

/// Whether something on this computer opens `obsidian://` links.
fn app_installed() -> bool {
    if cfg!(target_os = "linux") {
        std::process::Command::new("xdg-mime")
            .args(["query", "default", "x-scheme-handler/obsidian"])
            .output()
            .is_ok_and(|o| !o.stdout.trim_ascii().is_empty())
    } else if cfg!(target_os = "macos") {
        Path::new("/Applications/Obsidian.app").exists()
    } else {
        std::env::var_os("LOCALAPPDATA").is_some_and(|d| {
            Path::new(&d)
                .join("Programs/Obsidian/Obsidian.exe")
                .exists()
        })
    }
}

/// A name usable as one folder or file: no path parts, not hidden.
fn safe_name(name: &str) -> Result<String, String> {
    let name: String = name
        .trim()
        .chars()
        .map(|c| {
            if "/\\:*?\"<>|#^[]".contains(c) || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim_start_matches('.').trim();
    if name.is_empty() {
        return Err("Type a name first".into());
    }
    Ok(name.into())
}

fn scan(dir: &Path, group: &str, library: &mut Library) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Symlinks are neither, so a link can never lead the scan out of the vault or in circles.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if name.starts_with('.') || library.notes.len() >= MAX_NOTES {
            continue;
        }
        if kind.is_dir() {
            if group.is_empty() {
                library.folders.push(name.clone());
                scan(&entry.path(), &name, library);
            } else {
                scan(&entry.path(), group, library);
            }
        } else if kind.is_file()
            && let Some(title) = name.strip_suffix(".md")
        {
            library.notes.push(Note {
                path: entry.path(),
                title: title.into(),
                group: group.into(),
                modified: entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH),
            });
        }
    }
}

fn library(vault: &Path) -> Library {
    let mut library = Library::default();
    scan(vault, "", &mut library);
    library.folders.sort_by_key(|f| f.to_lowercase());
    library.notes.sort_by_key(|n| std::cmp::Reverse(n.modified));
    library
}

/// A new note titled `title` in the `group` folder; an existing note is never overwritten.
fn create(vault: &Path, group: &str, title: &str) -> Result<PathBuf, String> {
    let title = safe_name(title)?;
    let folder = if group.is_empty() {
        vault.to_owned()
    } else {
        vault.join(safe_name(group)?)
    };
    std::fs::create_dir_all(&folder).map_err(|e| format!("Could not make the folder: {e}"))?;
    let path = folder.join(format!("{title}.md"));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut f| writeln!(f, "# {title}\n"))
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!("\"{title}\" already exists there"),
            _ => format!("Could not create the document: {e}"),
        })?;
    Ok(path)
}

/// Obsidian's own link for opening a file of a vault it knows.
fn uri(path: &Path) -> String {
    let mut out = String::from("obsidian://open?path=");
    for byte in path.to_string_lossy().bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte.into());
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

impl Wise {
    fn docs_vault(&self) -> Option<PathBuf> {
        self.prefs
            .path(PREF)
            .map(PathBuf::from)
            .or_else(detect_vault)
    }

    /// Reads the vault again, off the interface thread.
    pub(crate) fn docs_opened(&mut self) -> Task<Message> {
        self.docs.vault = self.docs_vault();
        let Some(vault) = self.docs.vault.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                let at = vault.clone();
                let found = tokio::task::spawn_blocking(move || library(&at))
                    .await
                    .unwrap_or_default();
                (vault, found)
            },
            |(vault, found)| Message::Docs(Msg::Loaded(vault, found)),
        )
    }

    /// Looks again for the Obsidian app and the vault, for Settings → Services.
    pub(crate) fn docs_check(&mut self) -> Task<Message> {
        self.docs.app = None;
        let app = Task::perform(
            async {
                tokio::task::spawn_blocking(app_installed)
                    .await
                    .unwrap_or(false)
            },
            |found| Message::Docs(Msg::AppChecked(found)),
        );
        Task::batch([app, self.docs_opened()])
    }

    /// The Obsidian entry of Settings → Services.
    pub(crate) fn obsidian_service(&self) -> Element<'_, Message> {
        let vault = self.docs.vault.as_ref().filter(|v| v.is_dir());
        let (label, level) = match (vault, self.docs.app) {
            (_, None) => ("Checking…", Tone::Neutral),
            (Some(_), Some(true)) => ("Connected", Tone::Good),
            (Some(_), Some(false)) => ("Vault found, app not found", Tone::Warn),
            (None, Some(_)) => ("No vault found", Tone::Bad),
        };
        let head = row![
            tone("●".into(), level).size(13),
            text("Obsidian").size(17).font(BOLD),
            tone(label.into(), level).size(13),
            iced::widget::Space::new().width(Fill),
            button("Check")
                .on_press(Message::Docs(Msg::Check))
                .padding([6, 14])
                .style(secondary),
        ]
        .spacing(8)
        .align_y(iced::Center);
        let detail = match &self.docs.vault {
            Some(path) if vault.is_some() => format!(
                "{}  {} documents",
                path.display(),
                self.docs.library.notes.len()
            ),
            Some(path) => format!("The folder {} is not there.", path.display()),
            None => "Open a vault in Obsidian once, or choose its folder here.".into(),
        };
        let mut buttons = row![
            button("Choose vault")
                .on_press(Message::Docs(Msg::PickVault))
                .padding([6, 12])
                .style(outline)
        ]
        .spacing(8);
        if self.prefs.path(PREF).is_some() {
            buttons = buttons.push(
                button("Find automatically")
                    .on_press(Message::Docs(Msg::AutomaticVault))
                    .padding([6, 12])
                    .style(outline),
            );
        }
        container(
            column![
                head,
                text(detail)
                    .size(12)
                    .font(iced::Font::MONOSPACE)
                    .style(muted_text),
                buttons
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Fill)
        .style(card)
        .into()
    }

    /// Takes in what a scan found: deleted notes and folders drop out of view.
    fn docs_loaded(&mut self, library: Library) {
        if let Some(group) = &self.docs.group
            && !group.is_empty()
            && !library.folders.contains(group)
            && !self
                .snapshot
                .projects
                .iter()
                .any(|p| safe_name(&p.name).as_ref() == Ok(group))
        {
            self.docs.group = None;
        }
        self.docs.library = library;
        self.docs.synced = Some(chrono::Local::now());
    }

    pub(crate) fn docs_update(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            // A late answer for a vault that has since been changed is dropped.
            Msg::Loaded(vault, library) if self.docs.vault.as_ref() == Some(&vault) => {
                self.docs_loaded(library);
            }
            Msg::Loaded(..) => {}
            Msg::Sync => return self.docs_opened(),
            Msg::Check => return self.docs_check(),
            Msg::AppChecked(found) => self.docs.app = Some(found),
            Msg::AutomaticVault => {
                self.prefs.set_path(PREF, "");
                if let Err(e) = self.prefs.save(self.engine.root()) {
                    self.error = e;
                }
                self.docs = State::default();
                return self.docs_check();
            }
            Msg::Group(group) => self.docs.group = group,
            Msg::Title(title) => self.docs.title = title,
            Msg::Query(query) => self.docs.query = query,
            Msg::New => {
                // Starts in the group being looked at.
                self.docs.target = self.docs.group.clone().unwrap_or_default();
                self.docs.title.clear();
                self.docs.folder.clear();
                self.error.clear();
                self.open_modal(ModalKind::Document);
            }
            Msg::Target(target) => self.docs.target = target,
            Msg::Folder(folder) => self.docs.folder = folder,
            Msg::Create => {
                let Some(vault) = self.docs.vault.clone() else {
                    return Task::none();
                };
                // A typed folder wins over the picked one.
                let group = if self.docs.folder.trim().is_empty() {
                    Ok(self.docs.target.clone())
                } else {
                    safe_name(&self.docs.folder)
                };
                match group.and_then(|g| create(&vault, &g, &self.docs.title).map(|_| g)) {
                    Ok(group) => {
                        self.error.clear();
                        self.close_modal();
                        // Show where it went.
                        self.docs.group = Some(group);
                        self.docs.query.clear();
                        return self.docs_opened();
                    }
                    Err(e) => self.error = e,
                }
            }
            Msg::OpenInObsidian(path) => {
                let program = if cfg!(target_os = "macos") {
                    "open"
                } else if cfg!(target_os = "windows") {
                    "explorer"
                } else {
                    "xdg-open"
                };
                match std::process::Command::new(program).arg(uri(&path)).spawn() {
                    Ok(mut child) => {
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                    }
                    Err(e) => self.error = format!("Could not open Obsidian: {e}"),
                }
            }
            Msg::PickVault => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Choose your Obsidian vault folder")
                            .pick_folder()
                            .await
                            .map(|f| f.path().to_owned())
                    },
                    |path| Message::Docs(Msg::VaultPicked(path)),
                );
            }
            Msg::VaultPicked(Some(path)) => {
                self.prefs.set_path(PREF, &path.to_string_lossy());
                if let Err(e) = self.prefs.save(self.engine.root()) {
                    self.error = e;
                }
                self.docs = State::default();
                return self.docs_check();
            }
            Msg::VaultPicked(None) => {}
        }
        Task::none()
    }

    pub(crate) fn docs_page(&self) -> Element<'_, Message> {
        let Some(vault) = &self.docs.vault else {
            return column![
                text("Documents").size(22),
                text("No Obsidian vault was found. Choose the folder that holds your notes.")
                    .style(muted_text),
                button("Choose vault")
                    .on_press(Message::Docs(Msg::PickVault))
                    .padding([8, 14])
                    .style(primary),
            ]
            .spacing(12)
            .into();
        };
        let library = &self.docs.library;
        let synced = self.docs.synced.map_or_else(String::new, |at| {
            format!(" · synced {}", at.format("%H:%M:%S"))
        });
        let header = row![
            container(text(icon::DOCUMENT.to_string()).font(ICON_FONT).size(18))
                .center(42)
                .style(|t: &Theme| surface(t, tokens(t).hover, 10.0)),
            column![
                text("Documents").size(20),
                text(format!("Notes in {}", vault.display()))
                    .size(13)
                    .style(muted_text),
                text(format!("{} documents{synced}", library.notes.len()))
                    .size(11)
                    .style(muted_text),
            ]
            .spacing(3)
            .width(Fill),
            button("Sync now")
                .on_press(Message::Docs(Msg::Sync))
                .padding([8, 14])
                .style(outline),
            button("Choose vault")
                .on_press(Message::Docs(Msg::PickVault))
                .padding([8, 14])
                .style(outline),
            button("+ New document")
                .on_press(Message::Docs(Msg::New))
                .padding([8, 14])
                .style(primary),
        ]
        .spacing(12);

        // Projects first, each with its own folder even before it has a note; then the rest.
        let projects: Vec<String> = self
            .snapshot
            .projects
            .iter()
            .filter_map(|p| safe_name(&p.name).ok())
            .collect();
        let chip = |label: String, value: Option<String>| {
            let count = library
                .notes
                .iter()
                .filter(|n| value.as_ref().is_none_or(|g| *g == n.group))
                .count();
            let style = node_style(self.docs.group == value);
            button(
                row![
                    text(label).size(12),
                    text(count.to_string()).size(12).style(muted_text),
                ]
                .spacing(6),
            )
            .on_press(Message::Docs(Msg::Group(value)))
            .padding([5, 11])
            .style(style)
        };
        let mut chips = row![chip("All".into(), None)].spacing(6);
        for name in projects
            .iter()
            .chain(library.folders.iter().filter(|f| !projects.contains(f)))
        {
            chips = chips.push(chip(name.clone(), Some(name.clone())));
        }
        chips = chips.push(chip("Vault root".into(), Some(String::new())));
        let filters = row![
            text_input("Search documents", &self.docs.query)
                .on_input(|v| Message::Docs(Msg::Query(v)))
                .padding([8, 12])
                .width(260)
                .style(input_style),
            container(chips.wrap()).align_right(Fill),
        ]
        .spacing(12)
        .align_y(iced::Center);
        let panel = column![header, filters].spacing(14);

        let body = self.note_grid();
        container(panel.push(body))
            .padding(20)
            .width(Fill)
            .height(Fill)
            .style(|t: &Theme| surface(t, tokens(t).raised, 20.0))
            .into()
    }

    /// The "New document" dialog: a title and where the document goes.
    pub(crate) fn docs_modal_body(&self) -> Element<'_, Message> {
        let projects: Vec<String> = self
            .snapshot
            .projects
            .iter()
            .filter_map(|p| safe_name(&p.name).ok())
            .collect();
        let place = |label: String, value: String| {
            let style = node_style(self.docs.target == value);
            button(text(label).size(13))
                .on_press(Message::Docs(Msg::Target(value)))
                .padding([6, 12])
                .style(style)
        };
        let group = |names: Vec<&String>| {
            let mut line = row![].spacing(6);
            for name in names {
                line = line.push(place(name.clone(), name.clone()));
            }
            line.wrap()
        };
        let others: Vec<&String> = self
            .docs
            .library
            .folders
            .iter()
            .filter(|f| !projects.contains(f))
            .collect();
        let heading = |label| text(label).size(11).style(muted_text);
        let mut body = column![
            text("New document").size(20),
            text_input("Title", &self.docs.title)
                .on_input(|v| Message::Docs(Msg::Title(v)))
                .on_submit(Message::Docs(Msg::Create))
                .padding([8, 12])
                .style(input_style),
            heading("SAVE IN"),
            place("Vault root".into(), String::new()),
        ]
        .spacing(10);
        if !projects.is_empty() {
            body = body
                .push(heading("PROJECTS"))
                .push(group(projects.iter().collect()));
        }
        if !others.is_empty() {
            body = body.push(heading("OTHER FOLDERS")).push(group(others));
        }
        body.push(
            text_input("Or type a new folder name", &self.docs.folder)
                .on_input(|v| Message::Docs(Msg::Folder(v)))
                .on_submit(Message::Docs(Msg::Create))
                .padding([8, 12])
                .style(input_style),
        )
        .push(
            row![
                iced::widget::Space::new().width(Fill),
                button("Cancel")
                    .on_press(Message::CloseModal)
                    .padding([8, 14])
                    .style(outline),
                button("Create")
                    .on_press(Message::Docs(Msg::Create))
                    .padding([8, 16])
                    .style(primary),
            ]
            .spacing(8),
        )
        .into()
    }

    /// The documents of the chosen group that match the search, as cards.
    fn note_grid(&self) -> Element<'_, Message> {
        let query = self.docs.query.trim().to_lowercase();
        let shown: Vec<&Note> = self
            .docs
            .library
            .notes
            .iter()
            .filter(|n| self.docs.group.as_ref().is_none_or(|g| *g == n.group))
            .filter(|n| n.title.to_lowercase().contains(&query))
            .collect();
        let columns = if self.win_width >= TWO_COLUMNS { 2 } else { 1 };
        let mut grid = column![].spacing(10);
        for pair in shown.chunks(columns) {
            let mut line = row![].spacing(10);
            for note in pair {
                line = line.push(self.note_card(note));
            }
            // An odd last card keeps the width of the others.
            for _ in pair.len()..columns {
                line = line.push(iced::widget::Space::new().width(Fill));
            }
            grid = grid.push(line);
        }
        if shown.is_empty() {
            grid = grid.push(text("No documents here yet.").size(13).style(muted_text));
        }
        column![
            scrollable(grid.padding(iced::Padding {
                right: 10.0,
                ..Default::default()
            }))
            .height(Fill),
            text(format!(
                "Showing {} of {} documents.",
                shown.len(),
                self.docs.library.notes.len()
            ))
            .size(11)
            .style(muted_text),
        ]
        .spacing(10)
        .height(Fill)
        .into()
    }

    fn note_card<'a>(&'a self, note: &'a Note) -> Element<'a, Message> {
        let group = if note.group.is_empty() {
            "Vault root"
        } else {
            &note.group
        };
        let color = label_color(group);
        let initials = wise_domain::Avatar {
            character: String::new(),
            color: PROJECT_COLORS
                .iter()
                .find(|hex| hex_color(hex) == color)
                .map_or_else(String::new, |hex| (*hex).into()),
        };
        let at = chrono::DateTime::<chrono::Local>::from(note.modified);
        let head = row![
            face(&note.title, &initials, 36.0),
            column![
                text(&note.title)
                    .size(14)
                    .font(BOLD)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
                text(format!("Edited {}", at.format("%b %-d, %H:%M")))
                    .size(12)
                    .style(muted_text),
            ]
            .spacing(3)
            .width(Fill),
        ]
        .spacing(10);
        let chip = container(text(group).size(11).color(color))
            .padding([3, 9])
            .style(move |_: &Theme| container::Style {
                background: Some(color.scale_alpha(0.14).into()),
                border: iced::border::rounded(7),
                ..Default::default()
            });
        let foot = row![
            text("GROUP").size(10).style(muted_text),
            chip,
            iced::widget::Space::new().width(Fill),
            button(text("Open in Obsidian").size(12))
                .on_press(Message::Docs(Msg::OpenInObsidian(note.path.clone())))
                .padding([5, 12])
                .style(outline),
        ]
        .spacing(8)
        .align_y(iced::Center);
        container(column![head, foot].spacing(14))
            .padding(14)
            .width(Fill)
            .style(|t: &Theme| surface(t, tokens(t).canvas, 14.0))
            .into()
    }
}

fn surface(t: &Theme, fill: Color, radius: f32) -> container::Style {
    container::Style {
        background: Some(fill.into()),
        border: iced::Border {
            color: tokens(t).border,
            width: 1.0,
            radius: radius.into(),
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_note_deleted_outside_wise_leaves_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path().join("vault");
        create(&vault, "Meetings", "Standup").unwrap();
        let engine =
            Engine::open(dir.path().join("data"), tokio::runtime::Handle::current()).unwrap();
        let (mut app, _) = Wise::boot(engine, tray::TrayState::default(), false);
        app.docs.vault = Some(vault.clone());
        app.docs.group = Some("Meetings".into());
        app.docs_loaded(library(&vault));
        std::fs::remove_dir_all(vault.join("Meetings")).unwrap();
        app.docs_loaded(library(&vault));
        assert!(app.docs.library.notes.is_empty());
        assert!(app.docs.group.is_none());
        assert!(app.error.is_empty(), "{}", app.error);
    }

    #[test]
    fn the_open_vault_is_picked_and_notes_are_grouped_by_folder_and_never_overwritten() {
        let json =
            r#"{"vaults":{"a":{"path":"/old","ts":9},"b":{"path":"/now","ts":1,"open":true}}}"#;
        assert_eq!(vault_in(json), Some(PathBuf::from("/now")));

        let dir = tempfile::tempdir().unwrap();
        let vault = dir.path();
        let note = create(vault, "Saleadoo", "../Plan: v1").unwrap();
        assert_eq!(note, vault.join("Saleadoo/-Plan- v1.md"));
        std::fs::write(&note, "kept").unwrap();
        assert!(create(vault, "Saleadoo", "../Plan: v1").is_err());
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "kept");
        create(vault, "", "Index").unwrap();
        std::fs::create_dir(vault.join(".obsidian")).unwrap();
        std::fs::write(vault.join(".obsidian/hidden.md"), "").unwrap();

        let found = library(vault);
        assert_eq!(found.folders, ["Saleadoo"]);
        let mut groups: Vec<&str> = found.notes.iter().map(|n| n.group.as_str()).collect();
        groups.sort_unstable();
        assert_eq!(groups, ["", "Saleadoo"]);
        assert_eq!(
            uri(Path::new("/v/a b&.md")),
            "obsidian://open?path=%2Fv%2Fa%20b%26.md"
        );
    }
}
