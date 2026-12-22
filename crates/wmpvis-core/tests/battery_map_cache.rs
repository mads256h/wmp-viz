//! Battery's movement map cache must not change a single pixel or `rand()` call:
//! one instance builds every map when its preset is selected, the other has them
//! all built ahead by `idle`, and both run the same preset switches.
use wmpvis_core::wmp::Battery;
use wmpvis_core::{MsvcRand, Rand, TimedLevel, Visualization};

#[test]
fn cached_maps_render_identically() {
    let mut cold = Battery::with_rand_state(99);
    let mut warm = Battery::with_rand_state(99);
    for _ in 0..30 * 48 {
        warm.idle();
    }
    let mut noise = MsvcRand::with_seed(7);
    let mut lv = TimedLevel::default();
    // Every preset, then back down: the second pass also hits `cold`'s own cache.
    let order: Vec<usize> = (1..=25).chain((1..=25).rev()).collect();
    for (step, &p) in order.iter().enumerate() {
        assert!(cold.select_preset(p) && warm.select_preset(p));
        for f in 0..3 {
            for ch in 0..2 {
                for v in lv.frequency[ch].iter_mut().chain(lv.waveform[ch].iter_mut()) {
                    *v = (noise.rand() & 0xff) as u8;
                }
            }
            cold.render(&lv);
            warm.render(&lv);
            assert!(cold.frame().pixels() == warm.frame().pixels(), "preset {p}, step {step}, frame {f}");
        }
    }
}

/// Randomization builds its maps itself, a few rows a frame with transitions, and
/// shares the movement objects with the stock presets: switching between them must
/// not depend on the cache either (nor index out of a transition map).
#[test]
fn randomization_with_switches_renders_identically() {
    let mut cold = Battery::with_rand_state(2024);
    let mut warm = Battery::with_rand_state(2024);
    for _ in 0..30 * 48 {
        warm.idle();
    }
    let mut noise = MsvcRand::with_seed(11);
    let mut lv = TimedLevel::default();
    // Randomization first (its own size message), then stock presets that share its
    // movements (22: CStretchShift, 1: CTileShift) and back.
    let plan = [(0, 900), (22, 60), (0, 500), (7, 30), (0, 400), (1, 10), (0, 200)];
    for (p, frames) in plan {
        assert!(cold.select_preset(p) && warm.select_preset(p));
        for f in 0..frames {
            for ch in 0..2 {
                for v in lv.frequency[ch].iter_mut().chain(lv.waveform[ch].iter_mut()) {
                    *v = (noise.rand() & 0xff) as u8;
                }
            }
            cold.render(&lv);
            warm.render(&lv);
            assert!(cold.frame().pixels() == warm.frame().pixels(), "preset {p}, frame {f}");
        }
    }
}

/// `SetResolution` remakes the surfaces at once, at any point, and only for a new index.
#[test]
fn resolution_changes_resize_the_frame() {
    let mut b = Battery::with_rand_state(7);
    let tl = TimedLevel::default();
    assert_eq!(b.resolutions().len(), 3);
    assert!(b.set_resolution(0));
    b.render(&tl);
    assert_eq!((b.frame().width(), b.frame().height()), (256, 192));
    assert!(b.set_resolution(2));
    b.render(&tl);
    assert_eq!((b.frame().width(), b.frame().height()), (512, 384));
    assert!(!b.set_resolution(3));
    assert_eq!(b.resolution(), 2);
}
