//! How a recorded [`Script`] runs on a GPU, for any GPU API: buffers to allocate,
//! maps to upload, and compute dispatches (a pipeline, its bindings, its workgroup
//! grid). The shaders (`plan/*.wgsl`) repeat the CPU's integer passes exactly.
//! `wmpvis_gpu::Indexed` replays plans with wgpu; the web page replays them with
//! WebGPU (`web/gpu.js`, from the wasm module's encoding). Everything that decides
//! what runs is here, so both are checked by the native tests.

use std::collections::HashMap;
use std::ops::Range;

use crate::record::{Finish, Map, Pass, Present, Script, Stages};

/// The presenting shader (render pipeline: `vs`, `fs`): a frame into the window, as
/// `present::Layout` says (XP's pick, or smooth for an enhanced frame made smaller).
pub const PRESENT: &str = include_str!("plan/present.wgsl");

/// A compute pipeline: its shader is [`Pipe::source`], entry point `main`, and its
/// bindings are group 0's, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pipe {
    /// 8-bit pictures (Battery's, Ambience's).
    Remap,
    Across,
    Down,
    Writes,
    Lut,
    Colour,
    /// Colour pictures (Plenoptic's, Alchemy's): a blur stage, picture to sums (0),
    /// sums to sums (1), sums to picture (2), picture to picture (3).
    Stage(u8),
    Sample,
    CWrites,
    CColour,
    Sprites,
    Add,
    Bars,
    CRemap,
}

impl Pipe {
    pub const ALL: [Pipe; 17] = [
        Pipe::Remap,
        Pipe::Across,
        Pipe::Down,
        Pipe::Writes,
        Pipe::Lut,
        Pipe::Colour,
        Pipe::Stage(0),
        Pipe::Stage(1),
        Pipe::Stage(2),
        Pipe::Stage(3),
        Pipe::Sample,
        Pipe::CWrites,
        Pipe::CColour,
        Pipe::Sprites,
        Pipe::Add,
        Pipe::Bars,
        Pipe::CRemap,
    ];

    /// Its place in [`Pipe::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&p| p == self).expect("listed")
    }

    pub fn name(self) -> &'static str {
        match self {
            Pipe::Remap => "remap",
            Pipe::Across => "blur across",
            Pipe::Down => "blur down",
            Pipe::Writes => "writes",
            Pipe::Lut => "lut",
            Pipe::Colour => "colour",
            Pipe::Stage(0) => "blur stage, picture to sums",
            Pipe::Stage(1) => "blur stage, sums to sums",
            Pipe::Stage(2) => "blur stage, sums to picture",
            Pipe::Stage(_) => "blur stage, picture to picture",
            Pipe::Sample => "sample",
            Pipe::CWrites => "colour writes",
            Pipe::CColour => "colour pictures",
            Pipe::Sprites => "sprites",
            Pipe::Add => "sprites added",
            Pipe::Bars => "bars",
            Pipe::CRemap => "colour remap",
        }
    }

    /// The WGSL source.
    pub fn source(self) -> String {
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
    dst[i] = vec2<u32>(v.x | (v.y << 16u), v.z | (v.w << 16u));
}\n";
        let body = match self {
            Pipe::Remap => include_str!("plan/remap.wgsl"),
            Pipe::Across => include_str!("plan/across.wgsl"),
            Pipe::Down => include_str!("plan/down.wgsl"),
            Pipe::Writes => include_str!("plan/writes.wgsl"),
            Pipe::Lut => include_str!("plan/lut.wgsl"),
            Pipe::Colour => include_str!("plan/colour.wgsl"),
            Pipe::Stage(v) => {
                let (src, dst) = [(PX, TO_ACC), (ACC, TO_ACC), (ACC, TO_PX), (PX, TO_PX)][v as usize];
                return format!(
                    "{}\n{src}{dst}{}",
                    include_str!("plan/common.wgsl"),
                    include_str!("plan/rgb/stage.wgsl")
                );
            }
            Pipe::Sample => include_str!("plan/rgb/sample.wgsl"),
            Pipe::CWrites => include_str!("plan/rgb/writes.wgsl"),
            Pipe::CColour => include_str!("plan/rgb/colour.wgsl"),
            Pipe::Sprites => include_str!("plan/rgb/sprites.wgsl"),
            Pipe::Add => include_str!("plan/rgb/add.wgsl"),
            Pipe::Bars => include_str!("plan/rgb/bars.wgsl"),
            Pipe::CRemap => include_str!("plan/rgb/remap.wgsl"),
        };
        format!("{}\n{body}", include_str!("plan/common.wgsl"))
    }
}

