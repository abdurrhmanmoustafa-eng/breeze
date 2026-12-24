//! What keeps the screen from settling? Prints, for four seconds, which part
//! of the main monitor changed and by how much. Looks only; touches nothing.

use std::time::{Duration, Instant};

fn main() {
    let _ = freefall_windows::win::init();
    let m = breeze_core::eyes::monitors()[0];
    let mut eyes = breeze_core::eyes::Eyes::new().expect("screen capture");
    let mut before = eyes.pixels(m).expect("a picture");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(30));
        let now = eyes.pixels(m).expect("a picture");
        let (w, h) = (now.width as usize, now.height as usize);
        let (mut n, mut all, mut b) = (0, 0, [w, h, 0, 0]);
        for y in (4..h).step_by(8) {
            for x in (4..w).step_by(8) {
                let i = (y * w + x) * 4;
                all += 1;
                if now.data[i..i + 3].iter().zip(&before.data[i..i + 3]).any(|(a, b)| a.abs_diff(*b) > 10) {
                    n += 1;
                    b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                }
            }
        }
        if n > 0 {
            println!("{:>5} ms  {:.2}%  x {}..{}  y {}..{}", start.elapsed().as_millis(), 100.0 * n as f64 / all as f64, b[0], b[2], b[1], b[3]);
        }
        before = now;
    }
    for _ in 0..4 {
        let t = Instant::now();
        eyes.settle(m, Duration::from_millis(140), Duration::from_millis(1100), &|| false);
        println!("settled in {} ms", t.elapsed().as_millis());
        std::thread::sleep(Duration::from_millis(800));
    }
}
