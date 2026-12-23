// Shared by the indexed passes (prepended to each): one invocation a pixel (or a
// run of writes), 256 a workgroup, workgroups in a 2-D grid (one dimension is
// limited to 65535).
fn index(wg: vec3<u32>, n: vec3<u32>, lid: u32) -> u32 {
    return (wg.y * n.x + wg.x) * 256u + lid;
}

// Pixel `i` (any number of pixels off the picture) on a picture `n` pixels long:
// wrapped round or kept on it. Without a remainder (integer division is slow on
// some GPUs): the blur's reach is far less than a picture, so this loops once.
fn edge(i: i32, n: i32, wrap: bool) -> i32 {
    if !wrap {
        return clamp(i, 0, n - 1);
    }
    var q = i;
    loop {
        if q < 0 {
            q += n;
        } else if q >= n {
            q -= n;
        } else {
            break;
        }
    }
    return q;
}
