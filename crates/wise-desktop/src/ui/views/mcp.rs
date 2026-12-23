//! The mcp view.
use crate::ui::components::*;
use crate::*;
use iced::widget::{column, row};

impl Wise {
    /// The add-server form, shown over the page.
    pub(crate) fn mcp_modal_body(&self) -> Element<'_, Message> {
        let ready = !self.managing
            && !self.form.mcp_name.trim().is_empty()
            && !self.form.mcp_target.trim().is_empty();
        column![
            text("Add MCP server").size(22),
            text("Added through the tool's own command; new runs of that service will see it.")
                .size(13)
                .style(muted_text),
            group(
                "Server",
                column![
                    text("Service").size(12).style(muted_text),
                    pick_list(
                        connect::SERVICES,
                        Some(self.mcp_provider),
                        Message::McpProvider
                    )
                    .style(picker_style)
                    .menu_style(picker_menu)
                    .padding([9, 12]),
                    text("Name").size(12).style(muted_text),
                    self.field("e.g. docs", &self.form.mcp_name, "mcp_name"),
                    text("URL or command").size(12).style(muted_text),
                    self.field(
                        "https://… or npx -y some-mcp-server",
                        &self.form.mcp_target,
                        "mcp_target"
                    ),
                ]
                .spacing(8)
                .into()
            ),
            row![
                widget::Space::new().width(Fill),
                button("Cancel")
                    .on_press(Message::CloseModal)
                    .style(outline),
                button(if self.managing {
                    "Adding…"
                } else {
                    "Add server"
                })
                .on_press_maybe(ready.then_some(Message::AddMcp))
                .padding([8, 16])
                .style(primary),
            ]
            .spacing(8),
        ]
        .spacing(14)
        .into()
    }
    pub(crate) fn mcp_view(&self) -> Element<'_, Message> {
        let count = |p: Provider| self.mcp.iter().filter(|s| s.provider == p).count();
        let filters = tab_bar(vec![
            (
                format!("All {}", self.mcp.len()),
                self.mcp_filter.is_none(),
                Message::McpFilter(None),
            ),
            (
                format!("Codex {}", count(Provider::Codex)),
                self.mcp_filter == Some(Provider::Codex),
                Message::McpFilter(Some(Provider::Codex)),
            ),
            (
                format!("Claude Code {}", count(Provider::Claude)),
                self.mcp_filter == Some(Provider::Claude),
                Message::McpFilter(Some(Provider::Claude)),
            ),
        ]);
        let mut page = column![
            row![
                text("MCP servers").size(22),
                widget::Space::new().width(Fill),
                button("+ Add server").on_press(Message::OpenMcpModal).padding([8, 16]).style(primary),
            ]
            .align_y(iced::Center),
            text("Servers set up for Codex and Claude Code on this computer. Changes go through each tool's own command and apply to new runs.")
                .size(13)
                .style(muted_text),
            filters,
        ]
        .spacing(12);
        let shown = |s: &&McpServer| self.mcp_filter.is_none_or(|p| s.provider == p);
        let all = || self.mcp.iter().chain(self.connectors.iter().flatten());
        for server in all().filter(shown) {
            let mut title = row![
                text(&server.name).font(BOLD),
                text(server.provider.to_string()).size(12).style(muted_text)
            ]
            .spacing(8)
            .align_y(iced::Center);
            if !server.enabled {
                title = title.push(tone("disabled".into(), Tone::Warn).size(12));
            }
            let action: Element<'_, Message> = match &server.locked {
                Some(why) => text(why).size(12).style(muted_text).into(),
                None => self
                    .confirm_button(
                        "Remove",
                        format!("rm:{}:{}", server.provider, server.name),
                        Message::RemoveMcp(server.provider, server.name.clone()),
                    )
                    .into(),
            };
            page = page.push(
                container(
                    row![
                        column![
                            title,
                            text(&server.target)
                                .size(12)
                                .font(iced::Font::MONOSPACE)
                                .style(muted_text)
                        ]
                        .spacing(4)
                        .width(Fill),
                        action
                    ]
                    .spacing(16)
                    .align_y(iced::Center),
                )
                .padding(14)
                .width(Fill)
                .style(card),
            );
        }
        if self.connectors.is_none() && self.mcp_filter != Some(Provider::Codex) {
            page = page.push(
                text("Loading claude.ai connectors…")
                    .size(12)
                    .style(muted_text),
            );
        }
        if !all().any(|s| shown(&s)) {
            let note = if !self.manage_loaded.0 {
                "Loading…".to_owned()
            } else {
                match self.mcp_filter {
                    Some(p) => format!("No {p} servers found."),
                    None => "No MCP servers found.".to_owned(),
                }
            };
            page = page.push(text(note).style(muted_text));
        }
        scrollable(page.padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Fill)
        .into()
    }
    pub(crate) fn plugins_view(&self) -> Element<'_, Message> {
        let id = self.form.plugin_id.trim().to_owned();
        let install = row![
            container(self.field(
                "plugin or plugin@marketplace",
                &self.form.plugin_id,
                "plugin_id"
            ))
            .width(Fill),
            button("Install")
                .on_press_maybe(
                    (!self.managing && !id.is_empty())
                        .then(|| Message::PluginDo(PluginAction::Install, id))
                )
                .style(outline),
        ]
        .spacing(8)
        .align_y(iced::Center);
        let mut page = column![
            text("Plugins").size(22),
            text("Claude Code plugins installed on this computer. A plugin runs third-party code, so install only ones you trust. Codex plugins are not managed here.")
                .size(13)
                .style(muted_text),
            install,
        ]
        .spacing(12);
        for plugin in &self.plugins {
            let toggle = if plugin.enabled {
                ("Disable", PluginAction::Disable)
            } else {
                ("Enable", PluginAction::Enable)
            };
            let act = |label: &'static str, action: PluginAction| {
                let message = Message::PluginDo(action, plugin.id.clone());
                if action == PluginAction::Uninstall {
                    return self.confirm_button(label, format!("plugin:{}", plugin.id), message);
                }
                // Enable and Disable undo each other, so they need no confirmation.
                button(label)
                    .on_press_maybe((!self.managing).then_some(message))
                    .style(outline)
            };
            let detail = format!(
                "{} · {} MCP server{}",
                if plugin.version.is_empty() {
                    "unversioned"
                } else {
                    &plugin.version
                },
                plugin.mcp_servers,
                if plugin.mcp_servers == 1 { "" } else { "s" }
            );
            page = page.push(
                container(
                    row![
                        column![
                            row![
                                text(&plugin.id).font(BOLD),
                                if plugin.enabled {
                                    tone("enabled".into(), Tone::Good).size(12)
                                } else {
                                    tone("disabled".into(), Tone::Warn).size(12)
                                }
                            ]
                            .spacing(8),
                            text(detail).size(12).style(muted_text)
                        ]
                        .spacing(4)
                        .width(Fill),
                        act(toggle.0, toggle.1),
                        act("Uninstall", PluginAction::Uninstall),
                    ]
                    .spacing(8)
                    .align_y(iced::Center),
                )
                .padding(14)
                .width(Fill)
                .style(card),
            );
        }
        if self.plugins.is_empty() {
            let note = if self.manage_loaded.1 {
                "No plugins installed."
            } else {
                "Loading…"
            };
            page = page.push(text(note).style(muted_text));
        }
        scrollable(page.padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        }))
        .height(Fill)
        .into()
    }
}
