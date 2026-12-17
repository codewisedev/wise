//! The app icon, drawn in code so the window, the tray and `assets/wise.svg` share one shape:
//! a rounded dark square with a white "W".

const BACKGROUND: [u8; 3] = [0x0e, 0x14, 0x22];
const MARK: [u8; 3] = [0xf4, 0xf6, 0xfa];
/// The corner radius and the stroke half-width, as fractions of the icon size.
const CORNER: f32 = 0.22;
const STROKE: f32 = 0.055;
/// The "W" as a polyline in unit coordinates; keep in step with `assets/wise.svg`.
const W: [(f32, f32); 5] = [(0.24, 0.31), (0.37, 0.71), (0.5, 0.46), (0.63, 0.71), (0.76, 0.31)];
/// Samples per pixel along each axis, for smooth edges.
const SAMPLES: u32 = 4;

fn near_stroke(x: f32, y: f32) -> bool {
    W.windows(2).any(|pair| {
        let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        let (px, py) = (x - (ax + t * dx), y - (ay + t * dy));
        px * px + py * py <= STROKE * STROKE
    })
}

/// Whether a point of the unit square is inside the rounded square.
fn in_square(x: f32, y: f32) -> bool {
    let (cx, cy) = (x.clamp(CORNER, 1.0 - CORNER), y.clamp(CORNER, 1.0 - CORNER));
    (x - cx).powi(2) + (y - cy).powi(2) <= CORNER * CORNER
}

/// RGBA pixels of the icon at `size` by `size`.
pub fn app_icon_rgba(size: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let total = (SAMPLES * SAMPLES) as f32;
    for py in 0..size {
        for px in 0..size {
            let (mut shape, mut mark) = (0.0, 0.0);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / size as f32;
                    if in_square(x, y) {
                        shape += 1.0;
                        if near_stroke(x, y) {
                            mark += 1.0;
                        }
                    }
                }
            }
            let ink = if shape > 0.0 { mark / shape } else { 0.0 };
            for channel in 0..3 {
                let value = BACKGROUND[channel] as f32 * (1.0 - ink) + MARK[channel] as f32 * ink;
                out.push(value.round() as u8);
            }
            out.push((shape / total * 255.0).round() as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_are_clear_and_the_w_is_light() {
        let size = 64;
        let icon = app_icon_rgba(size);
        assert_eq!(icon.len(), (size * size * 4) as usize);
        assert_eq!(icon[3], 0, "the corner is transparent");
        let middle_of_first_stroke = ((22 * size + 16) * 4) as usize;
        assert!(icon[middle_of_first_stroke] > 0xc0, "the W is drawn light");
        assert_eq!(icon[((32 * size + 5) * 4 + 3) as usize], 255, "the body is opaque");
    }
}
