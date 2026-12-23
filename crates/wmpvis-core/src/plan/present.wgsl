// Puts a frame in the window (wmpvis_core::present): the bars black, each pixel of
// the frame's rectangle the frame pixel XP's StretchBlt picks, from integers only.
// `smooth` instead samples between pixels (an enhanced frame made smaller than the
// window). The frame is uploaded as its bytes, B G R X, into an RGBA texture.

struct Params {
    rect: vec4<u32>,  // left, top, width, height in the window
    crop: vec4<u32>,  // left, top, width, height in the frame
    misc: vec4<u32>,  // frame width, frame height, smooth, unused
}

@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var<uniform> p: Params;
@group(0) @binding(2) var samp: sampler;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle over the whole target.
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

// XP's StretchBlt along one axis (wmpvis_core::present::source).
fn source(i: u32, s: u32, d: u32) -> u32 {
    if s == d + 1u || d == s + 1u {
        return min(i, s - 1u);
    }
    return ((2u * i + 1u) * s) / (2u * d);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // Pixel centres are at .5: the integer part is the pixel.
    let x = u32(pos.x);
    let y = u32(pos.y);
    let r = p.rect;
    if x < r.x || y < r.y || x >= r.x + r.z || y >= r.y + r.w {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let c = p.crop;
    var t: vec4<f32>;
    if p.misc.z == 0u {
        let sx = c.x + source(x - r.x, c.z, r.z);
        let sy = c.y + source(y - r.y, c.w, r.w);
        t = textureLoad(frame, vec2<i32>(i32(sx), i32(sy)), 0);
    } else {
        let f = (vec2<f32>(f32(x - r.x), f32(y - r.y)) + 0.5) * vec2<f32>(f32(c.z), f32(c.w)) / vec2<f32>(f32(r.z), f32(r.w));
        let uv = (vec2<f32>(f32(c.x), f32(c.y)) + f) / vec2<f32>(f32(p.misc.x), f32(p.misc.y));
        t = textureSampleLevel(frame, samp, uv, 0.0);
    }
    return vec4<f32>(t.b, t.g, t.r, 1.0);
}
