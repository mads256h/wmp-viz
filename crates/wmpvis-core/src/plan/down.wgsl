// wmp::hires::Blur, down: the kernel's sums in 1/4096², plus 0.1, rounded down
// through the ring. data: w, h, wrap, r, the 2r + 1 weights, then the ring's 256.
// A workgroup is 32 columns × 8 rows; it reads them and the r rows above and
// below once, into `tile`, unless r is over R.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> tmp: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;

const R: i32 = 56;
var<workgroup> tile: array<u32, 3840>; // (8 + 2R) × 32

@compute @workgroup_size(32, 8)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>,
        @builtin(local_invocation_index) li: u32) {
    let w = i32(data[0]);
    let h = i32(data[1]);
    let wrap = data[2] != 0u;
    let r = i32(data[3]);
    let x0 = i32(wg.x) * 32;
    let y0 = i32(wg.y) * 8;
    let x = x0 + i32(lid.x);
    let y = y0 + i32(lid.y);
    let ring = 4 + 2 * r + 1;
    var acc = 1677722u;
    // The barrier outside any branch (see across.wgsl).
    if r <= R {
        let n = (8 + 2 * r) * 32;
        for (var t = i32(li); t < n; t += 256) {
            let tx = x0 + t % 32;
            if tx < w {
                tile[t] = tmp[edge(y0 - r + t / 32, h, wrap) * w + tx];
            }
        }
    }
    workgroupBarrier();
    if r <= R {
        if x >= w || y >= h {
            return;
        }
        // The kernel is symmetric: a weight a pair (see across.wgsl).
        let c = (i32(lid.y) + r) * 32 + i32(lid.x);
        acc += data[4 + r] * tile[c];
        for (var j = 1; j <= r; j++) {
            acc += data[4 + r + j] * (tile[c - j * 32] + tile[c + j * 32]);
        }
    } else {
        if x >= w || y >= h {
            return;
        }
        for (var j = 0; j <= 2 * r; j++) {
            acc += data[4 + j] * tmp[edge(y + j - r, h, wrap) * w + x];
        }
    }
    dst[y * w + x] = data[ring + i32(min(acc >> 24u, 255u))];
}
