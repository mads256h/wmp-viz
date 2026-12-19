//! Times Battery's preset switches: cold (the movement map built on the switch)
//! and after `idle` has built the maps ahead.
use std::time::Instant;
use wmpvis_core::wmp::Battery;
use wmpvis_core::{TimedLevel, Visualization};

fn run(b: &mut Battery, label: &str) {
    let lv = TimedLevel::default();
    let mut worst = (0.0f64, 0);
    for p in 1..=25 {
        b.select_preset(p);
        let t = Instant::now();
        b.render(&lv);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        if ms > worst.0 {
            worst = (ms, p);
        }
    }
    println!("{label}: slowest switch {:.1} ms (preset {})", worst.0, worst.1);
}

fn main() {
    run(&mut Battery::with_rand_state(1), "cold");
    let mut b = Battery::with_rand_state(1);
    let t = Instant::now();
    let mut calls = 0;
    while calls < 2000 {
        let s = Instant::now();
        b.idle();
        calls += 1;
        if s.elapsed().as_micros() < 5 {
            break;
        }
    }
    println!("idle: {calls} calls, {:.2} ms each", t.elapsed().as_secs_f64() * 1e3 / calls as f64);
    run(&mut b, "warm");
}
