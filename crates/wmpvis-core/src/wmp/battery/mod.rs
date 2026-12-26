//! Battery (`wmp.dll`): a component engine. Each preset combines effects drawn before
//! and after a movement shift (a per-pixel displacement map), with an optional
//! locked palette. Preset 0, Randomization, is built in; the stock presets follow
//! it in [`presets::PRESETS`].
//!
//! Ported: the engine (surfaces, palette, blur, movement maps and transitions),
//! every movement and effect, the 25 stock presets and Randomization. Not ported:
//! the keyboard commands and their help and information text. See
//! `docs/re/wmp-battery.md`.

mod dotplane;
mod effects;
mod engine;
mod hi;
mod movement;
pub mod presets;

pub use presets::PRESETS;

use dotplane::DotPlane;
use effects::{
    CircleWaveform, CosEdgeGradient, EdgeGradient, EdgeTrace, Galaxy, JDar, JiggyScribble, SpectrumEdge, WaveEdge,
};
use engine::{Engine, Fade};
use movement::{Kind, MapCache, MapKey, Movement, Movements};

use crate::pace::Pace;
use crate::params::{self, Param};
use crate::surface::Surface;
use crate::{MsvcRand, PlayState, Rand, TimedLevel, Visualization};

/// The resolution table at 0x4b9c8b60, indexed by `obj+0xd24` (default 1).
pub const RESOLUTIONS: [(i32, i32); 3] = [(256, 192), (384, 288), (512, 384)];

/// Preset titles as `GetPresetTitle` lists them: Randomization, then the stock presets.
pub const PRESET_NAMES: [&str; 26] = [
    "Randomization",
    "brightsphere",
    "dance of the freaky circles",
    "cominatcha",
    "cottonstar",
    "dandelionaid",
    "drinkdeep",
    "eletriarnation",
    "event horizon",
    "hizodge",
    "gemstonematrix",
    "sepiaswirl",
    "illuminator",
    "i see the truth",
    "kaleidovision",
    "chemicalnova",
    "lotus",
    "green is not your enemy",
    "relatively calm",
    "sleepyspray",
    "smoke or water?",
    "spider's last moment...",
    "strawberryaid",
    "the world",
    "my tornado is resting",
    "back to the groove",
];

/// An effect a preset draws before or after its movement.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    EdgeTrace,
    EdgeGradient,
    CosEdgeGradient,
    WaveEdge,
    SpectrumEdge,
    CircleWaveform,
    DotPlane,
    JDar,
    Galaxy,
    JiggyScribble,
}

/// E+0x3a, movement transitions (`PlayerTransitions`): without the registry value,
/// on when the machine has `TotalPhys` ≥ 500001 KiB and `AvailPhys` > `w·h·0x48`
/// bytes when the surfaces are made (0x4b8be347). Any machine now has that; a real
/// XP with less memory (a 192 MB VM) ran Randomization without transitions.
fn transitions(memory: Option<(u64, u64)>, w: i32, h: i32) -> bool {
    memory.is_none_or(|(total, avail)| total / 1024 >= 500_001 && avail > (w * h) as u64 * 0x48)
}

/// The `1/32767` (f32 3.051851e-05) the randomizers scale `rand()` by.
const RK: f64 = 3.0518509447574615e-05;

impl Effect {
    /// The engine's effect list (E+0x18) in creation order.
    const ENGINE: [Effect; 10] = [
        Effect::EdgeTrace,
        Effect::EdgeGradient,
        Effect::CosEdgeGradient,
        Effect::WaveEdge,
        Effect::SpectrumEdge,
        Effect::CircleWaveform,
        Effect::DotPlane,
        Effect::JDar,
        Effect::Galaxy,
        Effect::JiggyScribble,
    ];

    fn from_class(class: &str) -> Option<Self> {
        match class {
            "CEdgeTrace" => Some(Effect::EdgeTrace),
            "CEdgeGradiant" => Some(Effect::EdgeGradient),
            "CCosEdgeGradiant" => Some(Effect::CosEdgeGradient),
            "CWaveEdge" => Some(Effect::WaveEdge),
            "CSpectrumEdge" => Some(Effect::SpectrumEdge),
            "CCircleWaveform" => Some(Effect::CircleWaveform),
            "CDotPlane" => Some(Effect::DotPlane),
            "CJDar" => Some(Effect::JDar),
            "CGalaxy" => Some(Effect::Galaxy),
            "CJiggyScribble" => Some(Effect::JiggyScribble),
            _ => None,
        }
    }

    /// +0xa8: a pre effect sharing a bit with the movement's flags is skipped.
    fn flags(self) -> u32 {
        match self {
            Effect::EdgeTrace => EdgeTrace::FLAGS,
            Effect::EdgeGradient => EdgeGradient::FLAGS,
            Effect::CosEdgeGradient => CosEdgeGradient::FLAGS,
            Effect::WaveEdge => WaveEdge::FLAGS,
            Effect::SpectrumEdge => SpectrumEdge::FLAGS,
            Effect::CircleWaveform => CircleWaveform::FLAGS,
            Effect::DotPlane => DotPlane::FLAGS,
            Effect::JDar => JDar::FLAGS,
            Effect::Galaxy => Galaxy::FLAGS,
            Effect::JiggyScribble => JiggyScribble::FLAGS,
        }
    }
}

