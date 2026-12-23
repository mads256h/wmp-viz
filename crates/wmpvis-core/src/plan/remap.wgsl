// wmp::hires::remap: every pixel from its map position (1/256 pixel), between
// pixels; during a transition `t` (1/65536) of the way from the old map's.
struct Params { w: u32, h: u32, t: u32, transition: u32 }
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;
@group(0) @binding(3) var<storage, read> map: array<vec2<i32>>;
@group(0) @binding(4) var<storage, read> old: array<vec2<i32>>;

fn mix_t(a: i32, b: i32, t: u32) -> i32 {
    let d = b - a;
    return a + ((d * i32(t >> 8u) + ((d * i32(t & 255u)) >> 8u)) >> 8u);
}

// The first pixel, the second and the second's weight (0-255).
fn cell(q: i32, n: u32) -> vec3<u32> {
    let c = clamp(q, 0, (i32(n) - 1) * 256);
    let i = u32(c >> 8u);
    return vec3<u32>(i, min(i + 1u, n - 1u), u32(c & 255));
}

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>,
        @builtin(local_invocation_index) lid: u32) {
    let i = index(wg, nw, lid);
    if i >= p.w * p.h {
        return;
    }
    var q = map[i];
    if p.transition != 0u {
        let o = old[i];
        q = vec2<i32>(mix_t(o.x, q.x, p.t), mix_t(o.y, q.y, p.t));
    }
    let x = cell(q.x, p.w);
    let y = cell(q.y, p.h);
    let fx = x.z;
    let fy = y.z;
    let a = src[y.x * p.w + x.x];
    let b = src[y.x * p.w + x.y];
    let c = src[y.y * p.w + x.x];
    let d = src[y.y * p.w + x.y];
    let top = a * (256u - fx) + b * fx;
    let bot = c * (256u - fx) + d * fx;
    dst[i] = (top * (256u - fy) + bot * fy + 32768u) >> 16u;
}
