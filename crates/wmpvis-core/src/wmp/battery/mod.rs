//! Battery (`wmp.dll`): a component engine. Each preset combines effects drawn before
//! and after a movement shift (a per-pixel displacement map), with an optional
//! locked palette. Preset 0, Randomization, is built in; the stock presets follow
//! it in [`presets::PRESETS`].
//!
//! The port of the engine itself is in progress; see `docs/re/wmp-battery.md`.

pub mod presets;

pub use presets::PRESETS;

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
    /// `Palette`: 256 entries, each the stored 4 bytes as a little-endian `u32`.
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
                assert!(
                    EFFECTS.contains(&s.class) || MOVEMENTS.contains(&s.class),
                    "{}: {}",
                    p.key,
                    s.class
                );
            }
        }
        assert_eq!(PRESETS.iter().filter(|p| p.palette.is_some()).count(), 17);
    }
}
