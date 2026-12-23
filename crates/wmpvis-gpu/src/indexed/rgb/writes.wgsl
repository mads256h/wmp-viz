// Recorded colour writes (record::Script::cwrites), sorted by pixel keeping their
// order: one invocation a pixel's run, applied in order (record::apply16).
// data: the first run, the number of runs.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> writes: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> runs: array<u32>;
@group(0) @binding(3) var<storage, read_write> pic: array<vec2<u32>>;

// record::blend16: `p` moved `t` (1/65536) of the way to `v`.
fn blend16(p: u32, v: u32, t: u32) -> u32 {
    let d = i32(v) - i32(p);
    return u32(i32(p) + ((d * i32(t >> 8u) + ((d * i32(t & 255u)) >> 8u) + 128) >> 8u));
}

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>,
        @builtin(local_invocation_index) lid: u32) {
    let k = index(wg, nw, lid);
    if k >= data[1] {
        return;
    }
    let s = runs[data[0] + k];
    let e = runs[data[0] + k + 1u];
    let px = writes[s].x;
    let q = pic[px];
    var p = vec4<u32>(q.x & 0xffffu, q.x >> 16u, q.y & 0xffffu, q.y >> 16u);
    for (var j = s; j < e; j++) {
        let wr = writes[j];
        let op = wr.y & 255u;
        let t = wr.y >> 8u;
        let v = vec4<u32>(wr.z & 0xffffu, wr.z >> 16u, wr.w & 0xffffu, wr.w >> 16u);
        if op == 0u {
            p = vec4<u32>(min(p.xyz + v.xyz, vec3<u32>(65280u)), p.w);
        } else if op == 1u {
            p = vec4<u32>(blend16(p.x, v.x, t), blend16(p.y, v.y, t), blend16(p.z, v.z, t), p.w);
        } else {
            p = (p * (256u - t) + vec4<u32>(128u)) >> vec4<u32>(8u);
        }
    }
    pic[px] = vec2<u32>(p.x | p.y << 16u, p.z | p.w << 16u);
}
