//! The shell view.
use crate::ui::components::*;
use crate::ui::theme::{RADIUS, tokens};
use crate::*;
use iced::widget::{column, row, stack};

/// Window width (logical px) under which the sidebar shrinks to an icon rail.
pub(crate) const COMPACT_BELOW: f32 = 1000.0;

impl Wise {
    fn compact(&self) -> bool {
        self.win_width < COMPACT_BELOW
    }
    /// A menu button whose hover wash fades in and out; `danger` tints it red.
    pub(crate) fn nav_button<'a>(
        &self,
        key: String,
        content: Element<'a, Message>,
        active: bool,
        danger: bool,
        message: Message,
        (width, padding): (iced::Length, [u16; 2]),
    ) -> Element<'a, Message> {
        let t = self.hover_t(&key);
        mouse_area(
            button(content)
                .on_press(message)
                .width(width)
                .padding(padding)
                .style(move |theme: &Theme, _| nav_style(theme, active, danger, t)),
        )
        .on_enter(Message::Hover(key.clone(), true))
        .on_exit(Message::Hover(key, false))
        .into()
    }
    pub(crate) fn view(&self) -> Element<'_, Message> {
        let body = row![self.sidebar(), vertical_rule(1)].height(Fill);
        let content: Element<'_, Message> = match self.page {
            Page::Overview => self.overview(),
            Page::Projects => self.projects_view(),
            Page::Board => self.board(),
            Page::Issues => self.issues(),
            Page::Runs => self.runs(),
            Page::Agents => self.agents_view(),
            Page::Mcp => self.mcp_view(),
            Page::Plugins => self.plugins_view(),
            Page::Workflows => self.workflows_view(),
            Page::BoardSync => self.boards_page(),
            Page::Skills => self.skills_view(),
            Page::Schedules => self.schedules(),
            Page::Inbox => self.inbox(),
            Page::Settings => self.settings(),
        };
        let error = if self.error.is_empty() {
            text("").size(1)
        } else {
            text(&self.error).color(iced::Color::from_rgb8(255, 135, 135))
        };
        let main = column![
            self.toolbar(),
            horizontal_rule(1),
            container(content).padding(20).height(Fill),
            container(column![error, text(&self.status).size(12).style(muted_text)].spacing(4))
                .padding([4, 20]),
        ]
        .width(Fill);
        let base: Element<'_, Message> = container(
            container(body.push(main))
                .style(panel)
                .width(Fill)
                .height(Fill),
        )
        .padding(6)
        .style(|t: &Theme| container::Style {
            background: Some(tokens(t).canvas.into()),
            ..Default::default()
        })
        .into();
        self.with_overlays(base)
    }
    /// Layers over the page: the issue modal (backdrop fade + slide up) and the dragged card.
    pub(crate) fn with_overlays<'a>(&'a self, base: Element<'a, Message>) -> Element<'a, Message> {
        let mut layers = stack![base];
        if self.modal_open || self.modal_anim.is_animating(self.now) {
            let t = self.modal_anim.interpolate(0.0_f32, 1.0, self.now);
            layers = layers.push(
                mouse_area(
                    container(widget::Space::new())
                        .width(Fill)
                        .height(Fill)
                        .style(move |_: &Theme| container::Style {
                            background: Some(Color::from_rgba(0.0, 0.0, 0.0, 0.55 * t).into()),
                            ..Default::default()
                        }),
                )
                .on_press(Message::CloseModal)
                // Not `None`, so widgets under the backdrop stop reacting to the pointer.
                .interaction(mouse::Interaction::Idle),
            );
            let close = button(text("✕").size(14))
                .on_press(Message::CloseModal)
                .padding([2, 8])
                .style(button::text);
            let mut inner = column![row![widget::Space::new().width(Fill), close]].spacing(8);
            // The page's own error line sits under the backdrop, so repeat it here.
            if !self.error.is_empty() {
                inner = inner.push(text(&self.error).color(Color::from_rgb8(255, 135, 135)));
            }
            let body = match self.modal_kind {
                ModalKind::Issue => self.issue_modal_body(),
                ModalKind::Mcp => self.mcp_modal_body(),
                ModalKind::Project => self.project_modal_body(),
            };
            let panel = container(inner.push(scrollable(body)))
                .padding(20)
                .width(MODAL_WIDTH)
                .max_height(MODAL_MAX_HEIGHT)
                .style(modal_style);
            layers = layers.push(
                container(
                    // Clicks on the panel itself must not reach the backdrop and close it.
                    mouse_area(panel).on_press(Message::Noop),
                )
                .center_x(Fill)
                .center_y(Fill)
                .width(Fill)
                .height(Fill)
                // Extra top padding shifts the centered panel down by half of it,
                // so doubling the slide distance gives a rise of MODAL_SLIDE pixels.
                .padding(iced::Padding {
                    top: 32.0 + 2.0 * MODAL_SLIDE * (1.0 - t),
                    bottom: 32.0,
                    ..Default::default()
                }),
            );
        }
        if self.drag_moved
            && let (Some(id), Some(at)) = (self.drag, self.cursor)
            && let Some(issue) = self.snapshot.issues.iter().find(|i| i.id == id)
        {
            let ghost = container(
                column![
                    row![
                        text("●")
                            .size(11)
                            .color(self.project_color(issue.project_id)),
                        text(format!("WISE-{}", issue.number))
                            .size(11)
                            .font(iced::Font::MONOSPACE)
                    ]
                    .spacing(6)
                    .align_y(iced::Center),
                    text(&issue.title).size(14)
                ]
                .spacing(6),
            )
            .padding(10)
            .width(GHOST_WIDTH)
            .style(ghost_style);
            layers = layers.push(container(ghost).width(Fill).height(Fill).padding(
                iced::Padding {
                    left: (at.x - GHOST_WIDTH / 2.0).max(0.0),
                    top: (at.y - 18.0).max(0.0),
                    ..Default::default()
                },
            ));
        }
        layers.into()
    }
    /// One sidebar row: muted icon, label, and an optional count pill on the right.
    fn side_item<'a>(
        &self,
        icon: char,
        label: &'a str,
        page: Page,
        badge: usize,
    ) -> Element<'a, Message> {
        if self.compact() {
            return self.nav_button(
                format!("side:{page:?}"),
                container(icon_text(icon)).center_x(Fill).into(),
                self.page == page,
                false,
                Message::Page(page),
                (Fill, [7, 4]),
            );
        }
        let mut line = row![
            icon_text(icon),
            text(label).size(14).width(Fill)
        ]
        .spacing(10)
        .align_y(iced::Center);
        if badge > 0 {
            line = line.push(
                container(text(badge.to_string()).size(11))
                    .padding([1, 7])
                    .style(|t: &Theme| container::Style {
                        background: Some(tokens(t).active.into()),
                        border: iced::Border {
                            radius: 10.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            );
        }
        self.nav_button(
            format!("side:{page:?}"),
            line.into(),
            self.page == page,
            false,
            Message::Page(page),
            (Fill, [7, 10]),
        )
    }
    /// The Projects row: opens the Projects page and expands or collapses the list under it.
    fn projects_item(&self) -> Element<'_, Message> {
        let chevron = if self.projects_open {
            icon::CHEVRON_DOWN
        } else {
            icon::CHEVRON_RIGHT
        };
        if self.compact() {
            return self.nav_button(
                "side:Projects".into(),
                container(icon_text(icon::PROJECTS)).center_x(Fill).into(),
                self.page == Page::Projects,
                false,
                Message::Page(Page::Projects),
                (Fill, [7, 4]),
            );
        }
        self.nav_button(
            "side:Projects".into(),
            row![
                icon_text(icon::PROJECTS),
                text("Projects").size(14).width(Fill),
                icon_text(chevron)
            ]
            .spacing(10)
            .align_y(iced::Center)
            .into(),
            self.page == Page::Projects,
            false,
            Message::ToggleProjects,
            (Fill, [7, 10]),
        )
    }
    /// The one left sidebar: workspace header, grouped pages, then Settings and Quit.
    pub(crate) fn sidebar(&self) -> Element<'_, Message> {
        let unread = self.snapshot.notices.iter().filter(|n| !n.read).count();
        let compact = self.compact();
        let group = move |label: &'static str| {
            if compact {
                return container(horizontal_rule(1)).padding([8, 6]);
            }
            container(text(label.to_uppercase()).size(11).font(BOLD).style(muted_text))
                .padding(iced::Padding { top: 14.0, bottom: 4.0, left: 10.0, right: 10.0 })
        };
        let avatar = container(text("W").size(14).font(BOLD).color(Color::from_rgb8(0x20, 0x20, 0x20)))
            .center_x(32)
            .center_y(32)
            .style(|_: &Theme| container::Style {
                background: Some(Color::from_rgb8(0xe8, 0xe8, 0xe8).into()),
                border: iced::Border {
                    radius: RADIUS.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
        let header: Element<'_, Message> = if compact {
            container(avatar).center_x(Fill).padding([6, 0]).into()
        } else {
            row![
                avatar,
                column![
                    text("Wise").size(14).font(BOLD),
                    text("Local workspace").size(11).style(muted_text)
                ]
            ]
            .spacing(10)
            .align_y(iced::Center)
            .padding([6, 10])
            .into()
        };
        let nav = column![
            self.side_item(icon::HOME, "Overview", Page::Overview, 0),
            self.side_item(icon::BELL, "Inbox", Page::Inbox, unread),
            group("Work"),
            self.side_item(icon::BOARD, "Board", Page::Board, 0),
            self.side_item(icon::ISSUES, "Issues", Page::Issues, 0),
            self.projects_item(),
        ]
        .spacing(2);
        let mut nav = nav;
        if self.projects_open && !compact {
            for project in &self.snapshot.projects {
                let choice = Choice {
                    id: project.id,
                    label: project.name.clone(),
                };
                let active = Some(project.id) == self.project
                    && (self.page == Page::Projects || !self.show_all);
                nav = nav.push(self.nav_button(
                    format!("proj:{}", project.id),
                    row![
                        text("●").size(9).color(self.project_color(project.id)),
                        text(project.name.clone()).size(13)
                    ]
                    .spacing(10)
                    .align_y(iced::Center)
                    .into(),
                    active,
                    false,
                    Message::Project(choice),
                    (Fill, [4, 28]),
                ));
            }
        }
        let nav = nav
            .push(group("Runs"))
            .push(self.side_item(icon::RUNS, "Runs", Page::Runs, 0))
            .push(group("Team"))
            .push(self.side_item(icon::AGENTS, "Agents", Page::Agents, 0))
            .push(self.side_item(icon::SKILLS, "Skills", Page::Skills, 0))
            .push(self.side_item(icon::MCP, "MCP", Page::Mcp, 0))
            .push(self.side_item(icon::PLUGINS, "Plugins", Page::Plugins, 0))
            .push(group("Auto"))
            .push(self.side_item(icon::SCHEDULES, "Schedules", Page::Schedules, 0))
            .push(self.side_item(icon::WORKFLOWS, "Workflows", Page::Workflows, 0))
            .push(self.side_item(icon::SYNC, "Board sync", Page::BoardSync, 0));
        let quit: Element<'_, Message> = if compact {
            container(icon_text(icon::QUIT)).center_x(Fill).into()
        } else {
            row![icon_text(icon::QUIT), text("Quit").size(14)]
                .spacing(10)
                .align_y(iced::Center)
                .into()
        };
        container(
            column![
                header,
                scrollable(nav).height(Fill),
                horizontal_rule(1),
                self.side_item(icon::SETTINGS, "Settings", Page::Settings, 0),
                self.nav_button(
                    "side:quit".into(),
                    quit.into(),
                    false,
                    true,
                    Message::Quit,
                    (Fill, [7, if compact { 4 } else { 10 }]),
                ),
            ]
            .spacing(6),
        )
        .padding(12)
        .width(if compact { 56 } else { 232 })
        .height(Fill)
        .into()
    }
    pub(crate) fn toolbar(&self) -> Element<'_, Message> {
        let mut bar = row![
            text("Wise  /").size(15).style(muted_text),
            text(self.page.name()).size(15).font(BOLD),
            widget::Space::new().width(Fill)
        ]
        .spacing(12)
        .align_y(iced::Center);
        if self.page.section() == Some(Section::Work) {
            let options = self.project_filter();
            let selected = options
                .iter()
                .find(|c| {
                    if self.show_all {
                        c.id.is_nil()
                    } else {
                        Some(c.id) == self.project
                    }
                })
                .cloned();
            if self.page != Page::Projects {
                if !self.show_all
                    && let Some(id) = self.project
                {
                    bar = bar.push(text("●").size(12).color(self.project_color(id)));
                }
                bar = bar.push(
                    pick_list(options, selected, Message::Project)
                        .placeholder("All projects")
                        .padding([6, 12])
                        .style(picker_style)
                        .menu_style(picker_menu),
                );
            }
        }
        container(bar).padding([8, 16]).into()
    }
}