/// A GPU buffer the plans use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Res {
    /// The two 8-bit pictures (one `u32` a pixel), the blur's sums, the frame.
    Pic8(u8),
    Tmp8,
    Out8,
    /// The colour pictures (two words a pixel), the blur's rows, its sums (16
    /// bytes a pixel), the frame.
    CPic(u8),
    S1,
    Acc(u8),
    OutC,
    /// An uploaded map.
    Map(u32),
}

/// A dispatch's binding.
#[derive(Clone, Debug)]
pub enum Bind {
    Res(Res),
    /// Read-only storage: these words of [`Plan::words`].
    Words(Range<usize>),
    /// A uniform buffer: these words of [`Plan::words`].
    Uniform(Range<usize>),
    /// Read-only storage: these of the script's `writes`, or `cwrites`.
    Writes(Range<usize>),
    CWrites(Range<usize>),
}

#[derive(Clone, Debug)]
pub enum Cmd {
    /// A new buffer of `bytes` (all 0), replacing any before; usable as storage,
    /// copied from and to.
    Alloc { res: Res, bytes: u64 },
    /// A map (`Res::Map(id)`) with these pairs.
    Upload { id: u32, map: Map },
    /// The map is never used again.
    Forget { id: u32 },
    /// `bytes` of the buffer set to 0.
    Clear { res: Res, bytes: u64 },
    /// `pipe` with `binds` over a grid of `groups` workgroups.
    Dispatch { pipe: Pipe, binds: Vec<Bind>, groups: [u32; 2] },
}

/// Commands, and the words their bindings take.
#[derive(Debug, Default)]
pub struct Plan {
    pub cmds: Vec<Cmd>,
    pub words: Vec<u32>,
}

impl Plan {
    pub fn clear(&mut self) {
        self.cmds.clear();
        self.words.clear();
    }

    fn words(&mut self, w: impl IntoIterator<Item = u32>) -> Range<usize> {
        let a = self.words.len();
        self.words.extend(w);
        a..self.words.len()
    }

    fn dispatch(&mut self, pipe: Pipe, binds: Vec<Bind>, groups: [u32; 2]) {
        if groups[0] > 0 && groups[1] > 0 {
            self.cmds.push(Cmd::Dispatch { pipe, binds, groups });
        }
    }
}

/// `n` invocations, 256 a workgroup, in a grid at most 65535 wide.
pub fn groups(n: u32) -> [u32; 2] {
    let g = n.div_ceil(256);
    let x = g.clamp(1, 65535);
    [if n == 0 { 0 } else { x }, g.div_ceil(x)]
}

/// A frame's rows are this many bytes apart (a buffer-to-texture copy's
/// alignment).
pub fn stride(w: u32) -> u32 {
    (w * 4).next_multiple_of(256)
}

/// What a plan has coloured: the frame buffer, its row stride (bytes) and size.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    pub res: Res,
    pub stride: u32,
    pub size: [u32; 2],
}

/// Plans scripts, keeping what the GPU holds between them; one per visualization.
#[derive(Debug)]
pub struct Planner {
    /// The largest buffer binding the device takes (bytes).
    max_binding: u64,
    size8: Option<[u32; 2]>,
    /// Which 8-bit picture is current.
    cur: u8,
    sizec: Option<[u32; 2]>,
    /// Maps on the GPU, by the address of the visualization's: holding the map
    /// keeps the address from being reused. Forgotten once the visualization lets
    /// go of it.
    maps: HashMap<usize, (u32, Map)>,
    next_id: u32,
    present: Option<Present>,
}

impl Planner {
    pub fn new(max_binding: u64) -> Self {
        Self { max_binding, size8: None, cur: 0, sizec: None, maps: HashMap::new(), next_id: 0, present: None }
    }

