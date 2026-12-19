//! Times Battery's preset activation (the movement map build) and a plain frame.
use std::time::Instant;
use wmpvis_core::wmp::Battery;
use wmpvis_core::{TimedLevel, Visualization};

fn main() {
    let lv = TimedLevel::default();
    let mut b = Battery::with_rand_state(1);
    for p in 1..=25 {
        b.set_preset(p);
        let t = Instant::now();
        b.render(&lv);
        let first = t.elapsed();
        let t = Instant::now();
        b.render(&lv);
        println!(
            "preset {p:2}: first frame {:7.1} ms, next {:5.2} ms",
            first.as_secs_f64() * 1e3,
            t.elapsed().as_secs_f64() * 1e3
        );
    }
}
