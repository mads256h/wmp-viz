// A colour picture remapped (record::Pass::CRemap): each pixel from its map
// position (1/256 pixel) between pixels (hires::bilerp, the edges kept); the first
// rows instead the average of the two `top` positions. With a `part` (1/256, not 0)
// instead part of the way there (alchemy::hi::Flow), the first rows kept.
// data: w, h, top rows, the two top positions (x, y), part, jump.
@group(0) @binding(0) var<storage, read> data: array<u32>;
@group(0) @binding(1) var<storage, read> map: array<vec2<i32>>;
@group(0) @binding(2) var<storage, read> src: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> dst: array<vec2<u32>>;

fn unpack(p: vec2<u32>) -> vec4<u32> {
    return vec4<u32>(p.x & 0xffffu, p.x >> 16u, p.y & 0xffffu, p.y >> 16u);
}

// hires::cell: the first pixel, the second (the edge repeats), the weight.
fn cell(p: i32, n: u32) -> vec3<u32> {
    let q = clamp(p, 0, (i32(n) - 1) * 256);
    let i = u32(q >> 8u);
    return vec3<u32>(i, min(i + 1u, n - 1u), u32(q & 255));
}

fn sample(p: vec2<i32>, w: u32, h: u32) -> vec4<u32> {
    let x = cell(p.x, w);
    let y = cell(p.y, h);
    let a = unpack(src[y.x * w + x.x]);
    let b = unpack(src[y.x * w + x.y]);
    let c = unpack(src[y.y * w + x.x]);
    let d = unpack(src[y.y * w + x.y]);
    let top = a * (256u - x.z) + b * x.z;
    let bot = c * (256u - x.z) + d * x.z;
    return (top * (256u - y.z) + bot * y.z + vec4<u32>(32768u)) >> vec4<u32>(16u);
}

// alchemy::hi::Flow::at: `part` of the way from pixel `n` to map position `q`.
fn flow(q: vec2<i32>, n: vec2<i32>, part: i32, jump: i32, w: u32, h: u32, top: bool) -> vec2<i32> {
    let p = n * 256;
    if top {
        return p;
    }
    let size = vec2<i32>(i32(w), i32(h)) * 256;
    var d = q - p;
    d = select(d, d - sign(d) * size, abs(d) * 2 > size);
    if max(abs(d.x), abs(d.y)) > jump {
        return q;
    }
    let r = p + ((d * part) >> vec2<u32>(8u));
    return ((r % size) + size) % size;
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
    var v: vec4<u32>;
    let part = i32(data[7]);
    if part != 0 {
        v = sample(flow(map[i], vec2<i32>(i32(i % w), i32(i / w)), part, i32(data[8]), w, h, i / w < data[2]), w, h);
    } else if i / w < data[2] {
        let a = sample(vec2<i32>(i32(data[3]), i32(data[4])), w, h);
        let b = sample(vec2<i32>(i32(data[5]), i32(data[6])), w, h);
        v = (a + b + vec4<u32>(1u)) >> vec4<u32>(1u);
    } else {
        v = sample(map[i], w, h);
    }
    dst[i] = vec2<u32>(v.x | (v.y << 16u), v.z | (v.w << 16u));
}