    /// The size of the picture shown, once there is one.
    pub fn size(&self) -> Option<[u32; 2]> {
        match self.present.as_ref()? {
            Present::Indexed { .. } => self.size8,
            Present::Colour { .. } => self.sizec,
        }
    }

    /// The current 8-bit picture, and colour picture `pic`, for reading back.
    pub fn picture8(&self) -> Res {
        Res::Pic8(self.cur)
    }

    /// `script`'s passes onto `plan`; an error if the device cannot hold its
    /// pictures.
    pub fn plan(&mut self, script: &Script, plan: &mut Plan) -> Result<(), String> {
        for pass in &script.passes {
            self.pass(script, pass, plan)?;
        }
        if let Some(p) = &script.present {
            self.present = Some(p.clone());
        }
        // Maps the visualization no longer holds can never come again.
        self.maps.retain(|_, (id, m)| {
            let keep = Map::strong_count(m) > 1;
            if !keep {
                plan.cmds.push(Cmd::Forget { id: *id });
            }
            keep
        });
        Ok(())
    }

    /// Colours the picture shown into its frame buffer; `None` if there is
    /// nothing to show yet.
    pub fn colour(&self, plan: &mut Plan) -> Option<Shown> {
        match self.present.as_ref()? {
            Present::Indexed { lut, fill, flip, view } => {
                let [w, h] = self.size8?;
                let stride = stride(w);
                let head = [w, h, stride / 4, fill.is_some() as u32, fill.unwrap_or(0), *flip as u32];
                let data = plan.words(head.into_iter().chain(lut.iter().copied()));
                let pic = if *view { 1 - self.cur } else { self.cur };
                let binds = vec![Bind::Words(data), Bind::Res(Res::Pic8(pic)), Bind::Res(Res::Out8)];
                plan.dispatch(Pipe::Colour, binds, groups(w * h));
                Some(Shown { res: Res::Out8, stride, size: [w, h] })
            }
            &Present::Colour { pic, flip, black } => {
                let [w, h] = self.sizec?;
                let stride = stride(w);
                let data = plan.words([w, h, stride / 4, flip as u32, black as u32]);
                let binds = vec![Bind::Words(data), Bind::Res(Res::CPic(pic)), Bind::Res(Res::OutC)];
                plan.dispatch(Pipe::CColour, binds, groups(w * h));
                Some(Shown { res: Res::OutC, stride, size: [w, h] })
            }
        }
    }

    /// The map's id, uploaded the first time.
    fn map(&mut self, map: &Map, n: u32, plan: &mut Plan) -> u32 {
        assert_eq!(map.len(), n as usize, "a map of the picture's size");
        let key = Map::as_ptr(map) as usize;
        if let Some((id, _)) = self.maps.get(&key) {
            return *id;
        }
        let id = self.next_id;
        self.next_id += 1;
        plan.cmds.push(Cmd::Upload { id, map: map.clone() });
        self.maps.insert(key, (id, map.clone()));
        id
    }

