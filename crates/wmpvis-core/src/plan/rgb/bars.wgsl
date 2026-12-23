// Vertical bars blended onto a picture (record::Bars::at): one invocation a pixel.
// data: w, h, then each colour's three channels (c0, c1), then 3 a column (top,
// bottom, half height), then each row's distance from the middle.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read_write> pic: array<vec2<u32>>;

// record::blend16: `p` moved `t` (1/65536, signed) of the way to `v`, kept within
// 0–255 levels.
fn blend16(p: u32, v: u32, t: i32) -> u32 {
    let d = i32(v) - i32(p);
    return u32(clamp(i32(p) + ((d * (t >> 8u) + ((d * (t & 255)) >> 8u) + 128) >> 8u), 0, 65280));
}

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>,
        @builtin(local_invocation_index) lid: u32) {
    let w = data[0];
    let h = data[1];
    let i = index(wg, nw, lid);
    if i >= w * h {
        return;
    }
    let x = i % w;
    let y = i32(i / w);
    let c = 8u + 3u * x;
    let y0 = i32(data[c]);
    let y1 = i32(data[c + 1u]);
    if y1 <= y0 || y < (y0 >> 8u) || y >= ((y1 + 255) >> 8u) {
        return;
    }
    let cov = u32(clamp(min(y1, (y + 1) * 256) - max(y0, y * 256), 0, 256));
    let t = i32(min(data[8u + 3u * w + u32(y)] * 256u / data[c + 2u], 256u));
    let c0 = vec3<i32>(i32(data[2]), i32(data[3]), i32(data[4]));
    let c1 = vec3<i32>(i32(data[5]), i32(data[6]), i32(data[7]));
    let col = vec3<u32>(c0 * 256 + (c1 - c0) * t);
    let q = pic[i];
    let a = i32(cov * 128u);
    let p = vec3<u32>(blend16(q.x & 0xffffu, col.x, a), blend16(q.x >> 16u, col.y, a), blend16(q.y & 0xffffu, col.z, a));
    pic[i] = vec2<u32>(p.x | (p.y << 16u), p.z | (q.y & 0xffff0000u));
}
