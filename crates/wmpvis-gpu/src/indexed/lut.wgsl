// The edge strips through a table (wmp::hires::Pen::edges_lut): whole rows at
// the top and bottom; at the sides, once for each side a pixel is in.
// data: w, h, rows, cols, then the table's 256.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read_write> pic: array<u32>;

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>,
        @builtin(local_invocation_index) lid: u32) {
    let w = data[0];
    let h = data[1];
    let i = index(wg, nw, lid);
    if i >= w * h {
        return;
    }
    let rows = data[2];
    let cols = data[3];
    let x = i % w;
    let y = i / w;
    var times = 0u;
    if y < rows || y >= h - rows {
        times = 1u;
    } else {
        times = select(0u, 1u, x < cols) + select(0u, 1u, x >= w - cols);
    }
    var v = pic[i];
    for (var t = 0u; t < times; t++) {
        v = data[4u + v];
    }
    pic[i] = v;
}
