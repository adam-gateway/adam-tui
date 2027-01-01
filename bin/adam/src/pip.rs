//! Pip, the apple. Pictures are pixels; two pixels share one terminal cell (half blocks).
use crate::theme::Theme;
use ratatui::{buffer::Buffer, style::Color};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mood {
    Idle,
    Blink,
    Left,
    Right,
    Up,
    Ask,
    Happy,
    Oops,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Lime,
    Gala,
    Fuji,
    Russet,
}

const BIG: [&str; 14] = [
    ".........SLL....",
    "........SLLL....",
    "........SLL.....",
    "...GGGG.SGGGG...",
    "..GHHGGGGGGGGG..",
    ".GHHGGGGGGGGGGD.",
    ".GHGGGGGGGGGGGD.",
    ".GGG11GGGG22GGD.",
    ".GGG33GGGG44GGD.",
    ".GBBGG5665GGBBD.",
    ".GGGGGG77GGGGGD.",
    "..GGGGGGGGGGGD..",
    "...GGGGGGGGDD...",
    "....GGG..DDD....",
];
const SMALL: [&str; 6] = ["....SLL..", ".GGGSGGG.", "GHGGGGGGD", "GG1GGG2GD", "GBG565GBD", ".GGGGGDD."];

fn px(c: char, mood: Mood, k: Kind, big: bool, t: &Theme) -> Option<Color> {
    let (body, hi, lo) = match k {
        Kind::Lime => (Color::Rgb(0xc6, 0xf2, 0x1a), Color::Rgb(0xec, 0xff, 0x9a), Color::Rgb(0x94, 0xb8, 0x10)),
        Kind::Gala => (Color::Rgb(0xff, 0x7a, 0x66), Color::Rgb(0xff, 0xc2, 0xb0), Color::Rgb(0xcb, 0x50, 0x42)),
        Kind::Fuji => (Color::Rgb(0xff, 0xa8, 0xc2), Color::Rgb(0xff, 0xdc, 0xe6), Color::Rgb(0xd4, 0x74, 0x94)),
        Kind::Russet => (Color::Rgb(0xf0, 0xb4, 0x4c), Color::Rgb(0xff, 0xe0, 0xa0), Color::Rgb(0xbd, 0x84, 0x28)),
    };
    let eye = Color::Rgb(0x0b, 0x0c, 0x0e);

    let blush = match k {
        Kind::Gala => Color::Rgb(0xff, 0xb0, 0x9a),
        _ => Color::Rgb(0xff, 0x8f, 0x7a),
    };
    use Mood::*;
    let b = |on: bool| Some(if on { eye } else { body });
    match c {
        'G' => Some(body),
        'H' => Some(hi),
        'D' => Some(lo),
        'S' => Some(t.stem),
        'L' => Some(t.leaf),
        'B' => Some(if matches!(mood, Oops) { body } else { blush }),
        // eyes: 1 2 upper, 3 4 lower (the big picture only)
        '1' | '2' if !big => Some(if matches!(mood, Blink) { lo } else { eye }),
        '1' | '2' => match mood {
            Blink => Some(body),
            _ => Some(eye),
        },
        '3' | '4' => match mood {
            Happy => Some(body),
            _ => Some(eye),
        },
        '5' => match mood {
            Happy | Idle | Blink => b(big),
            _ => Some(body),
        },
        '6' => match mood {
            Happy => Some(if big { eye } else { Color::Rgb(0xb0, 0x30, 0x30) }),
            Ask | Oops => b(true),
            _ => b(!big),
        },
        '7' => match mood {
            Happy => Some(Color::Rgb(0xd0, 0x40, 0x40)),
            Idle | Blink | Left | Right | Up => b(true),
            Ask | Oops => b(true),
        },
        _ => None,
    }
}

