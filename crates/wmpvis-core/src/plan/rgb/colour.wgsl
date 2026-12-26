// A colour picture into the frame's pixels (0x00RRGGBB, rows `stride` words
// apart): each channel rounded to a level; or black. Bottom-up pictures flipped.
// data: w, h, stride, flip, black.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> pic: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read_write> out: array<u32>;

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>,
        @builtin(local_invocation_index) lid: u32) {
    let w = data[0];
    let h = data[1];
    let i = index(wg, nw, lid);
    if i >= w * h {
        return;
    }
    let y = i / w;
    let o = select(y, h - 1u - y, data[3] != 0u) * data[2] + i % w;
    if data[4] != 0u {
        out[o] = 0u;
        return;
    }
    let q = pic[i];
    let b = min(((q.x & 0xffffu) + 128u) >> 8u, 255u);
    let g = min(((q.x >> 16u) + 128u) >> 8u, 255u);
    let r = min(((q.y & 0xffffu) + 128u) >> 8u, 255u);
    out[o] = (r << 16u) | (g << 8u) | b;
}
