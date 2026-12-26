// Recorded pixel writes (record::Script::writes), sorted by pixel keeping their
// order: one invocation a pixel's run, applied in order (raster::blend8).
// data: the first run, the number of runs.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> writes: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read> runs: array<u32>;
@group(0) @binding(3) var<storage, read_write> pic: array<u32>;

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
    var d = i32(pic[px]);
    for (var j = s; j < e; j++) {
        let v = writes[j].y;
        let c = i32(v & 255u);
        let a = i32(v >> 8u);
        d = (d * 65536 + (c - d) * a + 32768) >> 16u;
    }
    pic[px] = u32(d);
}