    fn pass(&mut self, script: &Script, pass: &Pass, plan: &mut Plan) -> Result<(), String> {
        use Bind::Res as R;
        match pass {
            &Pass::Reset { w, h } => {
                let n = (w * h) as u64 * 4;
                for (res, bytes) in
                    [(Res::Pic8(0), n), (Res::Pic8(1), n), (Res::Tmp8, n), (Res::Out8, stride(w) as u64 * h as u64)]
                {
                    plan.cmds.push(Cmd::Alloc { res, bytes });
                }
                self.size8 = Some([w, h]);
                self.cur = 0;
            }
            &Pass::CReset { w, h, n } => {
                let px = (w * h) as u64 * 8;
                if px * 2 > self.max_binding {
                    self.sizec = None;
                    return Err(format!("{w}x{h} colour pictures do not fit this device's buffers"));
                }
                let pics = (0..n).map(|i| (Res::CPic(i), px));
                let rest = [
                    (Res::S1, px),
                    (Res::Acc(0), px * 2),
                    (Res::Acc(1), px * 2),
                    (Res::OutC, stride(w) as u64 * h as u64),
                ];
                for (res, bytes) in pics.chain(rest) {
                    plan.cmds.push(Cmd::Alloc { res, bytes });
                }
                self.sizec = Some([w, h]);
            }
            Pass::Writes { writes, runs } => {
                if self.size8.is_none() || writes.is_empty() {
                    return Ok(());
                }
                let count = runs.len() as u32;
                let data = plan.words([0, count]);
                let r = rebased(plan, &script.runs[runs.clone()], writes);
                plan.dispatch(
                    Pipe::Writes,
                    vec![Bind::Words(data), Bind::Writes(writes.clone()), Bind::Words(r), R(Res::Pic8(self.cur))],
                    groups(count),
                );
            }
            Pass::Remap { map, old, view } => {
                let Some([w, h]) = self.size8 else { return Ok(()) };
                let id = self.map(map, w * h, plan);
                let old_id = old.as_ref().map_or(id, |(m, _)| self.map(m, w * h, plan));
                let t = old.as_ref().map_or(0, |(_, t)| *t);
                let [part, jump] = view.unwrap_or([0, 0]);
                let params = plan.words([w, h, t, old.is_some() as u32, part as u32, jump as u32, 0, 0]);
                let binds = vec![
                    Bind::Uniform(params),
                    R(Res::Pic8(self.cur)),
                    R(Res::Pic8(1 - self.cur)),
                    R(Res::Map(id)),
                    R(Res::Map(old_id)),
                ];
                plan.dispatch(Pipe::Remap, binds, groups(w * h));
                if view.is_none() {
                    self.cur = 1 - self.cur;
                }
            }
            Pass::Blur { kh, kv, ring, wrap } => {
                let Some([w, h]) = self.size8 else { return Ok(()) };
                let head = |k: &[u32]| [w, h, *wrap as u32, (k.len() / 2) as u32];
                let a = plan.words(head(kh).into_iter().chain(kh.iter().copied()));
                let d =
                    plan.words(head(kv).into_iter().chain(kv.iter().copied()).chain(ring.iter().map(|&v| v as u32)));
                let (src, dst) = (Res::Pic8(self.cur), Res::Pic8(1 - self.cur));
                plan.dispatch(Pipe::Across, vec![Bind::Words(a), R(src), R(Res::Tmp8)], [w.div_ceil(256), h]);
                plan.dispatch(Pipe::Down, vec![Bind::Words(d), R(Res::Tmp8), R(dst)], [w.div_ceil(32), h.div_ceil(8)]);
                self.cur = 1 - self.cur;
            }
            // A fill is the table pass over every row with every entry `c`.
            Pass::Fill(c) => self.lut(&[*c; 256], u32::MAX, 0, plan),
            Pass::Lut { lut, rows, cols } => self.lut(lut, *rows, *cols, plan),
            Pass::CBlur { src, dst, across, down, wrap, finish } => {
                let Some(size) = self.sizec else { return Ok(()) };
                axis(plan, size, (Res::CPic(*src), Res::S1), across, false, *wrap, None);
                axis(plan, size, (Res::S1, Res::CPic(*dst)), down, true, *wrap, Some(*finish));
            }
            Pass::CSample { src, dst, xs, ys } => {
                let Some([w, h]) = self.sizec else { return Ok(()) };
                let data = plan
                    .words([w, h].into_iter().chain(xs.iter().flatten().copied()).chain(ys.iter().flatten().copied()));
                plan.dispatch(
                    Pipe::Sample,
                    vec![Bind::Words(data), R(Res::CPic(*src)), R(Res::CPic(*dst))],
                    groups(w * h),
                );
            }
            Pass::CWrites { pic, writes, runs } => {
                if self.sizec.is_none() || writes.is_empty() {
                    return Ok(());
                }
                let count = runs.len() as u32;
                let data = plan.words([0, count]);
                let r = rebased(plan, &script.runs[runs.clone()], writes);
                plan.dispatch(
                    Pipe::CWrites,
                    vec![Bind::Words(data), Bind::CWrites(writes.clone()), Bind::Words(r), R(Res::CPic(*pic))],
                    groups(count),
                );
            }
            Pass::CSprites { pic, sprites } => {
                let Some([w, h]) = self.sizec else { return Ok(()) };
                if sprites.list.is_empty() {
                    return Ok(());
                }
                // The sums (in the blur's first buffer, its sums done with).
                plan.cmds.push(Cmd::Clear { res: Res::Acc(0), bytes: (w * h) as u64 * 16 });
                let n = sprites.list.len() as u32;
                let head = [w, h, sprites.r2 as u32, n];
                let data = plan.words(head.into_iter().chain(sprites.xs.iter().chain(&sprites.ys).map(|&v| v as u32)));
                let lut = plan.words(sprites.lut.iter().copied());
                let list = plan.words(sprites.list.as_flattened().iter().copied());
                // A workgroup a cone.
                let x = n.min(65535);
                plan.dispatch(
                    Pipe::Sprites,
                    vec![Bind::Words(data), Bind::Words(lut), Bind::Words(list), R(Res::Acc(0))],
                    [x, n.div_ceil(x)],
                );
                let data = plan.words([w, h]);
                plan.dispatch(Pipe::Add, vec![Bind::Words(data), R(Res::Acc(0)), R(Res::CPic(*pic))], groups(w * h));
            }
            Pass::CBars { pic, bars } => {
                let Some([w, h]) = self.sizec else { return Ok(()) };
                let data = plan.words(
                    [w, h]
                        .into_iter()
                        .chain(bars.c0.iter().chain(&bars.c1).map(|&v| v as u32))
                        .chain(bars.cols.iter().flatten().map(|&v| v as u32))
                        .chain(bars.rows.iter().copied()),
                );
                plan.dispatch(Pipe::Bars, vec![Bind::Words(data), R(Res::CPic(*pic))], groups(w * h));
            }
            Pass::CRemap { src, dst, map, top, top_rows, part, jump } => {
                let Some([w, h]) = self.sizec else { return Ok(()) };
                let id = self.map(map, w * h, plan);
                let [[px, py], [qx, qy]] = *top;
                let data =
                    plan.words([w, h, *top_rows, px as u32, py as u32, qx as u32, qy as u32, *part, *jump as u32]);
                let binds = vec![Bind::Words(data), R(Res::Map(id)), R(Res::CPic(*src)), R(Res::CPic(*dst))];
                plan.dispatch(Pipe::CRemap, binds, groups(w * h));
            }
        }
        Ok(())
    }

