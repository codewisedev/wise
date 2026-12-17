//! The settings view.
use crate::ui::components::*;
use crate::*;
use iced::widget::{column, row};

impl Wise {
    pub(crate) fn settings(&self) -> Element<'_, Message> {
        let tab = |label: &str, tab: SettingsTab| {
            (
                label.to_owned(),
                self.settings_tab == tab,
                Message::SettingsTab(tab),
            )
        };
        let tabs = tab_bar(vec![
            tab("General", SettingsTab::General),
            tab("Board", SettingsTab::Board),
            tab("Services", SettingsTab::Services),
            tab("Data & backup", SettingsTab::Data),
        ]);
        let body: Element<'_, Message> = match self.settings_tab {
            SettingsTab::General => scrollable(self.settings_general()).height(Fill).into(),
            SettingsTab::Board => scrollable(self.settings_board()).height(Fill).into(),
            SettingsTab::Services => self.services_view(),
            SettingsTab::Data => scrollable(self.settings_data()).height(Fill).into(),
        };
        column![tabs, body].spacing(14).into()
    }
    pub(crate) fn settings_general(&self) -> Element<'_, Message> {
        let settings = &self.snapshot.settings;
        let limit = |value: usize| {
            Message::Execute(Command::SaveSettings(Settings {
                max_parallel_runs: value,
                ..settings.clone()
            }))
        };
        column![
            text("General").size(22),
            group(
                "Appearance",
                setting_row(
                    "Dark mode",
                    "Switch off for the light theme.",
                    toggler(settings.dark_mode).on_toggle(Message::Dark).into()
                )
            ),
            group(
                "System",
                column![
                    setting_row(
                        "Parallel runs",
                        "How many agent runs may work at the same time.",
                        row![
                            button("−")
                                .on_press(limit(settings.max_parallel_runs.saturating_sub(1).max(1)))
                                .style(outline),
                            text(settings.max_parallel_runs.to_string()).width(28).align_x(iced::Center),
                            button("+")
                                .on_press(limit((settings.max_parallel_runs + 1).min(16)))
                                .style(outline),
                        ]
                        .spacing(8)
                        .align_y(iced::Center)
                        .into()
                    ),
                    text("Closing the window keeps Wise in the system tray when a tray is available. Quit stops owned runs.")
                        .size(12)
                        .style(muted_text),
                ]
                .spacing(14)
                .into()
            ),
            group(
                "Notifications",
                setting_row(
                    "Desktop notifications",
                    "Tell me when a run finishes or a schedule is missed.",
                    toggler(settings.notifications)
                        .on_toggle(Message::Notifications)
                        .into()
                )
            ),
        ]
        .spacing(18)
        .into()
    }
    pub(crate) fn settings_data(&self) -> Element<'_, Message> {
        let has_path = !self.form.backup.trim().is_empty();
        column![
            text("Data & backup").size(22),
            group(
                "Location",
                text(format!("{}", self.engine.root().display()))
                    .size(13)
                    .font(iced::Font::MONOSPACE)
                    .into()
            ),
            group(
                "Backup",
                column![
                    text("Save a copy of your projects, issues and run history.")
                        .size(13)
                        .style(muted_text),
                    row![
                        self.field("Where to save the backup", &self.form.backup, "backup"),
                        action_button("Browse…", 110.0, Some(Message::BrowseBackup)),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                    action_button(
                        "Create backup",
                        160.0,
                        has_path.then_some(Message::Backup)
                    ),
                    text("Includes an attachments folder beside the database. Git worktrees and provider-managed sessions remain on this computer.")
                        .size(12)
                        .style(muted_text),
                    text("Restore into a new data directory with: WISE_DATA_DIR=/new/path wise --restore-backup /path/backup.db")
                        .size(12)
                        .style(muted_text),
                ]
                .spacing(12)
                .into()
            ),
            text("No account, server connection, telemetry, or automatic updater.")
                .size(13)
                .style(muted_text),
        ]
        .spacing(18)
        .into()
    }
}
