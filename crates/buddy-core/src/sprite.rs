//! The pixel capybara with a sprout on its head, plus its speech bubble. Drawn entirely in code.
//!
//! Poses are small text grids so the art stays reviewable in a diff. Each letter is one art pixel.

use crate::model::Mood;

pub const ART_W: usize = 74;
pub const ART_H: usize = 46;

/// Left edge of the character, and the row its feet stand on.
const ORIGIN_X: i32 = 24;
const GROUND_Y: i32 = ART_H as i32 - 2;

const INK: u32 = 0xFF1F110D;
const FUR: u32 = 0xFFBA6F3E;
const FUR_LIGHT: u32 = 0xFFF0B58A;
const FUR_SHADE: u32 = 0xFF96563A;
const MUZZLE: u32 = 0xFF6B3A2E;
const LEG: u32 = 0xFF4D2B25;
const STEM: u32 = 0xFF3C8A4E;
const LEAF: u32 = 0xFF6CCB5F;
const LEAF_DARK: u32 = 0xFF4CA64A;
const WHITE: u32 = 0xFFFFFFFF;
const SPARK: u32 = 0xFFFFE27A;
const ALERT: u32 = 0xFFE5484D;
const AMBER: u32 = 0xFFFFB347;
const WATER: u32 = 0xFF4FA3E0;
const WATER_LIGHT: u32 = 0xFF9AD3F5;
const HEART: u32 = 0xFFFF7A9C;
const PAPER: u32 = 0xFFFFF8E8;
/// Soft white, premultiplied, so the dark outline stays visible on dark windows.
const HALO: u32 = 0x38383838;

const STAND: [&str; 12] = [
    "...........kk.kk.....",
    "...........kdkbbkkk..",
    "..........kkbbbbbbbk.",
    "..........kbbbwebbbbk",
    "..........kbbbeebbnnk",
    "...kkkkkkkkbbbbbbnnnk",
    "..khhbbbbbbbbbbbbbnnk",
    ".khbbbbbbbbbbbbbbkkk.",
    ".kbbbbbbbbbbbbbbk....",
    ".kbbbbbbbbbbbbbbk....",
    ".kbbbdbbbbbbbbddk....",
    ".kbbddddddddddddk....",
];

const LEGS_STILL: [&str; 4] = [
    ".kbdkDDkkkkbdkDDk....",
    ".kDDkDDk..kDDkDDk....",
    ".kDDkkDDk.kDDkkDDk...",
    ".kkkk.kkk.kkkk.kkk...",
];

const LEGS_STRIDE: [&str; 4] = [
    "..kbdDDkkkkkbdDDk....",
    ".kDDkkDDk.kDDkkDDk...",
    "kDDk..kDDkDDk..kDDk..",
    "kkkk...kkkkk....kkk..",
];

const LEGS_PASS: [&str; 4] = [
    "..kbdkDDkkkbdkDDk....",
    "..kDDkDDk.kDDkDDk....",
    "..kDDkDDk.kDDkDDk....",
    "..kkkkkkk.kkkkkkk....",
];

const SIT: [&str; 15] = [
    "..........kk.kk....",
    "..........kdkbbkk..",
    ".........kkbbbbbbk.",
    ".........kbbbwebbbk",
    ".........kbbbeebnnk",
    ".......kkkbbbbbbnnk",
    ".....kkbbbbbbbbbnnk",
    "....khhbbbbbbbbkkk.",
    "...khbbbbbbbbbbk...",
    "..kbbbbbbbbbbbbk...",
    ".kbbbbbbkbbbbbdk...",
    ".kbbbbbbbkbbbdkk...",
    ".kbbbbbbbbkDDkDDk..",
    ".kbddddddkDDkkDDk..",
    "..kkkkkkkkkkkkkkkk.",
];

const LOAF: [&str; 10] = [
    "....kkkkkkkk............",
    "..kkhhbbbbbbkk...kk.kk..",
    ".khhbbbbbbbbbbkkkdkbbkk.",
    ".kbbbbbbbbbbbbbbbbbbbbbk",
    "kbbbbbbbbbbbbbbbbbbbbnnk",
    "kbbbbbbbbkbbbbbbbbbbnnnk",
    "kbbbbbbbbbkbbbbbbbbbnnnk",
    "kbbbbbbbbbbkdbbkbbbbnnk.",
    ".kbbbddddddddddkkkkkkk..",
    "..kkkkkkkkkkkkkkkkkk....",
];

const SWIM: [&str; 9] = [
    "....kkkkkkkkk.kk.kk...",
    "...khhbbbbbbbkkdkbbkk.",
    "..khbbbbbbbbbbbbbbbbbk",
    ".kbbbbbbbbbbbbbbbbbbbk",
    ".kbbbbbbbbbbbbbbbbbnnk",
    ".kbbbbbbbbbbbbbbbbbnnk",
    ".kbbbbbbbbbbbbbbbbbnnk",
    "..kbdddbbdddbbdddbkkk.",
    "...kdkkddkkddkkddk....",
];

