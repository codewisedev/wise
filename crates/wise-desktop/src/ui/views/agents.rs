//! The agents view.
use crate::ui::components::*;
use crate::workflows_view::node_style;
use crate::*;
use iced::widget::{column, row};

impl Wise {
    /// The ten characters in the chosen colour; "Initials" for plain letters, all in the chosen colour.
    fn avatar_picker(&self) -> Element<'_, Message> {
        let avatar = &self.form.avatar;
        let color = if avatar.color.is_empty() {
            PROJECT_COLORS[0]
        } else {
            &avatar.color
        };
        let choice = |character: &'static str, picture: Element<'static, Message>, label| {
            let selected = avatar.character == character;
            button(
                column![picture, text(label).size(11)]
                    .spacing(4)
                    .align_x(iced::Center),
            )
            .on_press(Message::AvatarCharacter(character))
            .padding(6)
            .style(node_style(selected))
        };
        let mut all = row![choice(
            "",
            face(
                &self.form.name,
                &wise_domain::Avatar {
                    character: String::new(),
                    color: avatar.color.clone(),
                },
                44.0
            ),
            "Initials"
        )]
        .spacing(8);
        for character in crate::avatar::CHARACTERS {
            let shown = wise_domain::Avatar {
                character: character.into(),
                color: color.into(),
            };
            all = all.push(choice(character, face(character, &shown, 44.0), character));
        }
        column![
            text("Avatar").size(13),
            all.wrap(),
            swatches(&avatar.color, Message::AvatarColor),
        ]
        .spacing(8)
        .into()
    }

    pub(crate) fn service_line(&self, provider: Provider) -> Element<'_, Message> {
        let (label, level) = match self.service(provider).map(|s| &s.connection) {
            Some(Connection::Connected) => ("Detected and connected", Tone::Good),
            Some(Connection::Detected) => {
                ("Detected on this computer (not tested yet)", Tone::Warn)
            }
            Some(Connection::Failed(_)) => (
                "Detected, but the connection test failed. See Settings → Services.",
                Tone::Bad,
            ),
            Some(Connection::NotInstalled) => (
                "Not found on this computer. Install it, then recheck in Settings → Services.",
                Tone::Bad,
            ),
            None => ("Checking…", Tone::Neutral),
        };
        tone(label.into(), level).size(12).into()
    }
    /// What a service's path field shows: the unsaved text, else the saved path.
    fn path_text(&self, key: &str) -> &str {
        self.path_drafts
            .get(key)
            .map(String::as_str)
            .or_else(|| self.prefs.path(key))
            .unwrap_or_default()
    }
    fn vscode_card(&self) -> Element<'_, Message> {
        static FOUND: Connection = Connection::Connected;
        static MISSING: Connection = Connection::NotInstalled;
        static SILENT: std::sync::LazyLock<Connection> = std::sync::LazyLock::new(|| {
            Connection::Failed("It did not answer `--version`.".into())
        });
        // `--version` is the whole check: an editor has no sign-in for Wise to test.
        let status = self.editor.as_ref().map(|e| {
            let connection = match (&e.path, e.version.is_empty()) {
                (None, _) => &MISSING,
                (Some(_), true) => &SILENT,
                (Some(_), false) => &FOUND,
            };
            (connection, e.path.as_deref(), e.version.as_str())
        });
        service_card(
            "VS Code".into(),
            "code",
            status,
            String::new(),
            self.editor.is_none(),
            self.editor.is_some(),
            Some(Message::CheckEditor),
            "code",
            self.path_text("code"),
        )
    }
    pub(crate) fn services_view(&self) -> Element<'_, Message> {
        let mut page = column![
            text("Services").size(22),
            text("Wise looks for these command-line tools on this computer and tests each one through your own sign-in.")
                .size(13)
                .style(muted_text),
            button("Recheck")
                .on_press(Message::Recheck)
                .style(outline),
            text("Agents").size(12).font(BOLD).style(muted_text),
            text("The connection test sends a one-word prompt, so it uses a tiny amount of that account's allowance.")
                .size(12)
                .style(muted_text),
        ]
        .spacing(12);
        for provider in connect::SERVICES {
            let status = self.service(provider);
            page = page.push(service_card(
                provider.to_string(),
                provider.executable(),
                status.map(|s| (&s.connection, s.path.as_deref(), s.version.as_str())),
                String::new(),
                self.testing == Some(provider),
                self.testing.is_none(),
                Some(Message::TestService(provider)),
                provider.executable(),
                self.path_text(provider.executable()),
            ));
        }
        page = page
            .push(text("Code hosting").size(12).font(BOLD).style(muted_text))
            .push(
                text("The connection test runs `auth status`: it sends no prompt and spends nothing.")
                    .size(12)
                    .style(muted_text),
            );
        for host in Host::ALL {
            let status = self.hosts.iter().find(|h| h.host == host);
            page = page.push(service_card(
                host.to_string(),
                host.executable(),
                status.map(|s| (&s.connection, s.path.as_deref(), s.version.as_str())),
                format!("To sign in, run `{}` in a terminal.", host.login_hint()),
                self.testing_host == Some(host),
                self.testing_host.is_none(),
                Some(Message::TestHost(host)),
                host.executable(),
                self.path_text(host.executable()),
            ));
        }
        page = page
            .push(text("Documents").size(12).font(BOLD).style(muted_text))
            .push(
                text("Wise reads and writes the notes in your Obsidian vault folder; nothing leaves this computer.")
                    .size(12)
                    .style(muted_text),
            )
            .push(self.obsidian_service());
        page = page
            .push(text("Editors").size(12).font(BOLD).style(muted_text))
            .push(
                text("The check runs `--version`: it shows the program starts, not that you are signed in.")
                    .size(12)
                    .style(muted_text),
            );
        page = page.push(self.vscode_card());
        page = page.push(self.boards_services());
        scrollable(page.padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Fill)
        .into()
    }
    pub(crate) fn agents_view(&self) -> Element<'_, Message> {
        let agents = self.agents();
        let selected = agents.iter().find(|c| Some(c.id) == self.agent).cloned();
        let mut top = row![
            button("+ New agent")
                .on_press(Message::NewAgent)
                .padding([8, 16])
                .style(primary),
            pick_list(agents, selected, |c| Message::SelectAgent(c.id))
                .placeholder("Edit a saved agent")
                .padding([8, 14])
                .style(picker_style)
                .menu_style(picker_menu),
            iced::widget::Space::new().width(Fill),
        ]
        .spacing(12)
        .align_y(iced::Center);
        if let Some(id) = self.agent {
            top = top.push(
                self.confirm_button(
                    "Delete agent",
                    format!("agent-delete-{id}"),
                    Message::DeleteAgent(id),
                )
                .padding([8, 16]),
            );
        }
        top = top.push(
            button("Save agent")
                .on_press(Message::SaveAgent)
                .padding([8, 16])
                .style(primary),
        );
        let capability = self.provider.capabilities();
        let mut editor = column![
            text("Agent configuration").size(22),
            self.field("Agent name", &self.form.name, "name"),
            self.avatar_picker(),
            pick_list(connect::SERVICES, Some(self.provider), Message::Provider)
                .padding([8, 14])
                .style(picker_style)
                .menu_style(picker_menu),
            self.service_line(self.provider),
            self.model_picker(),
            self.prompt_editor(),
            text(format!(
                "Streaming: {} · Resume: {} · Live steering: unsupported",
                capability.streaming, capability.resume
            ))
            .size(12)
        ]
        .spacing(12);
        if matches!(self.provider, Provider::Custom | Provider::Acp) {
            editor = editor.push(self.field(
                "Executable name or absolute path",
                &self.form.executable,
                "executable",
            ));
            editor=editor.push(self.field("Arguments as JSON array, e.g. [\"--print\"]",&self.form.args,"args")).push(text("Custom CLIs receive the prompt on stdin. Configure provider permissions in the CLI itself.").size(12));
        }
        if self.provider == Provider::Claude {
            editor = editor.push(
                column![
                    checkbox(self.form.lean_context)
                        .label("Lean context (fewer tokens)")
                        .on_toggle(Message::LeanContext),
                    text(
                        "Reads only the project's own settings: about 20k input tokens for a short \
                         task instead of about 100k. It skips your user-level plugins, hooks, \
                         global instructions and permission allows, and plugin skills picked below.",
                    )
                    .size(11)
                    .style(muted_text),
                ]
                .spacing(4),
            );
        }
        // Skills and MCP servers share one outlined box so they read as one group.
        editor = editor.push(
            container(
                column![self.skills_picker(), horizontal_rule(1), self.mcp_picker()].spacing(16),
            )
            .padding(16)
            .width(Fill)
            .style(group_box),
        );
        editor = editor.push(
            text("Authenticate providers with their own CLI. Wise does not store provider credentials.")
                .size(12),
        );
        column![
            top,
            scrollable(editor.padding(iced::Padding {
                right: 16.0,
                ..Default::default()
            }))
            .width(Fill)
            .height(Fill)
        ]
        .spacing(16)
        .into()
    }
}