/// The engine's effect instances (one per class, shared by all presets).
struct Effects {
    edge_trace: EdgeTrace,
    edge_gradient: EdgeGradient,
    cos_edge: CosEdgeGradient,
    wave_edge: WaveEdge,
    spectrum_edge: SpectrumEdge,
    circle: CircleWaveform,
    dots: DotPlane,
    jdar: JDar,
    galaxy: Galaxy,
    jiggy: JiggyScribble,
}

impl Effects {
    /// The engine ctor (0x4b8c194e) creates them in this order; `CJDar`'s and
    /// `CGalaxy`'s ctors draw from `rand()`, which FinalConstruct has not seeded yet.
    fn new(ctor_rng: &mut MsvcRand) -> Self {
        Self {
            edge_trace: EdgeTrace::new(),
            edge_gradient: EdgeGradient::new(),
            cos_edge: CosEdgeGradient::new(),
            wave_edge: WaveEdge::new(),
            spectrum_edge: SpectrumEdge::new(),
            circle: CircleWaveform::new(),
            dots: DotPlane::new(),
            jdar: JDar::new(ctor_rng),
            galaxy: Galaxy::new(ctor_rng),
            jiggy: JiggyScribble::new(),
        }
    }

    fn params(&self, fx: Effect) -> &[f64; 8] {
        match fx {
            Effect::EdgeTrace => &self.edge_trace.params,
            Effect::EdgeGradient => &self.edge_gradient.params,
            Effect::CosEdgeGradient => &self.cos_edge.params,
            Effect::WaveEdge => &self.wave_edge.params,
            Effect::SpectrumEdge => &self.spectrum_edge.params,
            Effect::CircleWaveform => &self.circle.params,
            Effect::DotPlane => &self.dots.params,
            Effect::JDar => &self.jdar.params,
            Effect::Galaxy => &self.galaxy.params,
            Effect::JiggyScribble => &self.jiggy.params,
        }
    }

    fn params_mut(&mut self, fx: Effect) -> &mut [f64; 8] {
        match fx {
            Effect::EdgeTrace => &mut self.edge_trace.params,
            Effect::EdgeGradient => &mut self.edge_gradient.params,
            Effect::CosEdgeGradient => &mut self.cos_edge.params,
            Effect::WaveEdge => &mut self.wave_edge.params,
            Effect::SpectrumEdge => &mut self.spectrum_edge.params,
            Effect::CircleWaveform => &mut self.circle.params,
            Effect::DotPlane => &mut self.dots.params,
            Effect::JDar => &mut self.jdar.params,
            Effect::Galaxy => &mut self.galaxy.params,
            Effect::JiggyScribble => &mut self.jiggy.params,
        }
    }

    fn render(&mut self, fx: Effect, levels: &TimedLevel, e: &mut Engine, rng: &mut MsvcRand) {
        match fx {
            Effect::EdgeTrace => self.edge_trace.render(e),
            Effect::EdgeGradient => self.edge_gradient.render(e),
            Effect::CosEdgeGradient => self.cos_edge.render(e),
            Effect::WaveEdge => self.wave_edge.render(levels, e),
            Effect::SpectrumEdge => self.spectrum_edge.render(levels, e),
            Effect::CircleWaveform => self.circle.render(levels, e),
            Effect::DotPlane => self.dots.render(levels, e),
            Effect::JDar => self.jdar.render(levels, e, rng),
            Effect::Galaxy => self.galaxy.render(levels, e),
            Effect::JiggyScribble => self.jiggy.render(levels, e),
        }
    }

    /// Vtable +0 (0x4b8bf321): randomize (+0xc), then the effects' empty +8.
    fn randomize(&mut self, fx: Effect, rng: &mut MsvcRand) {
        let rk = |rng: &mut MsvcRand| rng.rand() as f64 * RK;
        let f = |v: f32| v as f64;
        match fx {
            // 0x4b8c6ecd.
            Effect::EdgeTrace => self.edge_trace.params[0] = (rng.rand() % 30 + 35) as f64,
            // 0x4b5b8eb9: nothing.
            Effect::EdgeGradient => {}
            // 0x4b8c7240.
            Effect::CosEdgeGradient => self.cos_edge.params[0] = rk(rng) * f(0.09),
            // 0x4b8c7325.
            Effect::WaveEdge => self.wave_edge.params[0] = (rng.rand() % 2) as f64,
            // 0x4b8c7411.
            Effect::SpectrumEdge => {
                let p = &mut self.spectrum_edge.params;
                p[0] = (rng.rand() % 10) as f64;
                p[1] = (rng.rand() % 10 * 2 + 2) as f64;
                p[2] = (rng.rand() % 11 + 4) as f64;
            }
            // 0x4b8c75fd: 1 circle, 2 with probability 1/5, plus 1 with 1/5.
            Effect::CircleWaveform => {
                let a = rng.rand() % 5;
                let b = rng.rand() % 5;
                let p = &mut self.circle.params;
                p[0] = (rng.rand() % 4) as f64;
                p[1] = ((if a == 0 { 2 } else { 1 }) + (b == 0) as i32) as f64;
                p[2] = rk(rng) * f(0.6) + f(0.05);
            }
            Effect::DotPlane => self.dots.randomize(rng),
            Effect::JDar => self.jdar.randomize(rng),
            Effect::Galaxy => self.galaxy.randomize(rng),
            // 0x4b8c8164.
            Effect::JiggyScribble => {
                let p = &mut self.jiggy.params;
                p[0] = (rng.rand() % 100 + 4) as f64;
                p[1] = (rng.rand() % 200 + 40) as f64;
                p[2] = (rng.rand() % 1000 + 300) as f64;
                p[3] = (rng.rand() % 20 + 1) as f64;
                p[4] = rk(rng) * f(0.6) + f(0.05);
                p[5] = (rng.rand() % 10) as f64;
                p[6] = (rng.rand() % 10) as f64;
            }
        }
    }
}

