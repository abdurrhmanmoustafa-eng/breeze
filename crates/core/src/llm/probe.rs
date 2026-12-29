//! The Test button: does the endpoint answer, can the model see, and does it
//! click where it means to?

use freefall_windows::frame::Bgra;
use serde::Serialize;

use super::{Ask, Error, Kind, Learned, Line};
use crate::config::{Api, Model, Space, Thinking};

pub const W: u32 = 1280;
pub const H: u32 = 720;

/// Colour (BGR), name, centre.
const MARKS: [([u8; 3], &str, (i64, i64)); 3] = [
    ([40, 40, 220], "red", (1088, 141)),
    ([215, 105, 30], "blue", (203, 566)),
    ([70, 150, 40], "green", (742, 402)),
];
const HALF: i64 = 22;

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub ok: bool,
    pub message: String,
    pub api: Option<Api>,
    pub vision: Option<bool>,
    pub space: Option<Space>,
    pub click_error: Option<f64>,
    pub seconds: f64,
}

/// Three coloured squares on a pale page.
pub fn picture() -> Bgra {
    let mut data = vec![0u8; (W * H * 4) as usize];
    for (i, p) in data.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i as u32 % W) as i64, (i as u32 / W) as i64);
        let mark = MARKS.iter().find(|(_, _, (cx, cy))| (x - cx).abs() <= HALF && (y - cy).abs() <= HALF);
        let c = match mark {
            Some((c, _, _)) => *c,
            None if y < 48 => [226, 226, 222],
            None => [248, 248, 246],
        };
        p.copy_from_slice(&[c[0], c[1], c[2], 255]);
    }
    Bgra { width: W, height: H, data }
}

/// The same as a JPEG. Slow enough to belong on a worker thread.
pub fn jpeg() -> Result<Vec<u8>, String> {
    // COM may already be set up differently on a shared thread; the encoder
    // works either way.
    let _ = freefall_windows::win::init();
    freefall_windows::win::jpeg::Jpeg::new()?.encode(&picture())
}

/// Points of `click X Y` lines, in order.
fn clicks(text: &str) -> Vec<(f64, f64)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim().trim_matches('`').to_ascii_lowercase();
            let mut n = l.strip_prefix("click")?.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|t| !t.is_empty());
            Some((n.next()?.parse().ok()?, n.next()?.parse().ok()?))
        })
        .collect()
}

fn miss(points: &[(f64, f64)], sx: f64, sy: f64) -> f64 {
    let total: f64 = points
        .iter()
        .zip(MARKS)
        .map(|((x, y), (_, _, (cx, cy)))| (x * sx - cx as f64).hypot(y * sy - cy as f64))
        .sum();
    total / MARKS.len() as f64
}

/// Which way the model writes positions, and its average miss in pixels.
pub fn judge(text: &str) -> Option<(Space, f64)> {
    let p = clicks(text);
    if p.len() != MARKS.len() {
        return None;
    }
    let pixels = miss(&p, 1.0, 1.0);
    let grid = miss(&p, W as f64 / 1000.0, H as f64 / 1000.0);
    Some(if grid < pixels { (Space::Grid, grid) } else { (Space::Pixels, pixels) })
}

/// Ask once with a picture; ask again without one if pictures are refused.
pub async fn run(line: &Line, model: &Model, jpeg: Vec<u8>, learned: &mut Learned) -> Report {
    let start = std::time::Instant::now();
    let mut ask = Ask {
        system: "You operate a computer by writing one command per line and nothing else.".into(),
        text: format!(
            "The picture is {W}x{H} pixels, origin top-left. Write exactly three lines, `click X Y`, at the centre of the {} square, then the {} square, then the {} square.",
            MARKS[0].1, MARKS[1].1, MARKS[2].1
        ),
        images: vec![jpeg],
        thinking: Thinking::Quick,
        max_tokens: 4096,
        aside: false,
    };
    let mut text = String::new();
    let first = line.stream(&model.id, &ask, learned, &mut |t| text.push_str(t)).await;
    let mut r = Report {
        ok: false,
        message: String::new(),
        api: learned.api,
        vision: None,
        space: None,
        click_error: None,
        seconds: start.elapsed().as_secs_f64(),
    };
    match first {
        Ok(_) => {
            r.api = learned.api;
            match judge(&text) {
                Some((space, px)) if px <= 60.0 => {
                    r.ok = true;
                    r.vision = Some(true);
                    r.space = Some(space);
                    r.click_error = Some(px);
                    r.message = format!("Ready. It sees the screen and clicks within {} pixels.", px.ceil().max(1.0));
                }
                Some((_, px)) => {
                    r.message = format!("It answers, but its clicks miss by about {px:.0} pixels. It will struggle to use the screen.");
                    r.vision = Some(false);
                }
                None => {
                    r.message = "It answers, but not in the form Breeze needs. It may not see pictures.".into();
                }
            }
        }
        Err(e) if e.kind == Kind::Other || e.kind == Kind::NotFound => {
            ask.images.clear();
            ask.text = "Write exactly one line: done \"ok\"".into();
            text.clear();
            match line.stream(&model.id, &ask, learned, &mut |t| text.push_str(t)).await {
                Ok(_) => {
                    r.api = learned.api;
                    r.vision = Some(false);
                    r.message = format!("It answers text but refused a picture, so it can't use the screen. {}", e.message);
                }
                Err(Error { message, .. }) => r.message = message,
            }
        }
        Err(e) => r.message = e.message,
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ways_of_writing_positions_are_told_apart() {
        let (s, px) = judge("click 1088 141\nclick 204, 566\nclick(742, 401)").unwrap();
        assert!(s == Space::Pixels && px < 2.0);
        let (s, px) = judge("click 850 196\nclick 159 786\nclick 580 558").unwrap();
        assert!(s == Space::Grid && px < 3.0, "{px}");
        assert!(judge("I can't see the image.").is_none());
        assert!(judge("click 10 10\nclick 20 20\nclick 30 30").unwrap().1 > 60.0);
    }

    #[test]
    fn the_picture_has_the_marks_where_they_are_said_to_be() {
        let p = picture();
        for (c, _, (x, y)) in MARKS {
            let i = ((y as u32 * W + x as u32) * 4) as usize;
            assert_eq!(p.data[i..i + 3], c);
        }
    }
}
