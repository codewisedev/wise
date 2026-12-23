//! Design tokens: the one place colors, radii and type sizes are defined.
use iced::{Color, Theme, theme::Palette};
use wise_domain::ColorTheme;

pub(crate) const RADIUS: f32 = 6.0;
pub(crate) const RADIUS_LG: f32 = 8.0;

/// Named colors for one mode. Widgets read these through [`tokens`], never raw hex.
#[derive(Clone, Copy)]
pub(crate) struct Tokens {
    pub canvas: Color,
    pub raised: Color,
    pub hover: Color,
    pub active: Color,
    pub border: Color,
    pub border_soft: Color,
    pub muted: Color,
    pub accent: Color,
    pub danger_wash: Color,
    /// The palette's second colour: highlights beside the main one.
    pub second: Color,
    /// Fill and text of the one main button.
    pub action: Color,
    pub on_action: Color,
    /// Text on top of `accent`.
    pub on_accent: Color,
    /// Fill and text of the unread count.
    pub badge: Color,
    pub on_badge: Color,
}

/// A dark theme made of three colours.
pub(crate) struct Named {
    pub theme: ColorTheme,
    pub name: &'static str,
    pub main: Color,
    pub second: Color,
    pub background: Color,
}

const fn named(theme: ColorTheme, name: &'static str, main: u32, second: u32, bg: u32) -> Named {
    Named {
        theme,
        name,
        main: rgb(main),
        second: rgb(second),
        background: rgb(bg),
    }
}

pub(crate) const NAMED: [Named; 4] = [
    named(
        ColorTheme::Turquoise,
        "Turquoise and saffron",
        0x22d3c5,
        0xffb52e,
        0x06171a,
    ),
    named(
        ColorTheme::Persimmon,
        "Persimmon and sky",
        0xff6a3d,
        0x9cd6ff,
        0x150c14,
    ),
    named(
        ColorTheme::Butter,
        "Butter and rose on ultramarine",
        0xffe25a,
        0xff9cc4,
        0x17118f,
    ),
    named(
        ColorTheme::Pink,
        "Pink and mint on pine",
        0xff90bd,
        0x74e3ae,
        0x06231b,
    ),
];

fn mix(a: Color, b: Color, part: f32) -> Color {
    let channel = |a: f32, b: f32| a + (b - a) * part;
    Color::from_rgb(channel(a.r, b.r), channel(a.g, b.g), channel(a.b, b.b))
}

impl Named {
    /// Surfaces are the background lifted towards white by steps, as in the Wise dark theme.
    fn tokens(&self) -> Tokens {
        let up = |part| mix(self.background, Color::WHITE, part);
        Tokens {
            canvas: mix(self.background, Color::BLACK, 0.35),
            raised: up(0.05),
            hover: up(0.08),
            active: up(0.12),
            border: up(0.2),
            border_soft: up(0.15),
            muted: up(0.62),
            accent: self.main,
            danger_wash: mix(self.background, DARK.badge, 0.22),
            second: self.second,
            action: self.main,
            on_action: self.background,
            on_accent: self.background,
            badge: self.second,
            on_badge: self.background,
        }
    }
}

fn c(hex: u32) -> Color {
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const DARK: Tokens = Tokens {
    canvas: rgb(0x000000),
    raised: rgb(0x141414),
    hover: rgb(0x1a1a1a),
    active: rgb(0x222222),
    border: rgb(0x2e2e2e),
    border_soft: rgb(0x262626),
    muted: rgb(0x8a8a8a),
    accent: rgb(0x3375ff),
    danger_wash: rgb(0x2a1213),
    second: rgb(0x3375ff),
    action: rgb(0xededed),
    on_action: rgb(0x000000),
    on_accent: Color::WHITE,
    badge: rgb(0xef4444),
    on_badge: Color::WHITE,
};
const LIGHT: Tokens = Tokens {
    canvas: rgb(0xf6f8fa),
    raised: rgb(0xffffff),
    hover: rgb(0xf3f4f6),
    active: rgb(0xe6eaef),
    border: rgb(0xd0d7de),
    border_soft: rgb(0xe4e8ec),
    muted: rgb(0x656d76),
    accent: rgb(0x2f6feb),
    danger_wash: rgb(0xfee2e2),
    second: rgb(0x2f6feb),
    action: rgb(0x1f2328),
    on_action: rgb(0xf6f8fa),
    on_accent: Color::WHITE,
    badge: rgb(0xcf222e),
    on_badge: Color::WHITE,
};

const fn rgb(hex: u32) -> Color {
    Color {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: 1.0,
    }
}

pub(crate) fn tokens(theme: &Theme) -> Tokens {
    let background = theme.palette().background;
    if let Some(named) = NAMED.iter().find(|n| n.background == background) {
        named.tokens()
    } else if theme.extended_palette().is_dark {
        DARK
    } else {
        LIGHT
    }
}

/// The Iced theme for the user's mode; built-in widgets follow its palette.
pub(crate) fn build(dark: bool, color_theme: ColorTheme) -> Theme {
    if let Some(named) = NAMED.iter().find(|n| dark && n.theme == color_theme) {
        Theme::custom(
            named.name.to_string(),
            Palette {
                background: named.background,
                text: c(0xf2f2f2),
                primary: named.main,
                success: c(0x4ade80),
                warning: c(0xfbbf24),
                // Lighter than Wise's red, which is hard to read on the coloured backgrounds.
                danger: c(0xff7b7b),
            },
        )
    } else if dark {
        Theme::custom(
            "Wise Dark".to_string(),
            Palette {
                background: c(0x090909),
                text: c(0xededed),
                primary: c(0x3375ff),
                success: c(0x22c55e),
                warning: c(0xf59e0b),
                danger: c(0xef4444),
            },
        )
    } else {
        Theme::custom(
            "Wise Light".to_string(),
            Palette {
                background: c(0xffffff),
                text: c(0x1f2328),
                primary: c(0x2f6feb),
                success: c(0x1a7f37),
                warning: c(0x9a6700),
                danger: c(0xcf222e),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_colour_theme_reads_back_its_own_tokens_and_light_ignores_it() {
        for named in &NAMED {
            let dark = tokens(&build(true, named.theme));
            assert_eq!((dark.accent, dark.second), (named.main, named.second));
            assert_eq!(tokens(&build(false, named.theme)).accent, LIGHT.accent);
        }
        assert_eq!(tokens(&build(true, ColorTheme::Wise)).accent, DARK.accent);
    }
}
