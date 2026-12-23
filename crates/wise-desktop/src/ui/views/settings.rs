//! The settings view.
use crate::ui::components::*;
use crate::ui::theme::{NAMED, tokens};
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
            tab("Appearance", SettingsTab::Appearance),
            tab("Board", SettingsTab::Board),
            tab("Services", SettingsTab::Services),
            tab("Data & backup", SettingsTab::Data),
        ]);
        let body: Element<'_, Message> = match self.settings_tab {
            SettingsTab::General => scrollable(self.settings_general()).height(Fill).into(),
            SettingsTab::Appearance => scrollable(self.settings_appearance()).height(Fill).into(),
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
    fn settings_appearance(&self) -> Element<'_, Message> {
        let settings = &self.snapshot.settings;
        let wise = |name, dark: bool| {
            let shown = crate::ui::theme::build(dark, ColorTheme::Wise);
            let k = tokens(&shown);
            let colors = [shown.palette().background, k.accent, k.action];
            (name, colors, ColorTheme::Wise, dark)
        };
        let choices = [wise("Wise dark", true), wise("Wise light", false)]
            .into_iter()
            .chain(
                NAMED
                    .iter()
                    .map(|n| (n.name, [n.background, n.main, n.second], n.theme, true)),
            );
        let mut list = column![].spacing(8);
        for (name, colors, color_theme, dark) in choices {
            let picked =
                settings.dark_mode == dark && (!dark || settings.color_theme == color_theme);
            let mut dots = row![].spacing(6);
            for color in colors {
                dots = dots.push(container(widget::Space::new()).width(22).height(22).style(
                    move |t: &Theme| container::Style {
                        background: Some(color.into()),
                        border: iced::Border {
                            color: tokens(t).border,
                            width: 1.0,
                            radius: 11.0.into(),
                        },
                        ..Default::default()
                    },
                ));
            }
            list = list.push(
                button(
                    row![
                        dots,
                        text(name).size(14).width(Fill),
                        text(if picked { "Selected" } else { "" })
                            .size(12)
                            .style(muted_text),
                    ]
                    .spacing(14)
                    .align_y(iced::Center),
                )
                .on_press(Message::Appearance(color_theme, dark))
                .width(Fill)
                .padding([10, 14])
                .style(row_card_style(picked)),
            );
        }
        column![
            text("Appearance").size(22),
            group("Desktop pet", self.settings_pet()),
            group("Theme", list.into())
        ]
        .spacing(18)
        .into()
    }
    fn settings_pet(&self) -> Element<'_, Message> {
        use crate::pet::{Mood, sprite};
        let settings = &self.snapshot.settings;
        let side = sprite::SIZE as u32;
        let mood = if settings.pet {
            Mood::Idle
        } else {
            Mood::Sleeping
        };
        let portrait = widget::image(widget::image::Handle::from_rgba(
            side,
            side,
            sprite::draw(mood, 4, &self.pet_colors()),
        ))
        .width(80)
        .height(80)
        .filter_method(widget::image::FilterMethod::Nearest);
        let mut rows = column![setting_row(
            "Show the pet on the desktop",
            "A small robot that types while a run is active, waves when something needs your approval, and tells you your notifications. Click it to open Wise.",
            toggler(settings.pet).on_toggle(Message::Pet).into()
        )]
        .spacing(14)
        .width(Fill);
        if settings.pet {
            rows = rows
                .push(setting_row(
                    "Keep it when nothing is happening",
                    "Off: it only comes out for active runs, approvals and notifications.",
                    toggler(settings.pet_stays)
                        .on_toggle(Message::PetStays)
                        .into(),
                ))
                .push(setting_row(
                    "Place",
                    "Drag it anywhere; it remembers the spot. Right-click it to hide it.",
                    button("Back to the corner")
                        .on_press(Message::PetHome)
                        .style(outline)
                        .into(),
                ));
        }
        if !self.pet.host.error.is_empty() {
            rows = rows.push(
                text(&self.pet.host.error)
                    .size(12)
                    .style(|t: &Theme| text::Style {
                        color: Some(t.palette().danger),
                    }),
            );
        }
        row![portrait, rows].spacing(18).into()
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
