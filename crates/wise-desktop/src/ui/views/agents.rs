//! The agents view.
use crate::ui::components::*;
use crate::*;
use iced::widget::{column, row};

impl Wise {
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
                Message::TestService(provider),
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
                Message::TestHost(host),
            ));
        }
        page = page.push(self.boards_services());
        scrollable(page.padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Fill)
        .into()
    }
    pub(crate) fn agents_view(&self) -> Element<'_, Message> {
        let mut list = column![button("+ New agent").on_press(Message::NewAgent).padding([8, 16]).style(primary)].spacing(12);
        for agent in &self.snapshot.agents {
            list = list.push(
                button(text(format!("{}\n{}", agent.name, agent.provider)))
                    .on_press(Message::SelectAgent(agent.id))
                    .width(Fill)
                    .style(outline),
            );
        }
        let capability = self.provider.capabilities();
        let mut editor = column![
            text("Agent configuration").size(22),
            self.field("Agent name", &self.form.name, "name"),
            pick_list(connect::SERVICES, Some(self.provider), Message::Provider).padding([8, 14]).style(picker_style).menu_style(picker_menu),
            self.service_line(self.provider),
            self.field(
                "Executable name or absolute path",
                &self.form.executable,
                "executable"
            ),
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
        editor=editor.push(button("Save agent").on_press(Message::SaveAgent).padding([8, 16]).style(primary)).push(text("Authenticate providers with their own CLI. Wise does not store provider credentials.").size(12));
        row![
            scrollable(list).width(240),
            scrollable(editor.padding(iced::Padding {
                right: 16.0,
                ..Default::default()
            }))
            .width(Fill)
        ]
        .spacing(24)
        .height(Fill)
        .into()
    }
}
