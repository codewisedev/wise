//! Ten original agent characters, drawn in code so any of them takes any colour.
use crate::ui::components::hex_color;
use iced::Color;
use iced::widget::image::Handle;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

pub const CHARACTERS: [&str; 10] = [
    "Robot", "Cat", "Owl", "Fox", "Bear", "Bunny", "Alien", "Ghost", "Frog", "Octopus",
];
/// Pixels per side; shown smaller than this everywhere.
const SIZE: u32 = 96;
const SAMPLES: u32 = 3;

#[derive(Clone, Copy)]
enum Shape {
    /// Centre, then horizontal and vertical radius.
    Oval(f32, f32, f32, f32),
    /// Centre, half width, half height, corner radius.
    Block(f32, f32, f32, f32, f32),
    Tri([f32; 2], [f32; 2], [f32; 2]),
}
use Shape::{Block, Oval, Tri};

#[derive(Clone, Copy)]
enum Ink {
    Light,
    Dark,
    /// The chosen colour, for details inside the face.
    Own,
    Pink,
}
use Ink::{Dark, Light, Own, Pink};

impl Shape {
    fn holds(self, x: f32, y: f32) -> bool {
        match self {
            Oval(cx, cy, rx, ry) => ((x - cx) / rx).powi(2) + ((y - cy) / ry).powi(2) <= 1.0,
            Block(cx, cy, hw, hh, r) => {
                let dx = ((x - cx).abs() - (hw - r)).max(0.0);
                let dy = ((y - cy).abs() - (hh - r)).max(0.0);
                (x - cx).abs() <= hw && (y - cy).abs() <= hh && dx * dx + dy * dy <= r * r
            }
            Tri(a, b, c) => {
                let side = |p: [f32; 2], q: [f32; 2]| {
                    (x - q[0]) * (p[1] - q[1]) - (p[0] - q[0]) * (y - q[1])
                };
                let d = [side(a, b), side(b, c), side(c, a)];
                !(d.iter().any(|v| *v < 0.0) && d.iter().any(|v| *v > 0.0))
            }
        }
    }
}

