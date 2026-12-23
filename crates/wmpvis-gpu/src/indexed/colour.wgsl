// The picture through its palette into the frame's pixels (0x00RRGGBB, rows
// `stride` words apart), or every pixel one colour.
// data: w, h, stride, fill?, fill, then the palette's 256.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> pic: array<u32>;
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
    let o = (i / w) * data[2] + i % w;
    if data[3] != 0u {
        out[o] = data[4];
    } else {
        out[o] = data[5u + pic[i]];
    }
}
