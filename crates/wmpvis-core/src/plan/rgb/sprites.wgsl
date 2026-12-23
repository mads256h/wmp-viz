// Cones added (record::Sprites): one workgroup a cone, its threads over the pixels
// it may touch, each within its radius adding record::sprite_add of its brightness
// there into the pixel's sums (atomics: additions in any order give the same).
// data: w, h, radius², the number of cones, then each column's centre, then each
// row's (1/64 of a logical pixel).
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> lut: array<u32>;
@group(0) @binding(2) var<storage, read> list: array<u32>;
@group(0) @binding(3) var<storage, read_write> sums: array<atomic<u32>>;

fn add(tint: u32, g: u32) -> vec3<u32> {
    let t = vec3<u32>(tint & 255u, (tint >> 8u) & 255u, (tint >> 16u) & 255u);
    if (tint >> 24u) != 0u {
        return (t * g + vec3<u32>(128u)) >> vec3<u32>(8u);
    }
    let o = (g * 255u + 128u) >> 8u;
    return vec3<u32>(0u, (t.y * o + 256u) >> 9u, (t.z * o + 128u) >> 8u);
}

@compute @workgroup_size(256)
fn main(@builtin(workgroup_id) wg: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>,
        @builtin(local_invocation_index) lid: u32) {
    let k = wg.y * nw.x + wg.x;
    let w = data[0];
    let h = data[1];
    let r2 = i32(data[2]);
    if k >= data[3] {
        return;
    }
    let cx = i32(list[k * 5u]);
    let cy = i32(list[k * 5u + 1u]);
    let tint = list[k * 5u + 2u];
    let xr = list[k * 5u + 3u];
    let yr = list[k * 5u + 4u];
    let x0 = xr & 0xffffu;
    let bw = (xr >> 16u) - x0;
    let y0 = yr & 0xffffu;
    let n = bw * ((yr >> 16u) - y0);
    for (var j = lid; j < n; j += 256u) {
        let nx = x0 + j % bw;
        let ny = y0 + j / bw;
        let dx = i32(data[4u + nx]) - cx;
        let dy = i32(data[4u + w + ny]) - cy;
        let d2 = dx * dx + dy * dy;
        if d2 <= r2 {
            let v = add(tint, lut[d2]);
            let i = (ny * w + nx) * 4u;
            if v.x != 0u { atomicAdd(&sums[i], v.x); }
            if v.y != 0u { atomicAdd(&sums[i + 1u], v.y); }
            if v.z != 0u { atomicAdd(&sums[i + 2u], v.z); }
        }
    }
}