    /// The edge strips (`rows` at the top and bottom, `cols` at the sides) through `lut`.
    fn lut(&mut self, lut: &[u8; 256], rows: u32, cols: u32, plan: &mut Plan) {
        let Some([w, h]) = self.size8 else { return };
        let data = plan.words([w, h, rows.min(h), cols].into_iter().chain(lut.iter().map(|&v| v as u32)));
        plan.dispatch(Pipe::Lut, vec![Bind::Words(data), Bind::Res(Res::Pic8(self.cur))], groups(w * h));
    }
}

/// A pass's runs from its writes' start, with where the last ends after them.
fn rebased(plan: &mut Plan, runs: &[u32], writes: &Range<usize>) -> Range<usize> {
    let base = writes.start as u32;
    plan.words(runs.iter().map(|&r| r - base).chain([writes.len() as u32]))
}

/// One axis of a colour blur, picture `from` into picture `to`, stage by stage
/// (the sums between them in the two `Acc` buffers in turn).
fn axis(
    plan: &mut Plan,
    [w, h]: [u32; 2],
    (from, to): (Res, Res),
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
        let src = if k == 0 { from } else { Res::Acc(((k - 1) % 2) as u8) };
        let dst = if k == last { to } else { Res::Acc((k % 2) as u8) };
        let variant = match (k == 0, k == last) {
            (true, false) => 0,
            (false, false) => 1,
            (false, true) => 2,
            (true, true) => 3,
        };
        let head = [w, h, down as u32, st.n, st.div, st.weights.is_some() as u32, wrap as u32, fin, loss];
        let data = plan.words(head.into_iter().chain(st.weights.iter().flatten().copied()));
        plan.dispatch(Pipe::Stage(variant), vec![Bind::Words(data), Bind::Res(src), Bind::Res(dst)], groups(w * h));
    }
}