/// Randomization's own state (the built-in preset object, vtable 0x4b605460).
#[derive(Default)]
struct Randomizer {
    /// +0x650: frames until a new movement.
    move_timer: i32,
    /// +0x64c: frames until new effects.
    fx_timer: i32,
    /// +0x644: the height the size message gave (0 after activation).
    height: i32,
}

pub struct Battery {
    /// +0xd10: the `SetCurrentPreset` index (0 is Randomization).
    preset: usize,
    rng: MsvcRand,
    e: Engine,
    /// Preset+0x14: the fade the frame ends with.
    fade: Fade,
    /// The engine's shared component instances: effects and movements keep their
    /// state across presets.
    fx: Effects,
    movements: Movements,
    /// Movement base maps built so far, and the one being built ahead in
    /// [`Visualization::idle`].
    maps: MapCache,
    warming: Option<(MapKey, Movement)>,
    /// Preset+0x618: index into `movements`.
    current: Option<usize>,
    /// Preset+0x61c: Randomization's next movement, built a few rows a frame.
    next: Option<usize>,
    rz: Randomizer,
    pre: Vec<Effect>,
    post: Vec<Effect>,
    /// +0xf30: frames of fading out left after playback stops.
    stop_frames: i32,
    created: bool,
    /// +0xd24: the resolution index the surfaces were made at (`RESOLUTIONS`).
    res: usize,
    /// The registry's `Battery\Resolution` (default 1), which every creation reads.
    res_setting: usize,
    out: Surface,
    /// Enhanced mode (see `hi`), and the window's size in pixels for it.
    enhanced: bool,
    /// Smooth motion ([`Visualization::set_step`]): the frames run once a frame of
    /// time, the picture shown flowing on between them (`Engine::hi_view`); the
    /// palette the latest frame showed.
    pace: Pace,
    shown: [u32; 256],
    window: (usize, usize),
    /// Enhanced mode records for the GPU (`record`).
    record: bool,
    /// The machine's physical memory, total and available, in bytes, for the
    /// transitions default (see `transitions`); `None`: plenty.
    memory: Option<(u64, u64)>,
    /// A panel changed the preset's components ([`Visualization::set_param`]):
    /// selecting the preset again loads it afresh. With Randomization, `frozen`
    /// keeps the combination instead of picking new ones.
    edited: bool,
    frozen: bool,
}

/// "(none)" and the effects, for the panel's effect slots.
const EFFECT_CHOICES: [&str; 11] = [
    "(none)",
    "CEdgeTrace",
    "CEdgeGradiant",
    "CCosEdgeGradiant",
    "CWaveEdge",
    "CSpectrumEdge",
    "CCircleWaveform",
    "CDotPlane",
    "CJDar",
    "CGalaxy",
    "CJiggyScribble",
];

/// The effect slots a panel offers before (and after) the movement.
const SLOTS: usize = 4;

/// What a panel parameter of Battery's is.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Frozen,
    Locked,
    Movement,
    MovementParam(usize),
    Effect { post: bool, n: usize },
    EffectParam { post: bool, n: usize, k: usize },
}

impl Default for Battery {
    fn default() -> Self {
        Self::new()
    }
}

impl Battery {
    pub fn new() -> Self {
        Self::with_rand_state(1)
    }

    /// As after `srand(state)` (FinalConstruct seeds with `time()`). The components
    /// are constructed before that, from `rand()`'s state then: a fresh thread's
    /// (1) here, see [`Battery::with_states`].
    pub fn with_rand_state(state: u32) -> Self {
        Self::with_states(1, state)
    }

