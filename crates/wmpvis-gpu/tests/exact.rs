//! The GPU presenter gives exactly the CPU reference's pixels
//! (`wmpvis_core::present::blit`), on whatever adapter there is (skipped without
//! one, unless `WMPVIS_REQUIRE_GPU` is set). `WGPU_BACKEND` / `WGPU_ADAPTER_NAME` pick
//! another (e.g. `WGPU_ADAPTER_NAME=llvmpipe` for lavapipe, as in CI).

use wmpvis_core::Surface;
use wmpvis_core::present::{Layout, blit};

fn frame(w: usize, h: usize, seed: u32) -> Surface {
    let mut s = Surface::new(w, h);
    let mut x = seed;
    for p in s.pixels_mut() {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *p = x >> 8;
    }
    s
}

#[test]
fn gpu_matches_the_cpu_reference() {
    let Some((device, queue, info)) = wmpvis_gpu::headless() else {
        assert!(std::env::var_os("WMPVIS_REQUIRE_GPU").is_none_or(|v| v.is_empty()), "no GPU adapter");
        eprintln!("no GPU adapter: skipped (WMPVIS_REQUIRE_GPU=1 makes this a failure)");
        return;
    };
    eprintln!("adapter: {} ({:?}, {:?})", info.name, info.backend, info.device_type);
    let mut p = wmpvis_gpu::Presenter::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    type Case = ((usize, usize), (usize, usize), Option<[i32; 4]>);
    let cases: &[Case] = &[
        ((384, 288), (1397, 1048), None),
        ((384, 288), (383, 287), None),
        ((384, 288), (385, 289), None),
        ((384, 288), (384, 288), None),
        ((256, 192), (1920, 1080), None),
        ((512, 384), (640, 1000), None),
        ((384, 288), (1920, 1200), Some([40, 30, 344, 258])),
        ((1920, 1080), (1920, 1080), None),
        ((300, 200), (7, 5), None),
        ((2560, 1440), (2561, 1441), None),
    ];
    for (i, &((sw, sh), (dw, dh), zoom)) in cases.iter().enumerate() {
        let f = frame(sw, sh, i as u32 + 1);
        let layout = Layout::new(sw, sh, dw, dh, zoom);
        let gpu = wmpvis_gpu::render_rgba(&device, &queue, &mut p, &f, &layout, false);
        let mut cpu = vec![0u32; dw * dh];
        blit(&f, &layout, &mut cpu);
        let want: Vec<u8> = cpu.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]).collect();
        let bad = gpu.chunks(4).zip(want.chunks(4)).position(|(a, b)| a != b);
        if let Some(k) = bad {
            panic!(
                "{sw}x{sh} → {dw}x{dh} {zoom:?}: pixel ({}, {}) is {:?}, the CPU's {:?}",
                k % dw,
                k / dw,
                &gpu[k * 4..k * 4 + 4],
                &want[k * 4..k * 4 + 4]
            );
        }
    }
}
