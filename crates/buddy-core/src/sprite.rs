//! The pixel capybara with a sprout on its head. An original character, drawn entirely in code.

use crate::model::Mood;

pub const ART_W: usize = 38;
pub const ART_H: usize = 25;

const INK: u32 = 0xFF2E1F16;
const FUR: u32 = 0xFFB9834E;
const FUR_LIGHT: u32 = 0xFFD3A673;
const FUR_DARK: u32 = 0xFF8E5F35;
const NOSE: u32 = 0xFF4A2E20;
const STEM: u32 = 0xFF3C8A4E;
const LEAF: u32 = 0xFF6CCB5F;
const LEAF_DARK: u32 = 0xFF4CA64A;
const WHITE: u32 = 0xFFFFFFFF;
const SPARK: u32 = 0xFFFFE27A;
const ALERT: u32 = 0xFFFF5A5A;
const AMBER: u32 = 0xFFFFB347;
const WATER: u32 = 0xFF7CC8F2;
const HEART: u32 = 0xFFFF7A9C;

/// Side view, facing right.
const BODY: [&str; 14] = [
    "..................oo......",
    ".........oooooooooddooo...",
    "......ooobbbbbbbbbbbbbbooo",
    "....oobbbbbbbbbbbbbbbbbbbo",
    "...obbbbbbbbbbbbbbbbbbbbbo",
    "..obbbbbbbbbbbbbbbbbbbbbbo",
    "..obbbbbbbbbbbbbbbbbbbdddo",
    ".obbbbbbbbbbbbbbbbbbbddddo",
    ".obbbbbbbbbbbbbbbbbbbddnno",
    ".obbbbbbbbbbbbbbbbbbbbdddo",
    ".obbbbbbbbbbbbbbbbbbbbooo.",
    "..obblllllllllllllbbbo....",
    "...oobbbbbbbbbbbbbboo.....",
    ".....oooooooooooooo.......",
];

/// Refresh rate per mood. Slow moods cost almost nothing, and the character never freezes.
pub fn frame_ms(mood: Mood) -> u32 {
    match mood {
        Mood::Sleep | Mood::Unknown => 500,
        Mood::Quiet => 400,
        Mood::Wait | Mood::Happy | Mood::Worried => 250,
        Mood::Work => 125,
    }
}

pub struct Canvas {
    pub px: Vec<u32>,
}

impl Default for Canvas {
    fn default() -> Self {
        Canvas { px: vec![0; ART_W * ART_H] }
    }
}

impl Canvas {
    pub fn new() -> Self {
        Self::default()
    }

    fn set(&mut self, x: i32, y: i32, c: u32) {
        if x >= 0 && y >= 0 && (x as usize) < ART_W && (y as usize) < ART_H {
            self.px[y as usize * ART_W + x as usize] = c;
        }
    }

    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.set(x, y, c);
            }
        }
    }
}

const LEFT: i32 = 1;

fn body(c: &mut Canvas, top: i32) {
    for (y, row) in BODY.iter().enumerate() {
        for (x, ch) in row.bytes().enumerate() {
            let col = match ch {
                b'o' => INK,
                b'b' => FUR,
                b'd' => FUR_DARK,
                b'l' => FUR_LIGHT,
                b'n' => NOSE,
                _ => continue,
            };
            c.set(LEFT + x as i32, top + y as i32, col);
        }
    }
}

fn legs(c: &mut Canvas, top: i32, step: i32) {
    // Near legs swap with far legs on each step.
    let foot = top + 14;
    for (x, lift) in [(5, step), (9, 1 - step), (14, 1 - step), (18, step)] {
        c.rect(LEFT + x, foot - 1, LEFT + x + 2, foot + 1 - lift, INK);
        c.rect(LEFT + x + 1, foot - 1, LEFT + x + 1, foot - lift, FUR_DARK);
    }
}

fn sprout(c: &mut Canvas, top: i32, sway: i32, droop: bool) {
    let x = LEFT + 15;
    let y = top + 1;
    c.rect(x, y - 3, x, y, STEM);
    if droop {
        c.rect(x + 1, y - 3, x + 3, y - 3, LEAF_DARK);
        c.rect(x + 3, y - 2, x + 4, y - 1, LEAF);
        c.rect(x - 3, y - 3, x - 1, y - 3, LEAF_DARK);
        c.rect(x - 4, y - 2, x - 3, y - 1, LEAF);
    } else {
        c.rect(x + 1 + sway, y - 5, x + 3 + sway, y - 4, LEAF);
        c.set(x + 1 + sway, y - 3, LEAF_DARK);
        c.rect(x - 3 + sway, y - 4, x - 1 + sway, y - 3, LEAF);
        c.set(x - 1 + sway, y - 2, LEAF_DARK);
    }
}

fn eye_open(c: &mut Canvas, top: i32) {
    c.rect(LEFT + 19, top + 4, LEFT + 20, top + 5, INK);
    c.set(LEFT + 19, top + 4, WHITE);
}

fn eye_closed(c: &mut Canvas, top: i32) {
    c.rect(LEFT + 18, top + 5, LEFT + 20, top + 5, INK);
}