    /// `ctor_state`: `rand()`'s state when the object is created; `state`: the seed.
    pub fn with_states(ctor_state: u32, state: u32) -> Self {
        let mut ctor_rng = MsvcRand::with_seed(ctor_state);
        let (w, h) = RESOLUTIONS[1];
        let mut fade = Fade::new();
        fade.set_table(0, 255, 1);
        fade.build_ring(true);
        Self {
            preset: 0,
            rng: MsvcRand::with_seed(state),
            e: Engine::new(w, h),
            fade,
            fx: Effects::new(&mut ctor_rng),
            movements: Movements::new(),
            maps: MapCache::default(),
            warming: None,
            current: None,
            next: None,
            rz: Randomizer::default(),
            pre: Vec::new(),
            post: Vec::new(),
            stop_frames: 0,
            created: false,
            res: 1,
            res_setting: 1,
            out: Surface::new(w as usize, h as usize),
            enhanced: false,
            pace: Pace::default(),
            shown: [0; 256],
            window: (0, 0),
            record: false,
            memory: None,
            edited: false,
            frozen: false,
        }
    }

    /// The panel's parameters: Randomization's freeze, the palette lock, the
    /// movement and its `dbl1`..`dbl8`, then the effect slots before and after it
    /// (those in use and one more), each with its effect's numbers. An effect is one
    /// instance per class, so two slots of a class share their numbers.
    fn slots(&self) -> Vec<(Slot, Param)> {
        use params::Kind::*;
        // The numbers mean something else to each class: no range.
        let num = Float { min: 0.0, max: 0.0 };
        let mut v = Vec::new();
        if self.preset == 0 {
            v.push((Slot::Frozen, Param::new("frozen", "Keep this combination", "Randomization", Bool)));
        }
        v.push((Slot::Locked, Param::new("palette_locked", "Palette locked", "Palette", Bool)));
        v.push((Slot::Movement, Param::new("movement", "Class", "Movement", Choice(&MOVEMENTS))));
        if self.current.is_some() {
            for k in 0..8 {
                let p = Param::new(format!("movement.dbl{}", k + 1), format!("dbl{}", k + 1), "Movement", num.clone());
                v.push((Slot::MovementParam(k), p));
            }
        }
        for (post, list, name) in [(false, &self.pre, "pre"), (true, &self.post, "post")] {
            let title = if post { "After" } else { "Before" };
            for n in 0..(list.len() + 1).min(SLOTS) {
                let group = format!("{title} {}", n + 1);
                let id = format!("{name}{}", n + 1);
                v.push((Slot::Effect { post, n }, Param::new(&id, "Effect", &group, Choice(&EFFECT_CHOICES))));
                if n < list.len() {
                    for k in 0..8 {
                        let p = Param::new(format!("{id}.dbl{}", k + 1), format!("dbl{}", k + 1), &group, num.clone());
                        v.push((Slot::EffectParam { post, n, k }, p));
                    }
                }
            }
        }
        v
    }

    /// The panel changed something: keep the edit (Randomization stops picking).
    fn edit(&mut self) {
        self.edited = true;
        if self.preset == 0 {
            self.frozen = true;
        }
    }

    /// Movement `class` becomes current, with the parameters of the first stock
    /// preset that uses it (or random ones).
    fn set_movement(&mut self, class: &str) {
        let Some(kind) = Kind::from_class(class) else { return };
        let i = self.movements.find(kind);
        if self.current == Some(i) {
            return;
        }
        match PRESETS.iter().find(|p| p.current.class == class) {
            Some(p) => self.movements.list[i].load(p.current.params),
            None => {
                self.movements.list[i].randomize(&mut self.rng);
                self.movements.list[i].params_changed();
            }
        }
        self.current = Some(i);
        self.next = None;
    }

    /// The machine's physical memory (`GlobalMemoryStatus`'s `dwTotalPhys` and
    /// `dwAvailPhys`, bytes), which decides whether Randomization's movements
    /// transition; without it they do, as on any machine with 500 MB or more.
    pub fn set_memory(&mut self, total: u64, avail: u64) {
        self.memory = Some((total, avail));
    }

    /// 0x4b8be347: the resolution from the registry (`GetResolution`, 0x4b8bd6c7),
    /// the engine's size from the table, then 0x4b8be06e: both surfaces made anew
    /// and filled with 0, and every preset told the size (vt+0x14).
    fn create(&mut self) {
        self.created = true;
        self.res = self.res_setting.min(2);
        let (mut w, mut h) = RESOLUTIONS[self.res];
        self.e.hi = None;
        if self.enhanced && self.window.0 > 0 && self.window.1 > 0 {
            let (lw, lh, hi) = hi::Hi::fit(self.window.0 as i32, self.window.1 as i32, (w, h));
            (w, h, self.e.hi) = (lw, lh, Some(hi));
        }
        (self.e.w, self.e.h) = (w, h);
        self.e.rec = (self.record && self.e.hi.is_some()).then(Default::default);
        self.e.create_surfaces();
        self.e.flow = None;
        let (nw, nh) = self.e.dims();
        self.out = Surface::new(nw as usize, nh as usize);
        // The Randomizer's size handler (0x4b8c2ef3) stores the size, ends a message
        // it never began (0x4b8c2fd3) and puts back the palette lock it saved then,
        // false: a locked preset loses its lock. (The stock presets' handler,
        // 0x4b8c310d, keeps the lock as it found it.) Enhanced mode keeps it, and
        // times by the reference height.
        self.rz.height = self.e.scale_dims().1;
        if !self.enhanced {
            self.e.locked = false;
        }
    }

