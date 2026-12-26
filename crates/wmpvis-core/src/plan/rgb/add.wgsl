// The cones' sums added to the picture, saturating at 255 levels.
// data: w, h.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> sums: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read_write> pic: array<vec2<u32>>;

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>,
        @builtin(local_invocation_index) lid: u32) {
    let i = index(wg, nw, lid);
    if i >= data[0] * data[1] {
        return;
    }
    let s = sums[i];
    let q = pic[i];
    let p = min(vec3<u32>(q.x & 0xffffu, q.x >> 16u, q.y & 0xffffu) + min(s.xyz, vec3<u32>(65280u)), vec3<u32>(65280u));
    pic[i] = vec2<u32>(p.x | (p.y << 16u), p.z | (q.y & 0xffff0000u));
}
