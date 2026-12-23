//! The app icon, drawn in code so the window, the tray and `assets/wise.svg` share one shape:
//! a rounded turquoise square with a blocky dark "W" and saffron pixels in one corner.

const BACKGROUND: [u8; 3] = [0x22, 0xd3, 0xc5];
const MARK: [u8; 3] = [0x06, 0x17, 0x1a];
const PIXELS: [u8; 3] = [0xff, 0xb5, 0x2e];
/// The artwork is laid out on a square this wide; rectangles are `(left, top, right, bottom)`.
const GRID: f32 = 1024.0;
/// Corner radii: top-left and bottom-right, then the slightly rounder other two.
const CORNERS: (f32, f32) = (225.0, 240.0);
/// Keep both lists in step with `assets/wise.svg`.
const W: [(u16, u16, u16, u16); 7] = [
    (205, 207, 309, 733),
    (716, 207, 819, 733),
    (461, 291, 564, 565),
    (375, 542, 479, 733),
    (545, 542, 650, 733),
    (290, 711, 393, 817),
    (631, 711, 735, 817),
];
const CORNER_PIXELS: [(u16, u16, u16, u16); 11] = [
    (896, 640, 960, 704),
    (960, 704, 1024, 896),
    (768, 768, 832, 832),
    (896, 768, 960, 832),
    (832, 832, 896, 896),
    (640, 896, 704, 960),
    (768, 896, 832, 960),
    (896, 896, 1024, 960),
    (704, 960, 768, 1024),
    (832, 960, 896, 1024),
    (896, 960, 1024, 1024),
];
/// Samples per pixel along each axis, for smooth edges.
const SAMPLES: u32 = 4;

fn inside(rects: &[(u16, u16, u16, u16)], x: f32, y: f32) -> bool {
    rects.iter().any(|&(left, top, right, bottom)| {
        x >= left.into() && x < right.into() && y >= top.into() && y < bottom.into()
    })
}

/// The colour at a point of the grid, or `None` outside the rounded square.
fn colour(x: f32, y: f32) -> Option<[u8; 3]> {
    let radius = if (x < GRID / 2.0) == (y < GRID / 2.0) {
        CORNERS.0
    } else {
        CORNERS.1
    };
    let (cx, cy) = (
        x.clamp(radius, GRID - radius),
        y.clamp(radius, GRID - radius),
    );
    if (x - cx).powi(2) + (y - cy).powi(2) > radius * radius {
        None
    } else if inside(&W, x, y) {
        Some(MARK)
    } else if inside(&CORNER_PIXELS, x, y) {
        Some(PIXELS)
    } else {
        Some(BACKGROUND)
    }
}

/// RGBA pixels of the icon at `size` by `size`.
pub fn app_icon_rgba(size: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let step = GRID / (size * SAMPLES) as f32;
    for py in 0..size {
        for px in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = ((px * SAMPLES + sx) as f32 + 0.5) * step;
                    let y = ((py * SAMPLES + sy) as f32 + 0.5) * step;
                    if let Some(c) = colour(x, y) {
                        hits += 1;
                        sum.iter_mut().zip(c).for_each(|(s, c)| *s += u32::from(c));
                    }
                }
            }
            out.extend(sum.map(|s| ((s + hits / 2) / hits.max(1)) as u8));
            out.push((hits * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_clear_and_the_w_sits_on_turquoise() {
        let size = 64;
        let icon = app_icon_rgba(size);
        assert_eq!(icon.len(), (size * size * 4) as usize);
        let at = |x: u32, y: u32| {
            let i = ((y * size + x) * 4) as usize;
            [icon[i], icon[i + 1], icon[i + 2], icon[i + 3]]
        };
        assert_eq!(at(0, 0)[3], 0, "the corner is transparent");
        assert_eq!(at(16, 22), [0x06, 0x17, 0x1a, 255], "the W is dark");
        assert_eq!(at(32, 8), [0x22, 0xd3, 0xc5, 255], "the body is turquoise");
        assert_eq!(at(57, 41), [0xff, 0xb5, 0x2e, 255], "the corner pixel");
    }
}