    /// The size enhanced mode would draw at now, if it differs from the surfaces'.
    fn wants_remake(&self) -> bool {
        let want = if self.enhanced && self.window.0 > 0 && self.window.1 > 0 {
            Some(hi::Hi::fit(self.window.0 as i32, self.window.1 as i32, RESOLUTIONS[self.res]).2)
        } else {
            None
        };
        self.created && (want != self.e.hi || (self.record && want.is_some()) != self.e.rec.is_some())
    }

    /// Whether every component of preset `index` is ported.
    pub fn supported(index: usize) -> bool {
        index == 0
            || PRESETS.get(index - 1).is_some_and(|p| {
                Kind::from_class(p.current.class).is_some()
                    && p.pre.iter().chain(p.post).all(|s| Effect::from_class(s.class).is_some())
            })
    }

    /// Builds a few rows of the base map of a preset near the current one whose
    /// map is not cached yet, so that switching to it does not stall.
    fn warm_maps(&mut self, rows: usize) {
        let _t = crate::profile::span("map warming");
        if self.e.hi.is_some() {
            return;
        }
        let (w, h) = (self.e.w, self.e.h);
        if self.warming.is_none() {
            let n = PRESETS.len() as isize;
            let cur = self.preset as isize - 1;
            let next = (1..=n).flat_map(|d| [cur + d, cur - d]).map(|i| i.rem_euclid(n) as usize).find_map(|i| {
                let p = &PRESETS[i];
                let kind = Kind::from_class(p.current.class)?;
                let key = Movement::key_for(kind, p.current.params, w, h);
                (!self.maps.contains(&key)).then_some((key, kind, p.current.params))
            });
            let Some((key, kind, params)) = next else { return };
            self.warming = Some((key, Movement::sized(kind, params, w, h)));
        }
        if let Some((key, m)) = &mut self.warming
            && m.build_base_rows(rows)
        {
            let key = *key;
            let base = m.take_base();
            self.maps.insert(key, base);
            self.warming = None;
        }
    }

    /// `SetCurrentPreset` (0x4b8bd35f).
    pub fn set_preset(&mut self, index: i32) -> bool {
        let Ok(index) = usize::try_from(index) else { return false };
        if !Self::supported(index) {
            return false;
        }
        if index != self.preset || self.edited {
            self.edited = false;
            self.frozen = false;
            // The old preset's deactivate (0x4b8c31ca) lets go of Randomization's
            // movements (its timers are on; the stock presets' are not).
            if self.preset == 0 {
                self.current = None;
                self.next = None;
            }
            self.preset = index;
            if index == 0 {
                self.activate_randomizer();
            } else {
                self.activate(&PRESETS[index - 1]);
            }
        }
        true
    }

    /// Randomization's activate (0x4b8c2eb4): the timers and size to 0 (so the
    /// next frame picks everything anew), and a fresh fade. The palette lock stays
    /// as the last preset left it.
    fn activate_randomizer(&mut self) {
        // Its own movements were let go when it was last deactivated.
        self.current = None;
        self.next = None;
        self.rz = Randomizer::default();
        self.fade = Fade::new();
        self.fade.set_table(0, 255, 1);
        self.fade.build_ring(true);
        self.pre.clear();
        self.post.clear();
    }

    /// Randomization's render (0x4b8c36c1) up to its text: count the timers down,
    /// pick a new movement and new effects when they run out, build three more rows
    /// of the next movement, then the frame.
    fn randomizer_frame(&mut self, levels: &TimedLevel) {
        self.rz.move_timer -= 1;
        self.rz.fx_timer -= 1;
        if self.rz.move_timer < 1 {
            // 0x4b8c2f36.
            let min = (self.rz.height / 3).max(60);
            self.rz.move_timer = self.rng.rand() % 390 + min;
            self.new_movement();
        }
        if self.rz.fx_timer < 1 {
            // 0x4b8c2f75.
            self.rz.fx_timer = self.rng.rand() % 310 + 90;
            self.new_effects();
        }
        if let Some(n) = self.next {
            self.movements.build_rows(n, &mut self.rng, false);
        }
        self.frame_step(levels);
    }

    /// 0x4b8c3d69: the current movement is freed, the next becomes current, and a
    /// random other one (the same object as before is allowed) becomes the next,
    /// sized with transition maps and randomized. With no current movement (the
    /// first time) it goes round again.
    fn new_movement(&mut self) {
        if let Some(c) = self.current.take() {
            self.movements.resize(c, 0, 0, false, None);
        }
        self.current = self.next.take();
        let n = self.movements.list.len() as i32;
        let next = loop {
            let i = (self.rng.rand() % n) as usize;
            if Some(i) != self.current || n <= 1 {
                break i;
            }
        };
        self.next = Some(next);
        let tr = transitions(self.memory, self.e.w, self.e.h);
        self.movements.resize(next, self.e.w, self.e.h, tr, self.e.hi);
        let m = &mut self.movements.list[next];
        m.randomize(&mut self.rng);
        m.params_changed();
        match self.current {
            None => self.new_movement(),
            Some(c) => self.movements.set_prev(next, Some(c)),
        }
    }

