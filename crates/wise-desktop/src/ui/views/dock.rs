//! The bottom dock: one round button per page. The hovered one grows, its neighbours a little.
use crate::ui::components::*;
use crate::ui::theme::{RADIUS_LG, tokens};
use crate::*;
use iced::widget::{column, row, stack, tooltip};

/// Widest and narrowest a slot can be; the narrowest still fits every item at the minimum window.
const SLOT: (f32, f32) = (34.0, 56.0);
/// Window width not available to the slots: outer padding, dock padding, separator.
const CHROME: f32 = 52.0 + 2.0 * SPLIT_GAP;
/// Space on each side of the splitter before Quit.
const SPLIT_GAP: f32 = 10.0;
/// Resting size of a button as a share of its slot; hovering fills the slot.
const REST: f32 = 0.7;
const NEIGHBOUR: f32 = 0.45;
const BADGE: f32 = 16.0;

const ITEMS: [(char, Page); 15] = [
    (icon::HOME, Page::Overview),
    (icon::BELL, Page::Inbox),
    (icon::BOARD, Page::Board),
    (icon::ISSUES, Page::Issues),
    (icon::DOCUMENT, Page::Documents),
    (icon::PROJECTS, Page::Projects),
    (icon::RUNS, Page::Runs),
    (icon::AGENTS, Page::Agents),
    (icon::SKILLS, Page::Skills),
    (icon::MCP, Page::Mcp),
    (icon::PLUGINS, Page::Plugins),
    (icon::SCHEDULES, Page::Schedules),
    (icon::WORKFLOWS, Page::Workflows),
    (icon::SYNC, Page::BoardSync),
    (icon::SETTINGS, Page::Settings),
];

/// Each slot has a fixed width, so icons never move under the pointer while they grow.
fn slot_width(window: f32) -> f32 {
    ((window - CHROME) / (ITEMS.len() + 1) as f32).clamp(SLOT.0, SLOT.1)
}

/// How much item `i` is magnified (0..1), given each item's own hover progress.
fn boost(hover: &[f32], i: usize) -> f32 {
    let near = [i.checked_sub(1), Some(i + 1)]
        .into_iter()
        .flatten()
        .filter_map(|n| hover.get(n))
        .fold(0.0_f32, |a, &b| a.max(b));
    hover[i].max(near * NEIGHBOUR)
}

struct Item {
    key: String,
    glyph: char,
    label: String,
    active: bool,
    danger: bool,
    badge: usize,
    message: Message,
}

impl Wise {
    fn dock_item<'a>(&self, item: Item, slot: f32, grow: f32) -> Element<'a, Message> {
        let size = slot * (REST + (1.0 - REST) * grow);
        let (active, danger) = (item.active, item.danger);
        let face = button(
            container(
                text(item.glyph.to_string())
                    .font(ICON_FONT)
                    .size(size * 0.45),
            )
            .center(Fill),
        )
        .on_press(item.message)
        .width(size)
        .height(size)
        .padding(0)
        .style(move |theme: &Theme, _| {
            let k = tokens(theme);
            let ink = if danger {
                theme.palette().danger
            } else if active {
                k.on_accent
            } else {
                theme.palette().text
            };
            button::Style {
                background: Some(if active { k.accent } else { k.active }.into()),
                text_color: ink,
                border: iced::border::rounded(size / 2.0),
                ..Default::default()
            }
        });
        let mut face: Element<'a, Message> = face.into();
        if item.badge > 0 {
            // A fixed circle with the line box as tall as the glyphs, so the number sits dead centre.
            let count = container(
                text(item.badge.min(99).to_string())
                    .size(9)
                    .line_height(1.0),
            )
            .center(BADGE)
            .style(|t: &Theme| container::Style {
                background: Some(tokens(t).badge.into()),
                text_color: Some(tokens(t).on_badge),
                border: iced::border::rounded(BADGE / 2.0),
                ..Default::default()
            });
            face = stack![face, container(count).align_right(size)].into();
        }
        let tip = container(text(item.label).size(12))
            .padding([4, 10])
            .style(modal_style);
        let cell = container(tooltip(face, tip, tooltip::Position::Top).gap(8))
            .center_x(slot)
            .align_bottom(SLOT.1.min(slot));
        mouse_area(cell)
            .on_enter(Message::Hover(item.key.clone(), true))
            .on_exit(Message::Hover(item.key, false))
            .into()
    }

    pub(crate) fn dock(&self) -> Element<'_, Message> {
        let unread = self.snapshot.notices.iter().filter(|n| !n.read).count();
        let slot = slot_width(self.win_width);
        let mut items: Vec<Item> = ITEMS
            .iter()
            .map(|&(glyph, page)| Item {
                key: format!("side:{page:?}"),
                glyph,
                label: page.name().to_owned(),
                active: self.page == page,
                danger: false,
                badge: if page == Page::Inbox { unread } else { 0 },
                message: Message::Page(page),
            })
            .collect();
        items.push(Item {
            key: "side:quit".into(),
            glyph: icon::QUIT,
            label: "Quit".into(),
            active: false,
            danger: true,
            badge: 0,
            message: Message::Quit,
        });
        let hover: Vec<f32> = items.iter().map(|i| self.hover_t(&i.key)).collect();
        let mut bar = row![].align_y(iced::alignment::Vertical::Bottom);
        for (i, item) in items.into_iter().enumerate() {
            if item.danger {
                let line = container(widget::Space::new())
                    .width(1)
                    .height(slot * REST)
                    .style(|t: &Theme| container::Style {
                        background: Some(tokens(t).border.into()),
                        ..Default::default()
                    });
                bar = bar.push(container(line).padding([0.0, SPLIT_GAP]));
            }
            bar = bar.push(self.dock_item(item, slot, boost(&hover, i)));
        }
        let plate = container(bar)
            // More below than above: the slots already leave headroom for a button to grow.
            .padding(iced::Padding {
                top: 4.0,
                bottom: 16.0,
                left: 8.0,
                right: 8.0,
            })
            .style(|t: &Theme| container::Style {
                background: Some(tokens(t).raised.into()),
                border: iced::Border {
                    color: tokens(t).border,
                    width: 1.0,
                    radius: (RADIUS_LG * 2.0).into(),
                },
                ..Default::default()
            });
        // More above, to set the dock apart from the page.
        column![container(plate).center_x(Fill)]
            .padding(iced::Padding {
                top: 16.0,
                bottom: 6.0,
                ..Default::default()
            })
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_fits_the_smallest_window_and_magnifies_around_the_pointer() {
        let smallest = 640.0;
        assert!(slot_width(smallest) * (ITEMS.len() + 1) as f32 <= smallest - CHROME);
        assert_eq!(slot_width(2000.0), SLOT.1);
        let hover = [0.0, 1.0, 0.0, 0.0];
        let grown: Vec<f32> = (0..4).map(|i| boost(&hover, i)).collect();
        assert_eq!(grown, [NEIGHBOUR, 1.0, NEIGHBOUR, 0.0]);
        for page in Page::ALL {
            assert!(
                ITEMS.iter().any(|(_, p)| *p == page),
                "{page:?} is in the dock"
            );
        }
    }
}