/// Draws the picture with its top left pixel at column `x`, pixel row `y2` (two per cell). Nothing is drawn outside.
#[allow(clippy::too_many_arguments)] // Private, with two callers.
fn blit(buf: &mut Buffer, rows: &[String], x: i32, y2: i32, mood: Mood, k: Kind, big: bool, t: &Theme) {
    for (r, row) in rows.iter().enumerate() {
        for (c, ch) in row.chars().enumerate() {
            let Some(col) = px(ch, mood, k, big, t) else { continue };
            let (cx, py) = (x + c as i32, y2 + r as i32);
            if cx < 0 || py < 0 {
                continue;
            }
            let Some(cell) = buf.cell_mut((cx as u16, (py / 2) as u16)) else { continue };
            let under = if cell.bg == Color::Reset { t.bg } else { cell.bg };
            let (mut up, mut down) = match cell.symbol() {
                "▀" => (cell.fg, under),
                "▄" => (under, cell.fg),
                _ => (under, under),
            };
            if py % 2 == 0 {
                up = col
            } else {
                down = col
            }
            if down == t.bg {
                cell.set_symbol("▀").set_fg(up).set_bg(down);
            } else if up == t.bg {
                cell.set_symbol("▄").set_fg(down).set_bg(up);
            } else {
                cell.set_symbol("▀").set_fg(up).set_bg(down);
            }
        }
    }
}

fn look(row: &str, from: (char, char), by: i32) -> String {
    // move the eyes one pixel
    let v: Vec<char> = row.chars().collect();
    let mut o: Vec<char> = v.iter().map(|c| if *c == from.0 || *c == from.1 { 'G' } else { *c }).collect();
    for (i, c) in v.iter().enumerate() {
        if *c == from.0 || *c == from.1 {
            o[(i as i32 + by) as usize] = *c
        }
    }
    o.into_iter().collect()
}

pub fn big(buf: &mut Buffer, x: i32, y2: i32, mood: Mood, k: Kind, t: &Theme) {
    let mut rows: Vec<String> = BIG.iter().map(|s| s.to_string()).collect();
    let d = match mood {
        Mood::Left => -1,
        Mood::Right => 1,
        _ => 0,
    };
    if d != 0 {
        rows[7] = look(&rows[7], ('1', '2'), d);
        rows[8] = look(&rows[8], ('3', '4'), d);
    }
    if mood == Mood::Up {
        let a = rows[7].clone();
        rows[6] = ".GHG11GGGG22GGD.".into();
        rows[7] = a;
        rows[8] = ".GGGGGGGGGGGGGD.".into();
    }
    blit(buf, &rows, x, y2, mood, k, true, t);
}

pub fn small(buf: &mut Buffer, x: i32, y2: i32, mood: Mood, k: Kind, t: &Theme) {
    let mut rows: Vec<String> = SMALL.iter().map(|s| s.to_string()).collect();
    let d = match mood {
        Mood::Left => -1,
        Mood::Right => 1,
        _ => 0,
    };
    if d != 0 {
        rows[3] = look(&rows[3], ('1', '2'), d)
    }
    if mood == Mood::Up {
        rows[2] = "GH1GGG2GD".into();
        rows[3] = "GGGGGGGGD".into()
    }
    blit(buf, &rows, x, y2, mood, k, false, t);
}

const WORD: [&str; 8] = [
    "..............##..............",
    "..............##..............",
    ".####....#######...####...####.###.",
    "....##..##....##......##..##.##.##",
    ".#####..##....##...#####..##.##.##",
    "##..##..##....##..##..##..##.##.##",
    ".#####...#######...#####..##.##.##",
    "",
];
pub const WORD_W: u16 = 35;
pub fn word(buf: &mut Buffer, x: u16, y: u16, t: &Theme) {
    for r in (0..8).step_by(2) {
        for c in 0..WORD_W as usize {
            let on = |r: usize| WORD[r].as_bytes().get(c) == Some(&b'#');
            let s = match (on(r), on(r + 1)) {
                (true, true) => "█",
                (true, false) => "▀",
                (false, true) => "▄",
                _ => continue,
            };
            if let Some(cell) = buf.cell_mut((x + c as u16, y + r as u16 / 2)) {
                cell.set_symbol(s).set_fg(t.ink);
            }
        }
    }
}
