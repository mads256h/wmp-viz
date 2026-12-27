// wmp::hires::Blur, across: the sums of the kernel (1/4096) round each pixel.
// data: w, h, wrap, r, then the 2r + 1 weights. A workgroup is 256 pixels of a
// row (workgroup x along the row, y the row); it reads them and the r on each
// side once, into `tile`, unless r is over R.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> tmp: array<u32>;

const R: i32 = 64;
var<workgroup> tile: array<u32, 384>;

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    let w = i32(data[0]);
    let wrap = data[2] != 0u;
    let r = i32(data[3]);
    let y = i32(wg.y);
    let x0 = i32(wg.x) * 256;
    let x = x0 + i32(lid);
    let row = y * w;
    // The barrier outside any branch (every invocation reaches it), which
    // Direct3D requires: WARP crashes on one inside `if r <= R`.
    if r <= R {
        for (var t = i32(lid); t < 256 + 2 * r; t += 256) {
            tile[t] = src[row + edge(x0 - r + t, w, wrap)];
        }
    }
    workgroupBarrier();
    if r <= R {
        if x >= w {
            return;
        }
        // The kernel is symmetric: a weight a pair. (In 32 bits, the sum's grouping
        // does not change it.)
        let c = i32(lid) + r;
        var acc = data[4 + r] * tile[c];
        for (var j = 1; j <= r; j++) {
            acc += data[4 + r + j] * (tile[c - j] + tile[c + j]);
        }
        tmp[row + x] = acc;
        return;
    }
    if x >= w {
        return;
    }
    var acc = 0u;
    for (var j = 0; j <= 2 * r; j++) {
        acc += data[4 + j] * src[row + edge(x + j - r, w, wrap)];
    }
    tmp[row + x] = acc;
}
