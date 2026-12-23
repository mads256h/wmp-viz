//! Enhanced mode's colour pictures (Plenoptic's, `wmp::fblur::Px`: four channels
//! of 16 bits, packed in two words) on the GPU: their passes
//! (`record::Pass::C*`) and colouring.

use wmpvis_core::record::{CWrite, Finish, Pass, Stages};

use super::{bind, dispatch, storage};

/// The colour passes' pipelines.
pub(super) struct Pipelines {
    /// A blur stage: picture to sums, sums to sums, sums to picture, picture to
    /// picture.
    stage: [wgpu::ComputePipeline; 4],
    sample: wgpu::ComputePipeline,
    writes: wgpu::ComputePipeline,
    colour: wgpu::ComputePipeline,
    sprites: wgpu::ComputePipeline,
    add: wgpu::ComputePipeline,
    bars: wgpu::ComputePipeline,
    remap: wgpu::ComputePipeline,
}

/// The colour pictures of one size.
pub(super) struct Pics {
    pub w: u32,
    pub h: u32,
    pub(super) pic: Vec<wgpu::Buffer>,
    /// The blur's rows blurred across, and its sums between stages.
    s1: wgpu::Buffer,
    acc: [wgpu::Buffer; 2],
    /// The coloured frame, rows padded to the copy alignment.
    pub out: wgpu::Buffer,
    pub stride: u32,
}

/// The largest picture the device's buffers hold (the blur's sums take 16 bytes a
/// pixel).
pub(super) fn fits(device: &wgpu::Device, w: u32, h: u32) -> bool {
    let l = device.limits();
    let need = w as u64 * h as u64 * 16;
    need <= l.max_storage_buffer_binding_size && need <= l.max_buffer_size
}

impl Pipelines {
    pub fn new(pipeline: impl Fn(&str, &str) -> wgpu::ComputePipeline) -> Self {
        const PX: &str = "alias SRC = vec2<u32>;\nfn load(i: u32) -> vec4<u32> { return unpack(src[i]); }\n";
        const ACC: &str = "alias SRC = vec4<u32>;\nfn load(i: u32) -> vec4<u32> { return src[i]; }\n";
        const TO_ACC: &str = "alias DST = vec4<u32>;\nfn store(i: u32, v: vec4<u32>) { dst[i] = v; }\n";
        // The last stage: the pass's finish (across: none), 16 bits a channel.
        const TO_PX: &str = "alias DST = vec2<u32>;
fn store(i: u32, s: vec4<u32>) {
    var v = s & vec4<u32>(0xffffu);
    if data[7] == 1u {
        v = v - min(v, vec4<u32>(data[8]));
    } else if data[7] == 2u {
        v = v & vec4<u32>(0xff00u);
    }
    dst[i] = vec2<u32>(v.x | v.y << 16u, v.z | v.w << 16u);
}\n";
        let stage = include_str!("rgb/stage.wgsl");
        let variant = |name: &str, src: &str, dst: &str| pipeline(name, &format!("{src}{dst}{stage}"));
        Self {
            stage: [
                variant("blur stage, picture to sums", PX, TO_ACC),
                variant("blur stage, sums to sums", ACC, TO_ACC),
                variant("blur stage, sums to picture", ACC, TO_PX),
                variant("blur stage, picture to picture", PX, TO_PX),
            ],
            sample: pipeline("sample", include_str!("rgb/sample.wgsl")),
            writes: pipeline("colour writes", include_str!("rgb/writes.wgsl")),
            colour: pipeline("colour pictures", include_str!("rgb/colour.wgsl")),
            sprites: pipeline("sprites", include_str!("rgb/sprites.wgsl")),
            add: pipeline("sprites added", include_str!("rgb/add.wgsl")),
            bars: pipeline("bars", include_str!("rgb/bars.wgsl")),
            remap: pipeline("colour remap", include_str!("rgb/remap.wgsl")),
        }
    }
}

