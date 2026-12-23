//! The pet's pixel art: the Code Wise robot, drawn in code like the app icon. One call draws one
//! frame; the window scales it up without smoothing so the pixels stay square.
use super::{Colors, Mood};

/// Art pixels per side. The robot stands in the middle; the rest is room for hops and props.
pub const SIZE: usize = 40;
/// Frames per second of the animation.
pub const FPS: u64 = 8;

type Rgb = [u8; 3];

/// How the light falls: each part has a base, a lit edge and a shaded edge.
struct Paint {
    main: Rgb,
    main_lit: Rgb,
    main_dark: Rgb,
    second: Rgb,
    second_dark: Rgb,
    ink: Rgb,
    glass: Rgb,
    glow: Rgb,
}

fn mix(a: Rgb, b: Rgb, part: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * part).round() as u8)
}

impl Paint {
    fn new(c: &Colors) -> Self {
        Self {
            main: c.main,
            main_lit: mix(c.main, [255; 3], 0.45),
            main_dark: mix(c.main, c.ink, 0.42),
            second: c.second,
            second_dark: mix(c.second, c.ink, 0.38),
            ink: c.ink,
            glass: mix(c.ink, c.main, 0.13),
            glow: mix(c.main, [255; 3], 0.86),
        }
    }
}

struct Art {
    px: Vec<[u8; 4]>,
}

