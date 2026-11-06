//! Writes a preview of every mood as a 32-bit BMP: `cargo run -p buddy-core --example mood_sheet -- out.bmp`

use buddy_core::sprite::{draw, draw_count, Canvas, ART_H, ART_W};
use buddy_core::Mood;

const SCALE: usize = 6;
const COLS: usize = 4;
const CELL_W: usize = (ART_W + 2) * SCALE;
const CELL_H: usize = (ART_H + 2) * SCALE;
const BACKGROUND: u32 = 0xFF3B4252;

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "moods.bmp".into());
    let (w, h) = (CELL_W * COLS, CELL_H * Mood::ALL.len().div_ceil(COLS));
    let mut px = vec![BACKGROUND; w * h];
    for (i, mood) in Mood::ALL.iter().enumerate() {
        let mut c = Canvas::new();
        draw(&mut c, *mood, 1);
        draw_count(&mut c, usize::from(*mood != Mood::Sleep) * 2, *mood == Mood::Wait);
        let (ox, oy) = ((i % COLS) * CELL_W + SCALE, (i / COLS) * CELL_H + SCALE);
        for y in 0..ART_H * SCALE {
            for x in 0..ART_W * SCALE {
                let p = c.px[(y / SCALE) * ART_W + x / SCALE];
                if p != 0 {
                    px[(oy + y) * w + ox + x] = p;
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
