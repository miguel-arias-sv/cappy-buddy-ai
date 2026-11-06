//! Writes a preview of every mood as a 32-bit BMP: `cargo run -p buddy-core --example mood_sheet -- out.bmp`

use buddy_core::sprite::{draw, draw_bubble, draw_count, finish, Canvas, ART_H, ART_W};
use buddy_core::Mood;

const SCALE: usize = 4;
const COLS: usize = 4;
const CELL_W: usize = (ART_W + 2) * SCALE;
const CELL_H: usize = (ART_H + 2) * SCALE;
const BACKGROUND: u32 = 0xFF3B4252;

fn sample(mood: Mood) -> (Option<(&'static str, Option<&'static str>)>, usize) {
    match mood {
        Mood::Sleep => (None, 0),
        Mood::Work => (Some(("~60%", Some("2-6 MIN LEFT"))), 1),
        Mood::Quiet => (Some(("BACKGROUND JOB", Some("RUNNING 12 MIN"))), 1),
        Mood::Wait => (Some(("NEEDS YOU", Some("WAITING 2 MIN"))), 1),
        Mood::Happy => (Some(("DONE!", None)), 0),
        Mood::Worried => (Some(("FAILED", None)), 1),
        Mood::Unknown => (None, 1),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).cloned().unwrap_or_else(|| "moods.bmp".into());
    let step: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let (w, h) = (CELL_W * COLS, CELL_H * Mood::ALL.len().div_ceil(COLS));
    let mut px = vec![BACKGROUND; w * h];
    for (i, mood) in Mood::ALL.iter().enumerate() {
        let mut c = Canvas::new();
        draw(&mut c, *mood, step);
        let (bubble, count) = sample(*mood);
        draw_count(&mut c, count, *mood == Mood::Wait);
        finish(&mut c);
        if let Some((top, bottom)) = bubble {
            draw_bubble(&mut c, top, bottom, *mood == Mood::Wait);
        }
        let (ox, oy) = ((i % COLS) * CELL_W + SCALE, (i / COLS) * CELL_H + SCALE);
        for y in 0..ART_H * SCALE {
            for x in 0..ART_W * SCALE {
                let p = c.px[(y / SCALE) * ART_W + x / SCALE];
                let a = p >> 24;
                if a == 255 {
                    px[(oy + y) * w + ox + x] = p;
                } else if a > 0 {
                    let under = px[(oy + y) * w + ox + x];
                    let mix = |s: u32| {
                        let channel = (under >> s) & 255;
                        ((p >> s) & 255) + channel * (255 - a) / 255
                    };
                    px[(oy + y) * w + ox + x] = 0xFF00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0);
                }
            }
        }
    }
    let size = (px.len() * 4) as u32;
    let mut out = Vec::with_capacity(54 + size as usize);
    out.extend(b"BM");
    out.extend((54 + size).to_le_bytes());
    out.extend([0u8; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((-(h as i32)).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend([0u8; 16]);
    for p in px {
        out.extend(p.to_le_bytes());
    }
    std::fs::write(path, out).expect("write preview");
}