/// Refresh rate per mood. Slow moods cost almost nothing, and the character never freezes.
pub fn frame_ms(mood: Mood) -> u32 {
    match mood {
        Mood::Sleep | Mood::Unknown => 500,
        Mood::Quiet => 300,
        Mood::Wait | Mood::Happy | Mood::Worried => 250,
        Mood::Work => 150,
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

    fn stamp(&mut self, rows: &[&str], x0: i32, y0: i32) {
        for (y, row) in rows.iter().enumerate() {
            for (x, ch) in row.bytes().enumerate() {
                let col = match ch {
                    b'k' | b'e' => INK,
                    b'b' => FUR,
                    b'h' => FUR_LIGHT,
                    b'd' => FUR_SHADE,
                    b'n' => MUZZLE,
                    b'D' => LEG,
                    b'w' => WHITE,
                    _ => continue,
                };
                self.set(x0 + x as i32, y0 + y as i32, col);
            }
        }
    }

    /// Add a one-pixel soft edge around everything drawn so far.
    fn halo(&mut self) {
        let source = self.px.clone();
        let solid = |x: i32, y: i32| {
            x >= 0
                && y >= 0
                && (x as usize) < ART_W
                && (y as usize) < ART_H
                && source[y as usize * ART_W + x as usize] != 0
        };
        for y in 0..ART_H as i32 {
            for x in 0..ART_W as i32 {
                if !solid(x, y) && (solid(x - 1, y) || solid(x + 1, y) || solid(x, y - 1) || solid(x, y + 1)) {
                    self.set(x, y, HALO);
                }
            }
        }
    }
}

const STILL_H: i32 = (STAND.len() + LEGS_STILL.len()) as i32;

fn standing(c: &mut Canvas, lift: i32, legs: &[&str; 4]) -> i32 {
    let top = GROUND_Y - STILL_H + 1 - lift;
    c.stamp(&STAND, ORIGIN_X, top);
    c.stamp(legs, ORIGIN_X, top + STAND.len() as i32);
    top
}

fn sitting(c: &mut Canvas, lift: i32) -> i32 {
    let top = GROUND_Y - SIT.len() as i32 + 1 - lift;
    c.stamp(&SIT, ORIGIN_X, top);
    top
}

fn sprout(c: &mut Canvas, x: i32, y: i32, sway: i32, droop: bool) {
    c.rect(x, y - 2, x, y, STEM);
    if droop {
        c.rect(x + 1, y - 3, x + 2, y - 3, LEAF_DARK);
        c.rect(x + 3, y - 2, x + 3, y - 1, LEAF);
        c.rect(x - 2, y - 3, x - 1, y - 3, LEAF_DARK);
        c.rect(x - 3, y - 2, x - 3, y - 1, LEAF);
    } else {
        c.rect(x + 1 + sway, y - 4, x + 3 + sway, y - 3, LEAF);
        c.set(x + 1 + sway, y - 2, LEAF_DARK);
        c.rect(x - 3 + sway, y - 3, x - 1 + sway, y - 2, LEAF);
        c.set(x - 1 + sway, y - 1, LEAF_DARK);
    }
}

/// Replace the open eye of `STAND` or `SIT` with a blink or a happy curve.
fn eye_closed(c: &mut Canvas, x: i32, y: i32) {
    c.rect(x, y, x + 1, y + 1, FUR);
    c.rect(x, y + 1, x + 1, y + 1, INK);
}

fn eye_happy(c: &mut Canvas, x: i32, y: i32) {
    c.rect(x, y, x + 1, y + 1, FUR);
    c.rect(x, y, x + 1, y, INK);
}

fn letter_z(c: &mut Canvas, x: i32, y: i32) {
    c.rect(x, y, x + 3, y, WHITE);
    c.set(x + 2, y + 1, WHITE);
    c.set(x + 1, y + 2, WHITE);
    c.rect(x, y + 3, x + 3, y + 3, WHITE);
}

fn heart(c: &mut Canvas, x: i32, y: i32) {
    c.set(x, y, HEART);
    c.set(x + 2, y, HEART);
    c.rect(x, y + 1, x + 2, y + 1, HEART);
    c.set(x + 1, y + 2, HEART);
}

fn water(c: &mut Canvas, y: i32, t: u32) {
    for x in 0..30 {
        let phase = (x + (t as i32 / 2)) % 8;
        let wave = i32::from(phase < 4);
        c.set(ORIGIN_X - 4 + x, y + wave, WATER);
        c.set(ORIGIN_X - 4 + x, y + wave + 1, WATER);
        if phase == 1 {
            c.set(ORIGIN_X - 4 + x, y + wave - 1, WATER_LIGHT);
        }
    }
}

/// Draw the character for one animation step.
pub fn draw(c: &mut Canvas, mood: Mood, t: u32) {
    let f = (t % 4) as usize;
    let hop = [0, 1, 2, 1][f];
    let sway = [0, 1, 0, -1][f];
    let right = ORIGIN_X + 25;
    match mood {
        Mood::Sleep => {
            let top = GROUND_Y - LOAF.len() as i32 + 1;
            if f >= 2 {
                // Breathing: the back drops by a pixel.
                c.stamp(&LOAF[..5], ORIGIN_X, top + 1);
                c.stamp(&LOAF[6..], ORIGIN_X, top + 6);
            } else {
                c.stamp(&LOAF, ORIGIN_X, top);
            }
            let top = top + i32::from(f >= 2);
            c.rect(ORIGIN_X + 15, top + 4, ORIGIN_X + 17, top + 4, INK);
            sprout(c, ORIGIN_X + 16, top + 1, 0, false);
            let z = (t % 8) as i32;
            letter_z(c, right + 1 + z / 2, top - z);
        }
        Mood::Work => {
            let legs = [&LEGS_STILL, &LEGS_STRIDE, &LEGS_PASS, &LEGS_STRIDE][f];
            let top = standing(c, i32::from(f % 2 == 1), legs);
            if t % 24 == 23 {
                eye_closed(c, ORIGIN_X + 14, top + 3);
            }
            sprout(c, ORIGIN_X + 14, top, sway, false);
            if t % 4 < 2 {
                c.set(right + 1, top + 2 + f as i32, SPARK);
                c.set(right + 3, top + f as i32, SPARK);
                c.set(right + 4, top + 3 + f as i32, SPARK);
            }
        }
        Mood::Quiet => {
            let bob = i32::from((t / 2) % 2 == 1);
            let top = GROUND_Y - SWIM.len() as i32 - 1 + bob;
            c.stamp(&SWIM, ORIGIN_X, top);
            c.rect(ORIGIN_X + 15, top + 3, ORIGIN_X + 16, top + 4, INK);
            c.set(ORIGIN_X + 15, top + 3, WHITE);
            sprout(c, ORIGIN_X + 16, top - 1, [0, 1, 0, -1][(t / 2 % 4) as usize], false);
            water(c, GROUND_Y - 2, t);
        }
        Mood::Wait => {
            let top = sitting(c, hop);
            sprout(c, ORIGIN_X + 13, top, sway, false);
            c.rect(right, top, right + 1, top + 6, ALERT);
            c.rect(right, top + 8, right + 1, top + 9, ALERT);
        }
        Mood::Happy => {
            let top = standing(c, hop, &LEGS_STILL);
            eye_happy(c, ORIGIN_X + 14, top + 3);
            sprout(c, ORIGIN_X + 14, top, sway, false);
            heart(c, right + 1, top + 3 - f as i32);
            if t % 8 > 3 {
                heart(c, right + 5, top + 6 - f as i32);
            }
        }
        Mood::Worried => {
            let top = sitting(c, 0);
            sprout(c, ORIGIN_X + 13, top, 0, true);
            let d = (t % 6) as i32;
            c.set(right - 3, top + 1 + d, WATER_LIGHT);
            c.rect(right - 4, top + 2 + d, right - 2, top + 3 + d, WATER);
        }
        Mood::Unknown => {
            let top = sitting(c, 0);
            if t % 12 == 11 {
                eye_closed(c, ORIGIN_X + 13, top + 3);
            }
            sprout(c, ORIGIN_X + 13, top, 0, false);
            c.rect(right, top, right + 3, top, WHITE);
            c.rect(right + 3, top, right + 3, top + 3, WHITE);
            c.rect(right + 1, top + 3, right + 3, top + 3, WHITE);
            c.rect(right + 1, top + 3, right + 1, top + 5, WHITE);
            c.rect(right + 1, top + 7, right + 1, top + 8, WHITE);
        }
    }
}

fn glyph(ch: char) -> Option<[u8; 5]> {
    Some(match ch {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 3, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 2, 2, 2],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [6, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 6, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '~' => [0, 6, 3, 0, 0],
        '%' => [5, 1, 2, 4, 5],
        '-' => [0, 0, 7, 0, 0],
        '!' => [2, 2, 2, 0, 2],
        '.' => [0, 0, 0, 0, 2],
        ' ' => [0, 0, 0, 0, 0],
        _ => return None,
    })
}

/// The most characters one bubble line can hold.
pub const MAX_BUBBLE_CHARS: usize = (ART_W - 5) / 4;

fn fit(s: &str) -> String {
    s.chars().take(MAX_BUBBLE_CHARS).collect()
}

fn text_width(s: &str) -> i32 {
    (s.chars().count() as i32 * 4 - 1).max(0)
}

fn text(c: &mut Canvas, x: i32, y: i32, s: &str, col: u32) {
    let mut cx = x;
    for ch in s.chars() {
        if let Some(rows) = glyph(ch.to_ascii_uppercase()) {
            for (dy, row) in rows.iter().enumerate() {
                for dx in 0..3 {
                    if row & (4 >> dx) != 0 {
                        c.set(cx + dx, y + dy as i32, col);
                    }
                }
            }
        }
        cx += 4;
    }
}

/// Number badge beside the character. Nothing is drawn for zero.
pub fn draw_count(c: &mut Canvas, n: usize, alert: bool) {
    if n == 0 {
        return;
    }
    let x = ORIGIN_X + 29;
    let y = GROUND_Y - 8;
    c.rect(x, y + 1, x + 6, y + 7, INK);
    c.rect(x + 1, y, x + 5, y + 8, INK);
    text(c, x + 2, y + 2, &n.min(9).to_string(), if alert { AMBER } else { WHITE });
}

/// Speech bubble above the character, with one or two short lines.
pub fn draw_bubble(c: &mut Canvas, top: &str, bottom: Option<&str>, alert: bool) {
    // Too much text must never hurt the character, so it is cut to fit.
    let top = fit(top);
    let bottom = bottom.map(fit);
    let lines = 1 + i32::from(bottom.is_some());
    let inner = text_width(&top).max(bottom.as_deref().map_or(0, text_width));
    let (w, h) = (inner + 6, lines * 7 + 3);
    let centre = ORIGIN_X + 12;
    let x0 = (centre - w / 2).clamp(0, ART_W as i32 - w);
    let y0 = 0;
    let (x1, y1) = (x0 + w - 1, y0 + h - 1);
    c.rect(x0 + 1, y0, x1 - 1, y1, INK);
    c.rect(x0, y0 + 1, x1, y1 - 1, INK);
    c.rect(x0 + 1, y0 + 1, x1 - 1, y1 - 1, PAPER);
    c.rect(centre - 1, y1, centre + 1, y1, PAPER);
    c.rect(centre - 2, y1 + 1, centre + 2, y1 + 1, INK);
    c.rect(centre - 1, y1 + 1, centre + 1, y1 + 1, PAPER);
    c.rect(centre - 1, y1 + 2, centre + 1, y1 + 2, INK);
    c.set(centre, y1 + 2, PAPER);
    c.set(centre, y1 + 3, INK);
    let line = |s: &str| x0 + (w - text_width(s)) / 2;
    text(c, line(&top), y0 + 3, &top, if alert { ALERT } else { INK });
    if let Some(b) = bottom.as_deref() {
        text(c, line(b), y0 + 10, b, INK);
    }
}

/// Finish a frame.
pub fn finish(c: &mut Canvas) {
    c.halo();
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

/// The head and sprout alone, for a small tray icon.
pub fn draw_portrait(c: &mut Canvas) {
    let top = standing(c, 0, &LEGS_STILL);
    sprout(c, ORIGIN_X + 14, top, 0, false);
}

/// Square crop around the portrait. Exactly half of a 32-pixel icon, so pixels stay crisp.
pub const ICON_CROP: (usize, usize, usize) = (32, 25, 16);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mood_draws_something_in_every_frame() {
        for mood in Mood::ALL {
            for t in 0..32 {
                let mut c = Canvas::new();
                draw(&mut c, mood, t);
                assert!(c.px.iter().any(|p| *p != 0), "{mood:?} frame {t} is empty");
            }
        }
    }

    #[test]
    fn bubble_text_is_all_drawable() {
        for ch in "~60% 2-6 MIN LEFT NEEDS YOU BACKGROUND JOB RUNNING DONE! FAILED WORKING H".chars() {
            assert!(glyph(ch).is_some(), "no glyph for {ch}");
        }
    }

    #[test]
    fn the_longest_allowed_line_fits_the_canvas() {
        assert!(text_width(&"X".repeat(MAX_BUBBLE_CHARS)) + 6 <= ART_W as i32);
    }

    #[test]
    fn oversized_text_is_cut_instead_of_crashing() {
        let mut c = Canvas::new();
        let long = "RUNNING 123456789 MINUTES AND THEN SOME MORE TEXT";
        draw_bubble(&mut c, long, Some(long), true);
        assert!(c.px.iter().any(|p| *p != 0));
    }

    #[test]
    fn poses_are_rectangular() {
        for rows in [&STAND[..], &LEGS_STILL, &LEGS_STRIDE, &LEGS_PASS, &SIT, &LOAF, &SWIM] {
            assert!(rows.iter().all(|r| r.len() == rows[0].len()));
        }
    }
}
