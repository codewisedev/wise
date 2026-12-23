//! The projects view.
use crate::ui::components::*;
use crate::*;
use iced::widget::{column, row};

impl Wise {
    /// The body of the New project and Edit project modal.
    pub(crate) fn project_modal_body(&self) -> Element<'_, Message> {
        let editing = self.editing_project.is_some();
        column![
            text(if editing {
                "Edit project"
            } else {
                "New project"
            })
            .size(22),
            self.field("Title, e.g. Marketing", &self.form.name, "name"),
            // An existing project's colour is picked on its own page.
            (!editing).then(|| swatches(&self.form.color, Message::NewColor)),
            text_editor(&self.form.body)
                .placeholder("Description: what is this project about?")
                .on_action(Message::Body)
                .height(110)
                .style(editor_style),
            button(if editing {
                "Save changes"
            } else {
                "Create project"
            })
            .on_press(Message::CreateProject)
            .padding([8, 16])
            .style(primary)
        ]
        .spacing(12)
        .into()
    }
    pub(crate) fn projects_view(&self) -> Element<'_, Message> {
        let mut list = column![text("Projects").size(18)].spacing(8);
        if self.snapshot.projects.is_empty() {
            list = list.push(text("None yet.").size(13));
        }
        let last = self.snapshot.projects.len().saturating_sub(1);
        for (at, project) in self.snapshot.projects.iter().enumerate() {
            let choice = Choice {
                id: project.id,
                label: project.name.clone(),
            };
            let mv = |up: bool| {
                Message::Execute(Command::MoveProject {
                    project_id: project.id,
                    up,
                })
            };
            let arrow = |label: &'static str, on: Option<Message>| {
                button(text(label).size(12))
                    .on_press_maybe(on)
                    .padding([4, 8])
                    .style(outline)
            };
            let entry = button(
                row![
                    text("●").size(11).color(self.project_color(project.id)),
                    text(&project.name)
                ]
                .spacing(8)
                .align_y(iced::Center),
            )
            .on_press(Message::Project(choice))
            .width(Fill)
            .padding([6, 10])
            .style(if Some(project.id) == self.project {
                nav_active
            } else {
                button::text
            });
            list = list.push(
                row![
                    entry,
                    arrow("↑", (at > 0).then(|| mv(true))),
                    arrow("↓", (at < last).then(|| mv(false))),
                ]
                .spacing(4)
                .align_y(iced::Center),
            );
        }
        let create = button("New project")
            .on_press(Message::OpenProjectModal)
            .padding([8, 16])
            .style(primary);
        let mut detail = column![create].spacing(24).align_x(iced::Left);
        if let Some(project) = self
            .snapshot
            .projects
            .iter()
            .find(|p| Some(p.id) == self.project)
        {
            detail = detail.push(
                container(
                    column![
                        row![
                            text("●").color(self.project_color(project.id)),
                            text(&project.name).size(20).width(Fill),
                            button(text("Edit").size(13))
                                .on_press(Message::EditProject(project.id))
                                .padding([6, 14])
                                .style(secondary),
                        ]
                        .spacing(8)
                        .align_y(iced::Center),
                        swatches(&project.color, |color| Message::Execute(
                            Command::SetProjectColor {
                                project_id: project.id,
                                color
                            }
                        )),
                        text(if project.description.is_empty() {
                            "No description."
                        } else {
                            &project.description
                        }),
                        horizontal_rule(1),
                        text("Resources").size(16),
                        text("All optional. Add what this project works with: folders (Git repositories or not), GitHub or GitLab repositories, links and documents. With no folder, agents work in a private scratch folder.")
                            .size(12)
                            .style(muted_text),
                        self.resources_section(project),
                    ]
                    .spacing(10),
                )
                .padding(18)
                .style(card),
            );
        }
        row![
            scrollable(list).width(240),
            scrollable(detail.padding(iced::Padding {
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
