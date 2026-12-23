// One stage of a colour blur along an axis (wmp::fblur, record::Stage): each pixel
// the sum of the `n` round it along the axis (weighted by `weights` in 1/4096, or
// all 1: a box), outside the picture black or wrapped round; then divided, if
// `div`, rounding to the nearest; stored as sums (vec4) or, last, as a picture
// (16 bits a channel) finished as the pass says. Sums stay below 2³¹ (the CPU
// divides early where they would not), so any order of adding gives them exactly.
// `SRC`/`DST`, `load` and `store` are put in front for each kind of buffer.
// data: w, h, down?, n, div, kernel?, wrap?, finish (0 none, 1 loss, 2 floor),
// loss, then the weights.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> src: array<SRC>;
@group(0) @binding(2) var<storage, read_write> dst: array<DST>;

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
    let down = data[2] != 0u;
    let x = i % w;
    let y = i / w;
    let len = select(w, h, down);
    let pos = select(x, y, down);
    let step = select(1u, w, down);
    let base = i - pos * step;
    let n = data[3];
    let r = i32(n / 2u);
    let kernel = data[5] != 0u;
    let wrap = data[6] != 0u;
    var acc = vec4<u32>(0u);
    for (var t = 0u; t < n; t++) {
        var q = i32(pos) + i32(t) - r;
        if wrap {
            q = edge(q, i32(len), true);
        } else if q < 0 || q >= i32(len) {
            continue;
        }
        let v = load(base + u32(q) * step);
        acc += v * select(1u, data[9u + t], kernel);
    }
    let div = data[4];
    if div != 0u {
        acc = (acc + vec4<u32>(div / 2u)) / vec4<u32>(div);
    }
    store(i, acc);
}
