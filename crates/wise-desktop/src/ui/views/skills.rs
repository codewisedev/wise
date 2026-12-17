//! The skills view.
use crate::ui::components::*;
use crate::*;
use iced::widget::{column, row};

impl Wise {
    /// Every skill the user can use: those of Codex and Claude Code (read-only) and their own.
    pub(crate) fn skills_view(&self) -> Element<'_, Message> {
        const SHOWN: usize = 60;
        let theirs = |p: Provider| {
            self.catalog
                .iter()
                .find(|(q, ..)| *q == p)
                .map_or(&[][..], |(_, _, skills)| skills.as_slice())
        };
        let (claude, codex) = (theirs(Provider::Claude), theirs(Provider::Codex));
        let custom = &self.snapshot.skills;
        let scope = self.skill_scope;
        let tabs = tab_bar(vec![
            (
                format!("All {}", claude.len() + codex.len() + custom.len()),
                scope == SkillScope::All,
                Message::SkillScopeChoice(SkillScope::All),
            ),
            (
                format!("Claude {}", claude.len()),
                scope == SkillScope::Service(Provider::Claude),
                Message::SkillScopeChoice(SkillScope::Service(Provider::Claude)),
            ),
            (
                format!("Codex {}", codex.len()),
                scope == SkillScope::Service(Provider::Codex),
                Message::SkillScopeChoice(SkillScope::Service(Provider::Codex)),
            ),
            (
                format!("Custom {}", custom.len()),
                scope == SkillScope::Custom,
                Message::SkillScopeChoice(SkillScope::Custom),
            ),
        ]);
        let needle = self.form.skills_search.to_lowercase();
        let hit = |name: &str, description: &str| {
            needle.is_empty()
                || name.to_lowercase().contains(&needle)
                || description.to_lowercase().contains(&needle)
        };
        let mut rows: Vec<Element<'_, Message>> = vec![];
        let mut total = 0;
        if matches!(scope, SkillScope::All | SkillScope::Custom) {
            for skill in custom.iter().filter(|s| hit(&s.name, &s.instructions)) {
                total += 1;
                if rows.len() < SHOWN {
                    let active = self.skill == Some(skill.id);
                    rows.push(skill_row(
                        &skill.name,
                        "Custom",
                        &skill.instructions,
                        active,
                        Message::SelectSkill(skill.id),
                    ));
                }
            }
        }
        for provider in [Provider::Claude, Provider::Codex] {
            if !matches!(scope, SkillScope::All) && scope != SkillScope::Service(provider) {
                continue;
            }
            for skill in theirs(provider)
                .iter()
                .filter(|s| hit(&s.name, &s.description))
            {
                total += 1;
                if rows.len() < SHOWN {
                    let active =
                        self.viewing_skill.as_ref() == Some(&(provider, skill.name.clone()));
                    rows.push(skill_row(
                        &skill.name,
                        if provider == Provider::Claude {
                            "Claude Code"
                        } else {
                            "Codex"
                        },
                        &skill.description,
                        active,
                        Message::ViewServiceSkill(provider, skill.name.clone()),
                    ));
                }
            }
        }
        let mut list = column![
            button("+ New skill").on_press(Message::NewSkill).padding([8, 16]).style(primary),
            tabs,
            self.field("Search skills", &self.form.skills_search, "skills_search"),
        ]
        .spacing(8);
        let none = rows.is_empty();
        for row in rows {
            list = list.push(row);
        }
        if none {
            list = list.push(
                text(if self.catalog.is_empty() && custom.is_empty() {
                    "Looking for skills…"
                } else {
                    "No skills match."
                })
                .size(13)
                .style(muted_text),
            );
        } else if total > SHOWN {
            list = list.push(
                text(format!(
                    "{} more: search to narrow the list.",
                    total - SHOWN
                ))
                .size(12)
                .style(muted_text),
            );
        }
        row![
            scrollable(list.padding(iced::Padding {
                right: 14.0,
                ..Default::default()
            }))
            .width(400),
            scrollable(self.skill_detail()).width(Fill)
        ]
        .spacing(24)
        .height(Fill)
        .into()
    }
    pub(crate) fn skill_detail(&self) -> Element<'_, Message> {
        if let Some((provider, name)) = &self.viewing_skill {
            let found = self
                .catalog
                .iter()
                .find(|(p, ..)| p == provider)
                .and_then(|(_, _, skills)| skills.iter().find(|s| s.name == *name));
            return column![
                text(name).size(22),
                text(format!("{provider} skill · read-only"))
                    .size(12)
                    .style(muted_text),
                container(
                    text(found.map_or("This skill is no longer installed.", |s| {
                        if s.description.is_empty() {
                            "No description."
                        } else {
                            s.description.as_str()
                        }
                    }))
                )
                .padding(14)
                .width(Fill)
                .style(card),
                text(format!(
                    "It belongs to {provider} and is kept in its own folder, so Wise only shows it. \
                     Pick it for an agent on the Agents page."
                ))
                .size(12)
                .style(muted_text),
            ]
            .spacing(12)
            .padding(iced::Padding {
                right: 16.0,
                ..Default::default()
            })
            .into();
        }
        let body: Element<'_, Message> = if self.skill_preview {
            let shown: Element<'_, Message> = if self.form.body.text().trim().is_empty() {
                text("Nothing to preview yet.")
                    .size(13)
                    .style(muted_text)
                    .into()
            } else {
                markdown::view(&self.skill_parsed, self.theme()).map(Message::Link)
            };
            container(scrollable(container(shown).padding(12).width(Fill)).height(350))
                .width(Fill)
                .style(card)
                .into()
        } else {
            text_editor(&self.form.body)
                .font(iced::Font::MONOSPACE)
                .placeholder(
                    "# When to use\nDescribe the skill in Markdown.\n\n1. Step one\n2. Step two",
                )
                .on_action(Message::Body)
                .height(350)
                .style(editor_style).into()
        };
        column![
            row![
                text(if self.skill.is_some() {
                    "Custom skill"
                } else {
                    "New custom skill"
                })
                .size(22),
                widget::Space::new().width(Fill),
                button("Import .md…")
                    .on_press(Message::ImportSkill)
                    .style(outline),
            ]
            .align_y(iced::Center),
            text("Reusable instructions in Markdown. Give them to any agent from the Agents page.")
                .size(13)
                .style(muted_text),
            self.field("Skill name", &self.form.name, "name"),
            row![
                text("Instructions").size(15),
                widget::Space::new().width(Fill),
                text("Preview").size(12).style(muted_text),
                toggler(self.skill_preview).on_toggle(Message::SkillPreview),
            ]
            .spacing(8)
            .align_y(iced::Center),
            body,
            button("Save skill").on_press(Message::SaveSkill).padding([8, 16]).style(primary),
        ]
        .spacing(12)
        .padding(iced::Padding {
            right: 16.0,
            ..Default::default()
        })
        .into()
    }
}
