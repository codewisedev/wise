//! Design tokens: the one place colors, radii and type sizes are defined.
use iced::{Color, Theme, theme::Palette};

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
    if theme.extended_palette().is_dark {
        DARK
    } else {
        LIGHT
    }
}

/// The Iced theme for the user's mode; built-in widgets follow its palette.
pub(crate) fn build(dark: bool) -> Theme {
    if dark {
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