fn letter_z(c: &mut Canvas, x: i32, y: i32) {
    c.rect(x, y, x + 2, y, WHITE);
    c.set(x + 1, y + 1, WHITE);
    c.rect(x, y + 2, x + 2, y + 2, WHITE);
}

fn heart(c: &mut Canvas, x: i32, y: i32) {
    c.rect(x, y, x, y, HEART);
    c.rect(x + 2, y, x + 2, y, HEART);
    c.rect(x, y + 1, x + 2, y + 1, HEART);
    c.set(x + 1, y + 2, HEART);
}

/// Draw the character for one animation step.
pub fn draw(c: &mut Canvas, mood: Mood, t: u32) {
    let f = (t % 4) as i32;
    match mood {
        Mood::Sleep => {
            let top = 9 + i32::from(f >= 2);
            sprout(c, top, 0, false);
            body(c, top);
            c.rect(LEFT + 4, 23, LEFT + 21, 23, INK); // Lying down: no legs.
            eye_closed(c, top);
            let z = (t % 8) as i32;
            letter_z(c, 28 + z / 2, 7 - z / 2);
        }
        Mood::Work => {
            let top = 8 + (f % 2);
            sprout(c, top, [0, 1, 0, -1][f as usize], false);
            body(c, top);
            legs(c, top, f / 2 % 2);
            if t % 24 == 23 {
                eye_closed(c, top);
            } else {
                eye_open(c, top);
            }
            if t % 4 < 2 {
                c.set(30, 8 + f, SPARK);
                c.set(29, 6 + f, SPARK);
                c.set(32, 7 + f, SPARK);
            }
        }
        Mood::Quiet => {
            let top = 8;
            sprout(c, top, 0, false);
            body(c, top);
            legs(c, top, ((t / 2) % 2) as i32);
            eye_open(c, top);
            for i in 0..=(t % 4) as i32 {
                c.rect(27 + i * 2, 12, 27 + i * 2, 12, WHITE);
            }
        }
        Mood::Wait => {
            let top = 8 - [0, 1, 2, 1][f as usize];
            sprout(c, top, [0, 1, 0, -1][f as usize], false);
            body(c, top);
            legs(c, top, 0);
            c.rect(LEFT + 19, top + 3, LEFT + 20, top + 5, INK);
            c.set(LEFT + 19, top + 3, WHITE);
            c.rect(LEFT + 18, top + 1, LEFT + 20, top + 1, INK);
            c.rect(30, top - 4, 31, top + 3, ALERT);
            c.rect(30, top + 5, 31, top + 6, ALERT);
        }
        Mood::Happy => {
            let top = 8 - [0, 1, 2, 1][f as usize];
            sprout(c, top, [0, 1, 0, -1][f as usize], false);
            body(c, top);
            legs(c, top, 0);
            c.set(LEFT + 18, top + 5, INK);
            c.rect(LEFT + 19, top + 4, LEFT + 20, top + 4, INK);
            c.set(LEFT + 21, top + 5, INK);
            heart(c, 29, 6 - f);
            if t % 8 > 3 {
                heart(c, 33, 9 - f);
            }
        }
        Mood::Worried => {
            let top = 8;
            sprout(c, top, 0, true);
            body(c, top);
            legs(c, top, 0);
            eye_open(c, top);
            c.rect(LEFT + 18, top + 2, LEFT + 20, top + 2, INK);
            let d = (t % 6) as i32;
            c.set(LEFT + 23, top + d, WATER);
            c.rect(LEFT + 22, top + 1 + d, LEFT + 24, top + 2 + d, WATER);
        }
        Mood::Unknown => {
            let top = 8;
            sprout(c, top, 0, false);
            body(c, top);
            legs(c, top, 0);
            eye_open(c, top);
            c.rect(29, 3, 32, 3, WHITE);
            c.rect(32, 3, 32, 6, WHITE);
            c.rect(30, 6, 32, 6, WHITE);
            c.rect(30, 6, 30, 8, WHITE);
            c.rect(30, 10, 30, 11, WHITE);
        }
    }
}

const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 3, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 2, 2, 2],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

/// Number badge beside the character. Nothing is drawn for zero.
pub fn draw_count(c: &mut Canvas, n: usize, alert: bool) {
    if n == 0 {
        return;
    }
    c.rect(29, 16, 35, 24, INK);
    c.rect(30, 15, 34, 15, INK);
    let col = if alert { AMBER } else { WHITE };
    for (y, row) in DIGITS[n.min(9)].iter().enumerate() {
        for x in 0..3 {
            if row & (4 >> x) != 0 {
                c.set(31 + x, 18 + y as i32, col);
            }
        }
    }
}

/// Mood colour for the tray icon's corner dot, when one is needed.
pub fn mood_dot(mood: Mood) -> Option<u32> {
    match mood {
        Mood::Wait => Some(AMBER),
        Mood::Worried => Some(ALERT),
        Mood::Work | Mood::Quiet => Some(LEAF),
        Mood::Unknown => Some(WHITE),
        Mood::Sleep | Mood::Happy => None,
    }
}

/// Square crop around the head and sprout, for a small tray icon.
pub const ICON_CROP: (usize, usize, usize) = (6, 3, 22);
