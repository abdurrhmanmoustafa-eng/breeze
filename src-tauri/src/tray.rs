//! The icon near the clock: the same face as the bar, in the user's colour.

use std::sync::Mutex;

use breeze_core::event::Phase;
use tauri::image::Image;
use tauri::{AppHandle, Manager};

use crate::App;

/// The eyes' colour in the drawn icons.
const EYES: [f32; 3] = [13.0, 36.0, 32.0];

static LAST: Mutex<Phase> = Mutex::new(Phase::Idle);

pub fn show(app: &AppHandle, phase: Phase) {
    *LAST.lock().unwrap() = phase;
    repaint(app);
}

/// Again, after the colour may have changed.
pub fn repaint(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("breeze") else { return };
    let (name, own, ask) = app.state::<App>().store.get().hue();
    let (own, ask) = (rgb(own), rgb(ask));
    let phase = *LAST.lock().unwrap();
    let (icon, from, to) = match phase {
        Phase::Idle => (tauri::include_image!("icons/tray-rest.png"), "#55cbb1", own),
        Phase::Thinking | Phase::Working => (tauri::include_image!("icons/tray-work.png"), "#55cbb1", own),
        Phase::Paused => (tauri::include_image!("icons/tray-hold.png"), "#93aaa4", [0, 1, 2].map(|i| own[i] * 0.4 + [146.0, 152.0, 150.0][i] * 0.6)),
        Phase::Confirming | Phase::Asking => (tauri::include_image!("icons/tray-wait.png"), "#ff8a66", ask),
    };
    let (w, h) = (icon.width(), icon.height());
    let mut px = if name == "breeze" { icon.rgba().to_vec() } else { dye(icon.rgba(), rgb(from), to) };
    if to.iter().all(|c| *c > 230.0) {
        px = outline(&px, w as i32, h as i32);
    }
    let _ = tray.set_icon(Some(Image::new_owned(px, w, h)));
}

pub fn rgb(hex: &str) -> [f32; 3] {
    let n = u32::from_str_radix(&hex[1..], 16).unwrap_or(0);
    [16, 8, 0].map(|s| (n >> s & 255) as f32)
}

/// Give a face drawn in `from` another colour. Every pixel lies between the eyes' colour
/// and the skin's; keep its place on that line.
fn dye(px: &[u8], from: [f32; 3], to: [f32; 3]) -> Vec<u8> {
    let far = |p: [f32; 3]| (0..3).map(|i| p[i] - EYES[i]).sum::<f32>();
    px.chunks_exact(4)
        .flat_map(|p| {
            let t = (far([p[0], p[1], p[2]].map(f32::from)) / far(from)).clamp(0.0, 1.0);
            let c = |i: usize| (EYES[i] + (to[i] - EYES[i]) * t).round() as u8;
            [c(0), c(1), c(2), p[3]]
        })
        .collect()
}

/// A dark edge, so a white face shows on a light taskbar.
fn outline(px: &[u8], w: i32, h: i32) -> Vec<u8> {
    const R: i32 = 3;
    let alpha = |x: i32, y: i32| if x < 0 || y < 0 || x >= w || y >= h { 0 } else { px[((y * w + x) * 4 + 3) as usize] };
    let mut out = px.to_vec();
    for y in 0..h {
        for x in 0..w {
            let near = (-R..=R).flat_map(|dy| (-R..=R).map(move |dx| (dx, dy))).filter(|(dx, dy)| dx * dx + dy * dy <= R * R + 1);
            let edge = near.map(|(dx, dy)| alpha(x + dx, y + dy)).max().unwrap_or(0) as f32 / 255.0;
            let i = ((y * w + x) * 4) as usize;
            let own = px[i + 3] as f32 / 255.0;
            let all = own + edge * (1.0 - own);
            if all > 0.0 {
                for k in 0..3 {
                    out[i + k] = ((px[i + k] as f32 * own + EYES[k] * edge * (1.0 - own)) / all).round() as u8;
                }
                out[i + 3] = (all * 255.0).round() as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dyed_face_keeps_its_eyes_and_edges() {
        // Skin, eye, a soft edge, nothing.
        let px = [85, 203, 177, 255, 13, 36, 32, 255, 85, 203, 177, 90, 0, 0, 0, 0];
        let blue = dye(&px, rgb("#55cbb1"), rgb("#3472d7"));
        assert_eq!(blue[..4], [0x34, 0x72, 0xd7, 255]);
        assert_eq!(blue[4..8], [13, 36, 32, 255]);
        assert_eq!(blue[8..12], [0x34, 0x72, 0xd7, 90]);
        assert_eq!(blue[15], 0);
    }

    #[test]
    fn white_gets_an_edge() {
        let mut px = vec![0u8; 9 * 9 * 4];
        px[(4 * 9 + 4) * 4..][..4].copy_from_slice(&[255; 4]);
        let out = outline(&px, 9, 9);
        assert_eq!(out[(4 * 9 + 4) * 4..][..4], [255; 4]);
        assert_eq!(out[(4 * 9 + 6) * 4..][..4], [13, 36, 32, 255]);
        assert_eq!(out[3], 0);
    }
}