/// A character's shapes, back to front.
fn parts(character: &str) -> &'static [(Shape, Ink)] {
    match character {
        "Robot" => &[
            (Block(0.5, 0.24, 0.02, 0.08, 0.0), Light),
            (Oval(0.5, 0.16, 0.055, 0.055), Light),
            (Block(0.19, 0.57, 0.05, 0.09, 0.03), Light),
            (Block(0.81, 0.57, 0.05, 0.09, 0.03), Light),
            (Block(0.5, 0.56, 0.28, 0.25, 0.09), Light),
            (Block(0.5, 0.51, 0.21, 0.1, 0.1), Dark),
            (Oval(0.4, 0.51, 0.045, 0.045), Own),
            (Oval(0.6, 0.51, 0.045, 0.045), Own),
            (Block(0.5, 0.7, 0.11, 0.022, 0.022), Dark),
        ],
        "Cat" => &[
            (Tri([0.22, 0.2], [0.24, 0.52], [0.48, 0.34]), Light),
            (Tri([0.78, 0.2], [0.76, 0.52], [0.52, 0.34]), Light),
            (Oval(0.5, 0.57, 0.3, 0.26), Light),
            (Tri([0.27, 0.28], [0.29, 0.42], [0.39, 0.36]), Pink),
            (Tri([0.73, 0.28], [0.71, 0.42], [0.61, 0.36]), Pink),
            (Oval(0.39, 0.53, 0.035, 0.055), Dark),
            (Oval(0.61, 0.53, 0.035, 0.055), Dark),
            (Tri([0.46, 0.63], [0.54, 0.63], [0.5, 0.68]), Pink),
            (Block(0.26, 0.66, 0.1, 0.008, 0.0), Dark),
            (Block(0.74, 0.66, 0.1, 0.008, 0.0), Dark),
        ],
        "Owl" => &[
            (Tri([0.22, 0.2], [0.26, 0.46], [0.46, 0.33]), Light),
            (Tri([0.78, 0.2], [0.74, 0.46], [0.54, 0.33]), Light),
            (Oval(0.5, 0.57, 0.3, 0.3), Light),
            (Oval(0.37, 0.5, 0.13, 0.13), Own),
            (Oval(0.63, 0.5, 0.13, 0.13), Own),
            (Oval(0.37, 0.5, 0.085, 0.085), Light),
            (Oval(0.63, 0.5, 0.085, 0.085), Light),
            (Oval(0.38, 0.5, 0.045, 0.045), Dark),
            (Oval(0.62, 0.5, 0.045, 0.045), Dark),
            (Tri([0.44, 0.61], [0.56, 0.61], [0.5, 0.72]), Dark),
        ],
        "Fox" => &[
            (Tri([0.18, 0.18], [0.22, 0.55], [0.46, 0.38]), Light),
            (Tri([0.82, 0.18], [0.78, 0.55], [0.54, 0.38]), Light),
            (Tri([0.23, 0.27], [0.26, 0.43], [0.37, 0.36]), Dark),
            (Tri([0.77, 0.27], [0.74, 0.43], [0.63, 0.36]), Dark),
            (Tri([0.14, 0.52], [0.86, 0.52], [0.5, 0.86]), Light),
            (Oval(0.5, 0.52, 0.3, 0.18), Light),
            (Tri([0.5, 0.36], [0.4, 0.66], [0.6, 0.66]), Own),
            (Oval(0.37, 0.53, 0.038, 0.038), Dark),
            (Oval(0.63, 0.53, 0.038, 0.038), Dark),
            (Oval(0.5, 0.77, 0.055, 0.042), Dark),
        ],
        "Bear" => &[
            (Oval(0.28, 0.33, 0.12, 0.12), Light),
            (Oval(0.72, 0.33, 0.12, 0.12), Light),
            (Oval(0.28, 0.33, 0.06, 0.06), Own),
            (Oval(0.72, 0.33, 0.06, 0.06), Own),
            (Oval(0.5, 0.57, 0.3, 0.28), Light),
            (Oval(0.39, 0.52, 0.038, 0.038), Dark),
            (Oval(0.61, 0.52, 0.038, 0.038), Dark),
            (Oval(0.5, 0.68, 0.14, 0.11), Own),
            (Oval(0.5, 0.64, 0.055, 0.04), Dark),
            (Block(0.5, 0.7, 0.01, 0.04, 0.0), Dark),
        ],
        "Bunny" => &[
            (Oval(0.37, 0.28, 0.085, 0.2), Light),
            (Oval(0.63, 0.28, 0.085, 0.2), Light),
            (Oval(0.37, 0.28, 0.038, 0.13), Pink),
            (Oval(0.63, 0.28, 0.038, 0.13), Pink),
            (Oval(0.5, 0.63, 0.27, 0.23), Light),
            (Oval(0.4, 0.59, 0.035, 0.045), Dark),
            (Oval(0.6, 0.59, 0.035, 0.045), Dark),
            (Oval(0.5, 0.67, 0.04, 0.028), Pink),
            (Block(0.47, 0.76, 0.027, 0.04, 0.008), Own),
            (Block(0.53, 0.76, 0.027, 0.04, 0.008), Own),
        ],
        "Alien" => &[
            (Oval(0.5, 0.46, 0.32, 0.27), Light),
            (Tri([0.2, 0.52], [0.8, 0.52], [0.5, 0.88]), Light),
            (Oval(0.37, 0.52, 0.1, 0.075), Dark),
            (Oval(0.63, 0.52, 0.1, 0.075), Dark),
            (Oval(0.4, 0.5, 0.025, 0.025), Light),
            (Oval(0.66, 0.5, 0.025, 0.025), Light),
            (Block(0.5, 0.7, 0.05, 0.012, 0.012), Own),
        ],
        "Ghost" => &[
            (Oval(0.5, 0.45, 0.27, 0.27), Light),
            (Block(0.5, 0.6, 0.27, 0.16, 0.0), Light),
            (Oval(0.32, 0.76, 0.09, 0.08), Light),
            (Oval(0.5, 0.76, 0.09, 0.08), Light),
            (Oval(0.68, 0.76, 0.09, 0.08), Light),
            (Oval(0.4, 0.46, 0.045, 0.065), Dark),
            (Oval(0.6, 0.46, 0.045, 0.065), Dark),
            (Oval(0.5, 0.62, 0.05, 0.06), Dark),
            (Oval(0.31, 0.57, 0.045, 0.028), Pink),
            (Oval(0.69, 0.57, 0.045, 0.028), Pink),
        ],
        "Frog" => &[
            (Oval(0.33, 0.37, 0.13, 0.13), Light),
            (Oval(0.67, 0.37, 0.13, 0.13), Light),
            (Oval(0.5, 0.62, 0.34, 0.23), Light),
            (Oval(0.33, 0.37, 0.06, 0.06), Dark),
            (Oval(0.67, 0.37, 0.06, 0.06), Dark),
            (Oval(0.5, 0.63, 0.2, 0.11), Dark),
            (Oval(0.5, 0.59, 0.22, 0.1), Light),
            (Oval(0.26, 0.64, 0.05, 0.032), Pink),
            (Oval(0.74, 0.64, 0.05, 0.032), Pink),
        ],
        "Octopus" => &[
            (Oval(0.5, 0.45, 0.28, 0.27), Light),
            (Block(0.5, 0.56, 0.28, 0.1, 0.0), Light),
            (Block(0.27, 0.71, 0.05, 0.13, 0.05), Light),
            (Block(0.42, 0.74, 0.05, 0.13, 0.05), Light),
            (Block(0.58, 0.74, 0.05, 0.13, 0.05), Light),
            (Block(0.73, 0.71, 0.05, 0.13, 0.05), Light),
            (Oval(0.39, 0.48, 0.055, 0.065), Dark),
            (Oval(0.61, 0.48, 0.055, 0.065), Dark),
            (Oval(0.41, 0.46, 0.02, 0.02), Light),
            (Oval(0.63, 0.46, 0.02, 0.02), Light),
            (Oval(0.5, 0.61, 0.045, 0.03), Own),
        ],
        _ => &[],
    }
}

