// A colour picture sampled between pixels (record::Pass::CSample): each pixel from
// its column's and row's pair of source pixels and weights (hires::bilerp).
// data: w, h, then 3 a column (first, second, weight), then 3 a row.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> src: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read_write> dst: array<vec2<u32>>;

fn unpack(p: vec2<u32>) -> vec4<u32> {
    return vec4<u32>(p.x & 0xffffu, p.x >> 16u, p.y & 0xffffu, p.y >> 16u);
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
    let xc = 2u + 3u * (i % w);
    let yc = 2u + 3u * w + 3u * (i / w);
    let x0 = data[xc];
    let x1 = data[xc + 1u];
    let fx = data[xc + 2u];
    let r0 = data[yc] * w;
    let r1 = data[yc + 1u] * w;
    let fy = data[yc + 2u];
    let a = unpack(src[r0 + x0]);
    let b = unpack(src[r0 + x1]);
    let c = unpack(src[r1 + x0]);
    let d = unpack(src[r1 + x1]);
    let top = a * (256u - fx) + b * fx;
    let bot = c * (256u - fx) + d * fx;
    let v = (top * (256u - fy) + bot * fy + vec4<u32>(32768u)) >> vec4<u32>(16u);
    dst[i] = vec2<u32>(v.x | (v.y << 16u), v.z | (v.w << 16u));
}