impl Art {
    fn dot(&mut self, x: i32, y: i32, color: Rgb) {
        self.blend(x, y, color, 255);
    }
    fn blend(&mut self, x: i32, y: i32, [r, g, b]: Rgb, alpha: u8) {
        let side = SIZE as i32;
        if (0..side).contains(&x) && (0..side).contains(&y) {
            self.px[(y * side + x) as usize] = [r, g, b, alpha];
        }
    }
    fn behind(&mut self, x: i32, y: i32, color: Rgb) {
        let side = SIZE as i32;
        if (0..side).contains(&x)
            && (0..side).contains(&y)
            && self.px[(y * side + x) as usize][3] == 0
        {
            self.dot(x, y, color);
        }
    }
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        for py in y..y + h {
            for px in x..x + w {
                self.dot(px, py, color);
            }
        }
    }
    /// A filled box whose corners are cut by `cut` pixels, with an outline around it.
    fn block(&mut self, (x, y): (i32, i32), (w, h): (i32, i32), cut: i32, line: Rgb, fill: Rgb) {
        for py in 0..h {
            for px in 0..w {
                let edge = |v: i32, size: i32| v.min(size - 1 - v);
                let corner = edge(px, w) + edge(py, h);
                if corner < cut {
                    continue;
                }
                let border = edge(px, w) == 0 || edge(py, h) == 0 || corner == cut;
                self.dot(x + px, y + py, if border { line } else { fill });
            }
        }
    }
    /// Rows of text art: `#` is painted, anything else is left alone.
    fn stamp(&mut self, x: i32, y: i32, rows: &[&str], color: Rgb) {
        for (dy, row) in rows.iter().enumerate() {
            for (dx, c) in row.bytes().enumerate() {
                if c == b'#' {
                    self.dot(x + dx as i32, y + dy as i32, color);
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Eyes {
    Open { dx: i32, dy: i32 },
    Closed,
    Happy,
    Sad,
    Wide,
}

#[derive(Clone, Copy, PartialEq)]
enum Arm {
    Down,
    Out,
    Up,
    Typing(bool),
}

/// Straight RGBA pixels of `mood` at animation frame `t`.
pub fn draw(mood: Mood, t: u64, colors: &Colors) -> Vec<u8> {
    let p = Paint::new(colors);
    let mut a = Art {
        px: vec![[0; 4]; SIZE * SIZE],
    };
    let beat = |every: u64, on: u64| t % every < on;
    let blink = t.is_multiple_of(37) || t % 37 == 3 && (t / 37).is_multiple_of(3);
    // How far the body is off the ground, and how much the head sinks towards it.
    let (mut lift, mut dip) = (0, i32::from(!beat(12, 6)));
    let mut eyes = Eyes::Open { dx: 0, dy: 0 };
    let (mut left, mut right) = (Arm::Down, Arm::Down);
    let mut sway = 0;
    match mood {
        Mood::Idle => {
            let dx = match (t / 16) % 9 {
                3 => -1,
                6 => 1,
                _ => 0,
            };
            eyes = Eyes::Open { dx, dy: 0 };
        }
        Mood::Sleeping => {
            eyes = Eyes::Closed;
            dip = 1 + i32::from(!beat(24, 12));
        }
        Mood::Working => {
            dip = i32::from(!beat(4, 2));
            eyes = Eyes::Open {
                dx: if (t / 6).is_multiple_of(2) { -1 } else { 1 },
                dy: 1,
            };
            (left, right) = (Arm::Typing(beat(2, 1)), Arm::Typing(!beat(2, 1)));
        }
        Mood::Waiting => {
            right = if beat(4, 2) { Arm::Up } else { Arm::Out };
            lift = if t % 16 < 4 {
                [0, 2, 3, 1][(t % 4) as usize]
            } else {
                0
            };
        }
        Mood::Alert => {
            eyes = Eyes::Wide;
            lift = [0, 2, 3, 2][(t % 4) as usize] * i32::from(t % 16 < 8);
            (left, right) = (Arm::Out, Arm::Out);
        }
        Mood::Happy => {
            eyes = Eyes::Happy;
            lift = [0, 2, 4, 3, 1, 0][(t % 6) as usize];
            (left, right) = if lift > 0 {
                (Arm::Up, Arm::Up)
            } else {
                (Arm::Out, Arm::Out)
            };
        }
        Mood::Sad => {
            eyes = Eyes::Sad;
            dip = 1 + i32::from(!beat(20, 10));
        }
        Mood::Held => {
            eyes = Eyes::Wide;
            (left, right) = (Arm::Up, Arm::Up);
            lift = 4;
            sway = if beat(6, 3) { -1 } else { 1 };
        }
    }
    if blink && matches!(eyes, Eyes::Open { .. }) {
        eyes = Eyes::Closed;
    }

    // Shadow on the ground: smaller the higher the hop.
    let (cx, ground) = (20, 37);
    let half = 9 - lift;
    for x in cx - half..cx + half {
        a.blend(x, ground, p.ink, 90);
        if (x - cx).abs() < half - 1 {
            a.blend(x, ground + 1, p.ink, 60);
        }
    }

    let y = ground - 1 - lift; // the soles
    // Legs
    for (x, out) in [(cx - 5, -1), (cx + 1, 1)] {
        let kick = if mood == Mood::Held { sway * out } else { 0 };
        a.rect(x + kick, y - 3, 4, 4, p.ink);
        a.rect(x + 1 + kick, y - 3, 2, 3, p.main_dark);
        a.rect(x + 1 + kick, y - 1, 2, 1, p.main);
    }
    // Body
    let body = y - 11 + (dip / 2);
    a.block((cx - 7, body), (14, 9), 2, p.ink, p.second);
    a.rect(cx - 5, body + 7, 10, 1, p.second_dark);
    a.rect(cx + 5, body + 3, 1, 4, p.second_dark);
    a.stamp(cx - 3, body + 3, &["#....#", "......", "#....#"], p.ink);
    a.stamp(
        cx - 4,
        body + 3,
        &[".#....#.", "#......#", ".#....#."],
        p.ink,
    );
    a.dot(cx, body + 3, p.ink);
    a.dot(cx - 1, body + 5, p.ink);
    a.dot(cx - 1, body + 4, p.ink);
    a.dot(cx, body + 4, p.ink);
    // Arms, unless they are at the keyboard (drawn after the laptop)
    let arm = |a: &mut Art, side: i32, pose: Arm| {
        let x = |n: i32| if side < 0 { cx - 8 - n } else { cx + 7 + n };
        let cells: &[(i32, i32)] = match pose {
            Arm::Down => &[(0, 2), (1, 3), (1, 4), (1, 5)],
            Arm::Out => &[(0, 2), (1, 2), (2, 3), (3, 3)],
            Arm::Up => &[(0, 2), (1, 1), (2, 0), (3, -1), (3, -2)],
            Arm::Typing(_) => &[],
        };
        for (n, dy) in cells {
            a.rect(x(*n) - 1, body + dy - 1, 3, 3, p.ink);
        }
        for (i, (n, dy)) in cells.iter().enumerate() {
            let hand = i + 1 == cells.len();
            a.dot(x(*n), body + dy, if hand { p.main_lit } else { p.main });
        }
    };
    arm(&mut a, -1, left);
    arm(&mut a, 1, right);

    // Head: neck, ears, shell, glass
    let head = body - 15 + dip;
    a.rect(cx - 2, head + 14, 4, 3, p.ink);
    for x in [cx - 13, cx + 10] {
        a.block((x, head + 4), (3, 7), 1, p.ink, p.second);
        a.rect(x + 1, head + 5, 1, 5, p.second);
    }
    a.block((cx - 11, head), (22, 15), 4, p.ink, p.main);
    a.rect(cx - 7, head + 1, 13, 1, p.main_lit);
    a.rect(cx - 9, head + 3, 1, 3, p.main_lit);
    a.rect(cx - 7, head + 13, 14, 1, p.main_dark);
    a.rect(cx + 9, head + 5, 1, 6, p.main_dark);
    a.block((cx - 8, head + 3), (16, 9), 2, p.ink, p.glass);
    a.dot(cx + 5, head + 4, p.main_dark);
    a.dot(cx + 6, head + 5, p.main_dark);
    // Antenna: the light blinks while there is something to say
    let busy = matches!(mood, Mood::Working | Mood::Waiting | Mood::Alert);
    let tip = if busy && beat(4, 2) { p.glow } else { p.second };
    let ax = cx + 6 + sway;
    a.rect(cx + 6, head - 2, 1, 3, p.ink);
    a.dot(ax, head - 4, tip);
    for (x, y) in [
        (ax - 1, head - 4),
        (ax + 1, head - 4),
        (ax, head - 5),
        (ax, head - 3),
    ] {
        a.dot(x, y, tip);
    }

    // Face
    let (ex, ey) = ([cx - 5, cx + 3], head + 5);
    for (i, x) in ex.into_iter().enumerate() {
        match eyes {
            Eyes::Open { dx, dy } => a.rect(x + dx, ey + dy, 2, 3, p.glow),
            Eyes::Wide => a.rect(x, ey - 1, 2, 5, p.glow),
            Eyes::Closed => a.rect(x - i32::from(i == 0), ey + 2, 3, 1, p.glow),
            Eyes::Happy => a.stamp(x - 1, ey, &[".##.", "#..#", "#..#"], p.glow),
            Eyes::Sad => {
                a.rect(x, ey + 1, 2, 2, p.glow);
                a.dot(if i == 0 { x - 1 } else { x + 2 }, ey + 2, p.glow);
            }
        }
    }
    match mood {
        Mood::Happy => a.rect(cx - 1, ey + 4, 2, 1, p.glow),
        Mood::Alert | Mood::Held => a.rect(cx - 1, ey + 3, 2, 2, p.glow),
        Mood::Sad => a.stamp(cx - 2, ey + 4, &[".##.", "#..#"], p.glow),
        Mood::Sleeping => {}
        _ if beat(10, 6) => a.rect(cx - 1, ey + 4, 2, 1, p.glow),
        _ => {}
    }

    // Props
    match mood {
        Mood::Working => {
            let top = y - 7;
            a.block((cx - 8, top), (16, 7), 1, p.ink, p.main_dark);
            a.rect(cx - 6, top + 1, 12, 1, p.main);
            a.stamp(cx - 3, top + 2, &["#...#", "#.#.#", ".#.#."], p.glow);
            a.rect(cx - 9, top + 7, 18, 1, p.ink);
            for (side, pose) in [(-1, left), (1, right)] {
                let up = i32::from(pose == Arm::Typing(true));
                let x = if side < 0 { cx - 9 } else { cx + 7 };
                a.rect(x - 1, top + 3 - up, 4, 4, p.ink);
                a.rect(x, top + 4 - up, 2, 2, p.main_lit);
            }
            // Bits of finished code float off
            for i in 0..3_u64 {
                let age = (t + i * 5) % 15;
                if age < 11 {
                    let x = [cx - 15, cx + 14, cx - 12][i as usize] + ((age / 3) % 2) as i32;
                    let color = if i == 1 { p.second } else { p.main };
                    a.rect(x, top + 2 - age as i32, 2, 1, color);
                }
            }
        }
        Mood::Waiting | Mood::Alert => {
            let hop = i32::from(beat(6, 3));
            let (x, y) = (cx - 14, head - 5 - hop);
            a.rect(x - 1, y - 1, 4, 9, p.ink);
            a.rect(x, y, 2, 4, p.second);
            a.rect(x, y + 5, 2, 2, p.second);
        }
        Mood::Sleeping => {
            for i in 0..2_u64 {
                let age = (t / 3 + i * 6) % 12;
                if age < 9 {
                    let (x, y) = (cx + 11 + (age / 3) as i32, head - 1 - age as i32);
                    a.stamp(x, y - 1, &["####", "..#.", ".#..", "####"], p.main_lit);
                }
            }
        }
        Mood::Happy => {
            for i in 0..8_u64 {
                let age = (t + i * 3) % 12;
                let x = 3 + ((i * 11 + (t + i * 3) / 12 * 7) % 34) as i32;
                let color = [p.main, p.second, p.glow][(i % 3) as usize];
                // Behind the robot, so its smile stays in view
                for x in x..=x + i32::from((age + i).is_multiple_of(2)) {
                    a.behind(x, 1 + age as i32 * 2, color);
                }
            }
        }
        Mood::Sad => {
            let fall = (t / 2 % 8) as i32;
            if fall < 6 {
                a.rect(cx + 12, head + 1 + fall, 2, 2, p.main_lit);
                a.dot(cx + 12, head + fall, p.main_lit);
            }
        }
        Mood::Idle | Mood::Held => {}
    }
    a.px.concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mood_draws_whole_frames_with_a_clear_corner_and_moves() {
        let colors = Colors::default();
        for mood in Mood::ALL {
            let frames: Vec<_> = (0..48).map(|t| draw(mood, t, &colors)).collect();
            for frame in &frames {
                assert_eq!(frame.len(), SIZE * SIZE * 4);
                assert_eq!(
                    &frame[SIZE * SIZE * 4 - 4..],
                    [0; 4],
                    "{mood:?} leaves the corner clear"
                );
                let middle = (20 * SIZE + 20) * 4;
                assert_eq!(frame[middle + 3], 255, "{mood:?} draws the robot");
            }
            assert!(
                frames.iter().any(|f| f != &frames[0]),
                "{mood:?} is animated"
            );
        }
    }

    #[test]
    fn the_robot_wears_the_theme() {
        let red = Colors {
            main: [200, 0, 0],
            ..Colors::default()
        };
        let frame = draw(Mood::Idle, 5, &red);
        assert!(frame.chunks_exact(4).any(|p| p == [200, 0, 0, 255]));
    }
}