    /// 0x4b8c3e71: 0 or 1 pre effects of flags 1, then 1 or (one time in four) 2
    /// effects of flags 2, each pre or post by a coin. Each is randomized as picked;
    /// a pick of the wrong kind still costs its `rand()`, and one effect can be
    /// picked twice.
    fn new_effects(&mut self) {
        self.pre.clear();
        self.post.clear();
        let n = Effect::ENGINE.len() as i32;
        let mut k = self.rng.rand() % 2;
        while k > 0 {
            let fx = Effect::ENGINE[(self.rng.rand() % n) as usize];
            if fx.flags() & 1 != 0 {
                self.fx.randomize(fx, &mut self.rng);
                self.pre.push(fx);
                k -= 1;
            }
        }
        let mut k = (self.rng.rand() % 4 + 1) / 4 + 1;
        while k > 0 {
            let fx = Effect::ENGINE[(self.rng.rand() % n) as usize];
            if fx.flags() & 2 != 0 {
                self.fx.randomize(fx, &mut self.rng);
                // Then `rand() % 6 != 0` decides instead when the current movement's
                // +0xac has bit 0, which nothing sets.
                if self.rng.rand() % 2 == 0 {
                    self.post.push(fx);
                } else {
                    self.pre.push(fx);
                }
                k -= 1;
            }
        }
    }

    /// The registry preset's activate (0x4b8c30eb): reset its fade, then load it
    /// (0x4b8c43ae).
    fn activate(&mut self, p: &Preset) {
        self.fade = Fade::new();
        self.fade.set_table(0, 255, 1);
        self.fade.build_ring(true);
        self.pre.clear();
        self.post.clear();
        for (list, shifts) in [(&mut self.pre, p.pre), (&mut self.post, p.post)] {
            for s in shifts {
                let fx = Effect::from_class(s.class).expect("supported");
                // Parameters go in as read (OLEAUT's VariantChangeTypeEx); the
                // effects' "changed" hook (vtable +8) does nothing.
                *self.fx.params_mut(fx) = s.params;
                list.push(fx);
            }
        }
        let kind = Kind::from_class(p.current.class).expect("supported");
        let i = self.movements.find(kind);
        self.movements.list[i].load(p.current.params);
        self.current = Some(i);
        self.next = None;
        self.e.locked = p.palette_locked;
        if p.palette_locked {
            if let Some(pal) = p.palette {
                for (t, &c) in self.e.target.iter_mut().zip(pal.iter()) {
                    *t = c & 0xffffff;
                }
            }
            self.e.dirty = true;
        }
    }

    fn draw_effects(&mut self, post: bool, levels: &TimedLevel) {
        let flags = self.current.map_or(0, |i| self.movements.list[i].flags);
        let list = if post { &self.post } else { &self.pre };
        for &fx in list {
            // Pre effects sharing a bit with the movement are skipped.
            if post || fx.flags() & flags == 0 {
                self.fx.render(fx, levels, &mut self.e, &mut self.rng);
            }
        }
    }

    /// The preset's frame (0x4b8c482c): pre effects, movement, post effects, fade.
    fn frame_step(&mut self, levels: &TimedLevel) {
        self.draw_effects(false, levels);
        if let Some(i) = self.current {
            self.movements.apply(i, &mut self.e, &mut self.rng, &mut self.maps);
        }
        self.draw_effects(true, levels);
        self.e.blur(&self.fade.ring);
    }

    /// A frame after playback stops: a fresh fade, the same as the presets'
    /// (0x4b8bfcf9), then lines in index 1 (0x4b8c2a8a) along the top, bottom, left
    /// and right edges.
    fn stop_frame(&mut self) {
        let mut f = Fade::new();
        f.set_table(0, 255, 1);
        f.build_ring(true);
        self.e.blur(&f.ring);
        self.stop_frames -= 1;
        if self.e.hi.is_some() {
            return self.e.hi_border(1);
        }
        let (w, h) = (self.e.w as usize, self.e.h as usize);
        let a = &mut self.e.a;
        a[..w].fill(1);
        a[(h - 1) * w..].fill(1);
        for y in 0..h {
            a[y * w] = 1;
            a[y * w + w - 1] = 1;
        }
    }

    /// StretchBlt of the picture through `pal` (no flip); smooth motion's renders
    /// between frames `view`/256 of a frame on.
    fn present(&mut self, pal: &[u32; 256], fill: bool, view: u32) {
        let _t = crate::profile::span("present");
        let rgb = |c: u32| (c & 0xff) << 16 | (c & 0xff00) | (c >> 16) & 0xff;
        let lut: [u32; 256] = core::array::from_fn(|i| rgb(pal[i]));
        let w = self.e.dims().0 as usize;
        let view = !fill && view > 0 && self.e.hi.is_some() && self.e.hi_view(view);
        let fill = fill.then_some(lut[1]);
        if let Some(rec) = &mut self.e.rec {
            return rec.present(crate::record::Present::Indexed { lut: Box::new(lut), fill, flip: false, view });
        }
        let px = if view { &self.e.b } else { &self.e.a };
        crate::wmp::hires::present_indexed(px, w, false, &lut, fill, self.out.pixels_mut());
    }
}