/// RGBA pixels of `character` on a round badge of `color`.
fn rgba(character: &str, color: Color) -> Vec<u8> {
    let shapes = parts(character);
    let own = color.into_rgba8();
    let tone = |ink| match ink {
        Light => [0xf7, 0xf8, 0xfa],
        Dark => [0x17, 0x1c, 0x29],
        Own => [own[0], own[1], own[2]],
        Pink => [0xf4, 0x8f, 0xb1],
    };
    let total = (SAMPLES * SAMPLES) as f32;
    let at = |p: u32, s: u32| (p as f32 + (s as f32 + 0.5) / SAMPLES as f32) / SIZE as f32;
    let mut out = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for py in 0..SIZE {
        for px in 0..SIZE {
            let (mut sum, mut hits) = ([0.0f32; 3], 0.0);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let (x, y) = (at(px, sx), at(py, sy));
                    if !Oval(0.5, 0.5, 0.5, 0.5).holds(x, y) {
                        continue;
                    }
                    let top = shapes.iter().rev().find(|(shape, _)| shape.holds(x, y));
                    let c = top.map_or([own[0], own[1], own[2]], |(_, ink)| tone(*ink));
                    sum = [0, 1, 2].map(|i| sum[i] + f32::from(c[i]));
                    hits += 1.0;
                }
            }
            for value in sum {
                out.push((value / f32::max(hits, 1.0)).round() as u8);
            }
            out.push((hits / total * 255.0).round() as u8);
        }
    }
    out
}

/// The picture, made once: a fresh handle on every redraw would be uploaded again each time.
pub fn handle(character: &str, color: &str) -> Handle {
    static CACHE: LazyLock<Mutex<HashMap<(String, String), Handle>>> =
        LazyLock::new(Mutex::default);
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry((character.to_owned(), color.to_owned()))
        .or_insert_with(|| Handle::from_rgba(SIZE, SIZE, rgba(character, hex_color(color))))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ten_characters_are_drawn_and_differ_on_a_round_badge() {
        let drawn: Vec<Vec<u8>> = CHARACTERS
            .iter()
            .map(|c| rgba(c, hex_color("#3574ff")))
            .collect();
        for (i, one) in drawn.iter().enumerate() {
            assert!(!parts(CHARACTERS[i]).is_empty());
            assert_eq!(one.len(), (SIZE * SIZE * 4) as usize);
            assert_eq!(one[3], 0, "corners stay clear");
            assert!(drawn[i + 1..].iter().all(|other| other != one));
        }
    }
}