impl Pics {
    pub fn new(device: &wgpu::Device, w: u32, h: u32, n: u8) -> Self {
        let buffer = |label, size: u64, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(16),
                usage,
                mapped_at_creation: false,
            })
        };
        let px = (w * h) as u64 * 8;
        let pic = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        // New buffers are zeroed: the pictures start black.
        Self {
            w,
            h,
            pic: (0..n).map(|_| buffer("colour picture", px, pic)).collect(),
            s1: buffer("blur rows", px, wgpu::BufferUsages::STORAGE),
            acc: [0, 1]
                .map(|_| buffer("blur sums", px * 2, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST)),
            out: buffer("frame", stride as u64 * h as u64, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC),
            stride,
        }
    }

    /// Records a colour pass (others are not for these pictures).
    pub fn run(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, pl: &Pipelines, pass: &Pass) {
        let (w, h) = (self.w, self.h);
        match pass {
            Pass::CBlur { src, dst, across, down, wrap, finish } => {
                self.axis(device, encoder, pl, (&self.pic[*src as usize], &self.s1), across, false, *wrap, None);
                self.axis(device, encoder, pl, (&self.s1, &self.pic[*dst as usize]), down, true, *wrap, Some(*finish));
            }
            Pass::CSample { src, dst, xs, ys } => {
                let data: Vec<u32> = [w, h]
                    .into_iter()
                    .chain(xs.iter().flatten().copied())
                    .chain(ys.iter().flatten().copied())
                    .collect();
                let data = storage(device, "sample", &data);
                let group = bind(device, &pl.sample, &[&data, &self.pic[*src as usize], &self.pic[*dst as usize]]);
                dispatch(encoder, &pl.sample, &group, w * h);
            }
            Pass::CBars { pic, bars } => {
                let data: Vec<u32> = [w, h]
                    .into_iter()
                    .chain(bars.c0.iter().chain(&bars.c1).map(|&v| v as u32))
                    .chain(bars.cols.iter().flatten().map(|&v| v as u32))
                    .chain(bars.rows.iter().copied())
                    .collect();
                let data = storage(device, "bars", &data);
                let group = bind(device, &pl.bars, &[&data, &self.pic[*pic as usize]]);
                dispatch(encoder, &pl.bars, &group, w * h);
            }
            Pass::CSprites { pic, sprites } => {
                if sprites.list.is_empty() {
                    return;
                }
                // The sums (in the blur's first buffer, its sums done with).
                let sums = &self.acc[0];
                encoder.clear_buffer(sums, 0, Some((w * h) as u64 * 16));
                let data: Vec<u32> = [w, h, sprites.r2 as u32, sprites.list.len() as u32]
                    .into_iter()
                    .chain(sprites.xs.iter().chain(&sprites.ys).map(|&v| v as u32))
                    .collect();
                let data = storage(device, "sprites", &data);
                let lut = storage(device, "cone", &sprites.lut);
                let list = storage(device, "sprites", sprites.list.as_flattened());
                let group = bind(device, &pl.sprites, &[&data, &lut, &list, sums]);
                // A workgroup a cone.
                let n = sprites.list.len() as u32;
                let x = n.min(65535);
                let mut p = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
                p.set_pipeline(&pl.sprites);
                p.set_bind_group(0, &group, &[]);
                p.dispatch_workgroups(x, n.div_ceil(x), 1);
                drop(p);
                let data = storage(device, "sprites added", &[w, h]);
                let group = bind(device, &pl.add, &[&data, sums, &self.pic[*pic as usize]]);
                dispatch(encoder, &pl.add, &group, w * h);
            }
            _ => {}
        }
    }

    /// One axis of a blur, picture `from` into picture `to`, stage by stage.
    #[allow(clippy::too_many_arguments)]
    fn axis(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pl: &Pipelines,
        (from, to): (&wgpu::Buffer, &wgpu::Buffer),
        stages: &Stages,
        down: bool,
        wrap: bool,
        finish: Option<Finish>,
    ) {
        let (fin, loss) = match finish {
            None => (0, 0),
            Some(Finish::Loss(l)) => (1, l as u32),
            Some(Finish::Floor) => (2, 0),
        };
        let last = stages.len() - 1;
        for (k, st) in stages.iter().enumerate() {
            let src = if k == 0 { from } else { &self.acc[(k - 1) % 2] };
            let dst = if k == last { to } else { &self.acc[k % 2] };
            let variant = match (k == 0, k == last) {
                (true, false) => 0,
                (false, false) => 1,
                (false, true) => 2,
                (true, true) => 3,
            };
            let head = [self.w, self.h, down as u32, st.n, st.div, st.weights.is_some() as u32, wrap as u32, fin, loss];
            let data: Vec<u32> = head.into_iter().chain(st.weights.iter().flatten().copied()).collect();
            let data = storage(device, "blur stage", &data);
            let p = &pl.stage[variant];
            let group = bind(device, p, &[&data, src, dst]);
            dispatch(encoder, p, &group, self.w * self.h);
        }
    }

    /// Picture `dst` from `src` through `map` (on the GPU), the first `top_rows`
    /// rows from the two `top` positions.
    #[allow(clippy::too_many_arguments)]
    pub fn remap(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pl: &Pipelines,
        (src, dst): (u8, u8),
        map: &wgpu::Buffer,
        top: [[i32; 2]; 2],
        top_rows: u32,
    ) {
        let [[px, py], [qx, qy]] = top;
        let data =
            storage(device, "colour remap", &[self.w, self.h, top_rows, px as u32, py as u32, qx as u32, qy as u32]);
        let group = bind(device, &pl.remap, &[&data, map, &self.pic[src as usize], &self.pic[dst as usize]]);
        dispatch(encoder, &pl.remap, &group, self.w * self.h);
    }

    /// Colour writes on picture `pic` (sorted by pixel, `runs` rebased with the end
    /// after them): one invocation a pixel.
    pub fn writes(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pl: &Pipelines,
        pic: u8,
        writes: &[CWrite],
        runs: &[u32],
    ) {
        let count = runs.len() as u32 - 1;
        let data = storage(device, "colour writes", &[0, count]);
        let w = storage(device, "colour writes", bytemuck::cast_slice(writes));
        let r = storage(device, "runs", runs);
        let group = bind(device, &pl.writes, &[&data, &w, &r, &self.pic[pic as usize]]);
        dispatch(encoder, &pl.writes, &group, count);
    }

    /// Picture `pic` into the frame (`out`).
    pub fn colour(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pl: &Pipelines,
        pic: u8,
        flip: bool,
        black: bool,
    ) {
        let data = storage(device, "colour", &[self.w, self.h, self.stride / 4, flip as u32, black as u32]);
        let group = bind(device, &pl.colour, &[&data, &self.pic[pic as usize], &self.out]);
        dispatch(encoder, &pl.colour, &group, self.w * self.h);
    }
}