impl Visualization for Battery {
    fn title(&self) -> &str {
        "Battery"
    }

    /// `Render` (0x4b8be55b).
    fn render(&mut self, levels: &TimedLevel) {
        if !self.created || self.wants_remake() {
            self.create();
        }
        // Render takes both surfaces' DCs (0x4b8c2a4c) before the palette step, and
        // the DC keeps the colour table it was created with: a palette change shows
        // a frame late.
        // Smooth motion: the frames once a frame of time (`frames` of them now).
        let smooth = self.e.hi.is_some() && self.pace.smooth();
        let frames = if smooth { self.pace.tick() } else { 1 };
        let view = if smooth { crate::wmp::hires::view_part(self.pace.frac()) } else { 0 };
        match levels.state {
            PlayState::Playing => {
                for _ in 0..frames {
                    self.shown = self.e.pal;
                    self.e.flow = None;
                    self.stop_frames = 300;
                    self.e.palette_step(&mut self.rng);
                    if self.preset == 0 && !self.frozen {
                        self.randomizer_frame(levels);
                    } else {
                        self.frame_step(levels);
                    }
                }
                let pal = self.shown;
                self.present(&pal, false, view);
            }
            PlayState::Stopped => {
                let mut fill = self.stop_frames < 1;
                for _ in 0..frames {
                    self.e.flow = None;
                    fill = self.stop_frames < 1;
                    if !fill {
                        self.stop_frame();
                    }
                }
                let pal = self.e.pal;
                self.present(&pal, fill, view);
            }
            PlayState::Paused => {
                let pal = self.e.pal;
                self.present(&pal, false, view);
            }
        }
    }

    fn frame(&self) -> &Surface {
        &self.out
    }

    fn resolutions(&self) -> &[(i32, i32)] {
        &RESOLUTIONS
    }

    fn resolution(&self) -> usize {
        self.res
    }

    /// `SetResolution` (0x4b8bd747, on the interface at obj+0xcf4): 0 is 256×192, 1
    /// 384×288, 2 512×384. A new index is stored (in the registry) and the surfaces
    /// are made again at once, even before the first frame: both cleared to 0 and
    /// every preset told the size, as on the first frame.
    fn set_resolution(&mut self, index: usize) -> bool {
        if index > 2 {
            return false;
        }
        if index != self.res {
            self.res_setting = index;
            self.create();
        }
        true
    }

    fn preset_names(&self) -> &[&'static str] {
        &PRESET_NAMES
    }

    fn resize(&mut self, width: usize, height: usize) {
        self.window = (width, height);
    }

    /// Enhanced Battery: see `hi`. The surfaces are made again (cleared) when the
    /// mode or, in enhanced mode, the window's size changes; the palette lock stays.
    fn set_enhanced(&mut self, on: bool) -> bool {
        self.enhanced = on;
        true
    }

    fn enhanced(&self) -> bool {
        self.enhanced
    }

    fn set_step(&mut self, step: f64) -> bool {
        self.pace.set(step);
        true
    }

    /// The surfaces are made again (cleared) at the next render.
    fn set_recording(&mut self, on: bool) -> bool {
        self.record = on;
        true
    }

    fn take_script(&mut self) -> Option<crate::record::Script> {
        self.e.rec.as_mut().map(|r| r.take())
    }

    fn current_preset(&self) -> usize {
        self.preset
    }

    fn select_preset(&mut self, index: usize) -> bool {
        i32::try_from(index).is_ok_and(|i| self.set_preset(i))
    }

    /// Six rows of a nearby preset's movement map (~1 ms).
    fn idle(&mut self) {
        self.warm_maps(6);
    }

    fn params(&self) -> Vec<Param> {
        self.slots().into_iter().map(|(_, p)| p).collect()
    }

    fn param(&self, index: usize) -> Option<f64> {
        let (slot, _) = *self.slots().get(index)?;
        let list = |post| if post { &self.post } else { &self.pre };
        Some(match slot {
            Slot::Frozen => self.frozen as u8 as f64,
            Slot::Locked => self.e.locked as u8 as f64,
            Slot::Movement => {
                let class = self.current.map(|i| self.movements.list[i].kind);
                MOVEMENTS.iter().position(|c| Kind::from_class(c) == class).unwrap_or(0) as f64
            }
            Slot::MovementParam(k) => self.movements.list[self.current?].params[k],
            Slot::Effect { post, n } => list(post)
                .get(n)
                .map_or(0, |fx| EFFECT_CHOICES.iter().position(|c| Effect::from_class(c) == Some(*fx)).unwrap_or(0))
                as f64,
            Slot::EffectParam { post, n, k } => {
                let fx = *list(post).get(n)?;
                self.fx.params(fx)[k]
            }
        })
    }

