//! The shell view.
use crate::ui::components::*;
use crate::ui::theme::tokens;
use crate::*;
use iced::widget::{column, row, stack};

impl Wise {
    pub(crate) fn view(&self) -> Element<'_, Message> {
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
            Page::Documents => self.docs_page(),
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
            self.dock(),
        ]
        .width(Fill);
        let base: Element<'_, Message> = container(
            container(main)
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
                ModalKind::Document => self.docs_modal_body(),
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
