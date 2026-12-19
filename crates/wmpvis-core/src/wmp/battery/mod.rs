//! Battery (`wmp.dll`): a component engine. Each preset combines effects drawn before
//! and after a movement shift (a per-pixel displacement map), with an optional
//! locked palette. Preset 0, Randomization, is built in; the stock presets follow
//! it in [`presets::PRESETS`].
//!
//! Ported so far: the engine (surfaces, palette, blur, movement maps) and every
//! component the 25 stock presets use. Randomization and movement transitions are
//! not. See `docs/re/wmp-battery.md`.

mod dotplane;
mod effects;
mod engine;
mod movement;
pub mod presets;

pub use presets::PRESETS;

use dotplane::DotPlane;
use effects::{CircleWaveform, CosEdgeGradient, EdgeGradient, EdgeTrace, JDar, JiggyScribble, SpectrumEdge, WaveEdge};
use engine::{Engine, Fade};
use movement::{Kind, MapCache, MapKey, Movement};

use crate::surface::Surface;
use crate::{MsvcRand, PlayState, TimedLevel, Visualization};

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
    JiggyScribble,
}

impl Effect {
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
    jiggy: JiggyScribble,
}

impl Effects {
    /// The engine ctor (0x4b8c194e) creates them in this order; `CJDar`'s ctor
    /// draws from `rand()`, which FinalConstruct has not seeded yet.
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
            jiggy: JiggyScribble::new(),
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
            Effect::JiggyScribble => self.jiggy.render(levels, e),
        }
    }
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
    movements: Vec<Movement>,
    /// Movement base maps built so far, and the one being built ahead in
    /// [`Visualization::idle`].
    maps: MapCache,
    warming: Option<(MapKey, Movement)>,
    /// Preset+0x618: index into `movements`.
    current: Option<usize>,
    pre: Vec<Effect>,
    post: Vec<Effect>,
    /// +0xf30: frames of fading out left after playback stops.
    stop_frames: i32,
    created: bool,
    out: Surface,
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
            movements: Vec::new(),
            maps: MapCache::default(),
            warming: None,
            current: None,
            pre: Vec::new(),
            post: Vec::new(),
            stop_frames: 0,
            created: false,
            out: Surface::new(w as usize, h as usize),
        }
    }

    /// Whether every component of preset `index` is ported.
    pub fn supported(index: usize) -> bool {
        index >= 1
            && PRESETS.get(index - 1).is_some_and(|p| {
                Kind::from_class(p.current.class).is_some()
                    && p.pre.iter().chain(p.post).all(|s| Effect::from_class(s.class).is_some())
            })
    }

    /// Builds a few rows of the base map of a preset near the current one whose
    /// map is not cached yet, so that switching to it does not stall.
    fn warm_maps(&mut self, rows: usize) {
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
        if index != self.preset {
            self.preset = index;
            self.activate(&PRESETS[index - 1]);
        }
        true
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
        let i = match self.movements.iter().position(|m| m.kind == kind) {
            Some(i) => i,
            None => {
                self.movements.push(Movement::new(kind));
                self.movements.len() - 1
            }
        };
        self.movements[i].params = p.current.params;
        self.movements[i].params_changed();
        self.current = Some(i);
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
        let flags = self.current.map_or(0, |i| self.movements[i].flags);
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
            self.movements[i].apply(&mut self.e, &mut self.rng, &mut self.maps);
        }
        self.draw_effects(true, levels);
        self.e.blur(&self.fade.ring);
    }

    /// StretchBlt of the picture through `pal` (no flip).
    fn present(&mut self, pal: &[u32; 256], fill: bool) {
        let rgb = |c: u32| (c & 0xff) << 16 | (c & 0xff00) | (c >> 16) & 0xff;
        let w = self.e.w as usize;
        let px1 = rgb(pal[1]);
        for y in 0..self.e.h as usize {
            let src = &self.e.a[y * w..][..w];
            for (d, &s) in self.out.row_mut(y).iter_mut().zip(src) {
                *d = if fill { px1 } else { rgb(pal[s as usize]) };
            }
        }
    }
}

impl Visualization for Battery {
    fn title(&self) -> &str {
        "Battery"
    }

    /// `Render` (0x4b8be55b).
    fn render(&mut self, levels: &TimedLevel) {
        if !self.created {
            self.created = true;
            self.e.create_surfaces();
            // Then 0x4b8be06e tells every preset the size (vt+0x14). The Randomizer's
            // handler (0x4b8c2ef3) ends a message it never began (0x4b8c2fd3) and puts
            // back the palette lock it saved then, false: a preset chosen before the
            // first frame loses its lock. (The stock presets' handler, 0x4b8c310d,
            // keeps the lock as it found it.)
            self.e.locked = false;
        }
        // Render takes both surfaces' DCs (0x4b8c2a4c) before the palette step, and
        // the DC keeps the colour table it was created with: a palette change shows
        // a frame late.
        let pal = self.e.pal;
        match levels.state {
            PlayState::Playing => {
                self.stop_frames = 300;
                self.e.palette_step(&mut self.rng);
                if self.preset != 0 {
                    self.frame_step(levels);
                }
                self.present(&pal, false);
            }
            PlayState::Stopped => {
                if self.stop_frames < 1 {
                    self.present(&pal, true);
                } else {
                    // A fresh fade, the same as the presets' (0x4b8bfcf9).
                    let mut f = Fade::new();
                    f.set_table(0, 255, 1);
                    f.build_ring(true);
                    self.e.blur(&f.ring);
                    self.stop_frames -= 1;
                    // Then lines in index 1 (0x4b8c2a8a) along the top, bottom, left
                    // and right edges.
                    let (w, h) = (self.e.w as usize, self.e.h as usize);
                    let a = &mut self.e.a;
                    a[..w].fill(1);
                    a[(h - 1) * w..].fill(1);
                    for y in 0..h {
                        a[y * w] = 1;
                        a[y * w + w - 1] = 1;
                    }
                    self.present(&pal, false);
                }
            }
            PlayState::Paused => self.present(&pal, false),
        }
    }

    fn frame(&self) -> &Surface {
        &self.out
    }

    fn preset_names(&self) -> &[&'static str] {
        &PRESET_NAMES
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
}