    /// Takes effect from the next frame: a movement's new numbers rebuild its map.
    /// An effect slot set to "(none)" removes it and the slots after it.
    fn set_param(&mut self, index: usize, value: f64) -> bool {
        let slots = self.slots();
        let Some((slot, p)) = slots.get(index) else { return false };
        let Some(v) = p.clamp(value) else { return false };
        // The same value is no edit (a saved Randomization before its first frame).
        if self.param(index) == Some(v) {
            return true;
        }
        match *slot {
            Slot::Frozen => {
                self.frozen = v != 0.0;
                self.edited = true;
                return true;
            }
            Slot::Locked => self.e.locked = v != 0.0,
            Slot::Movement => self.set_movement(MOVEMENTS[v as usize]),
            Slot::MovementParam(k) => {
                let Some(i) = self.current else { return false };
                let mut params = self.movements.list[i].params;
                params[k] = v;
                self.movements.list[i].load(params);
            }
            Slot::Effect { post, n } => {
                let list = if post { &mut self.post } else { &mut self.pre };
                match Effect::from_class(EFFECT_CHOICES[v as usize]) {
                    None => list.truncate(n),
                    Some(fx) if n < list.len() => list[n] = fx,
                    Some(fx) => list.push(fx),
                }
            }
            Slot::EffectParam { post, n, k } => {
                let fx = if post { self.post[n] } else { self.pre[n] };
                self.fx.params_mut(fx)[k] = v;
            }
        }
        self.edit();
        true
    }
}

/// One component of a preset: a class name as stored in the registry and its eight
/// parameters (`dbl1`..`dbl8`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shift {
    pub class: &'static str,
    pub params: [f64; 8],
}

/// A stored preset (one subkey of `HKCU\Software\Microsoft\MediaPlayer\Battery\Presets`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    /// The registry subkey name.
    pub key: &'static str,
    /// The title WMP shows.
    pub title: &'static str,
    /// The registry `Title` value: a `wmploc.dll` string resource.
    pub title_resource: &'static str,
    /// `PaletteLocked`: keep `palette` instead of fading through random palettes.
    pub palette_locked: bool,
    /// `PreShiftN`: effects drawn before the movement.
    pub pre: &'static [Shift],
    /// `CurrentShift`: the movement.
    pub current: Shift,
    /// `PostShiftN`: effects drawn after the movement.
    pub post: &'static [Shift],
    /// `Palette`: 256 entries, each the stored 4 bytes (a `PALETTEENTRY`: R, G, B, flags) as a
    /// little-endian `u32`.
    pub palette: Option<&'static [u32; 256]>,
}

/// Movement shifts (the engine's list at +0x28), in the order Battery creates them.
pub const MOVEMENTS: [&str; 14] = [
    "CLinearShift",
    "CThingusShift",
    "CZoomShift",
    "CRingSpinShift",
    "CStretchShift",
    "CTileShift",
    "CTrigShift",
    "CSinShimmerShift",
    "CEdgeFalloffShift",
    "CStarburstShift",
    "CSwirlShift",
    "CTrigStretchShift",
    "CTwirlocity",
    "CShiitake",
];

/// Effects (the engine's list at +0x18), in the order Battery creates them.
pub const EFFECTS: [&str; 10] = [
    "CEdgeTrace",
    "CEdgeGradiant",
    "CCosEdgeGradiant",
    "CWaveEdge",
    "CSpectrumEdge",
    "CCircleWaveform",
    "CDotPlane",
    "CJDar",
    "CGalaxy",
    "CJiggyScribble",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_presets() {
        assert_eq!(PRESETS.len(), 25);
        assert_eq!(PRESETS[0].title, "brightsphere");
        assert_eq!(PRESETS[24].title, "back to the groove");
        for p in &PRESETS {
            assert!(MOVEMENTS.contains(&p.current.class), "{}: {}", p.key, p.current.class);
            for s in p.pre.iter().chain(p.post) {
                assert!(EFFECTS.contains(&s.class) || MOVEMENTS.contains(&s.class), "{}: {}", p.key, s.class);
            }
        }
        assert_eq!(PRESETS.iter().filter(|p| p.palette.is_some()).count(), 17);
    }

    /// Enhanced mode makes the original's `rand()` calls, frame by frame, so
    /// Randomization picks the same movements, effects and palettes, whatever the
    /// window's shape.
    #[test]
    fn enhanced_keeps_the_rand_stream() {
        let mut orig = Battery::with_rand_state(12345);
        let mut enh = [(480, 270), (300, 540)].map(|(w, h)| {
            let mut b = Battery::with_rand_state(12345);
            b.resize(w, h);
            b.set_enhanced(true);
            b
        });
        let mut lv = TimedLevel { state: PlayState::Playing, ..Default::default() };
        let mut r = MsvcRand::with_seed(7);
        for f in 0..2500 {
            for c in 0..2 {
                for i in 0..1024 {
                    lv.frequency[c][i] = (r.rand() % 256) as u8 >> (i / 128);
                    lv.waveform[c][i] = (128 + r.rand() % 120 - 60) as u8;
                }
            }
            orig.render(&lv);
            for b in &mut enh {
                b.render(&lv);
                assert_eq!(orig.rng.state(), b.rng.state(), "{:?}, frame {f}", b.window);
            }
        }
    }
}
