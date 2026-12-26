//! Parameters a visualization offers for editing ([`Visualization::params`]): what
//! the hosts' panels show, how a set of values is written down as text, and the
//! custom presets made from them.
//!
//! Every value is an `f64`: a number as it is, a flag 0 or 1, a colour its
//! `COLORREF` (0x00BBGGRR), a choice its index. A visualization's list can change
//! when a value does (Battery's components each bring their own), so hosts read it
//! again after a change.
//!
//! The original stays the default: nothing changes until a host sets a value.

use crate::Visualization;

/// What a parameter's value is and the range a panel offers.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A number; `min..=max` is the range a slider covers (typing may go beyond).
    /// `min == max`: no range is known (a panel picks one around the value).
    Float {
        min: f64,
        max: f64,
    },
    /// A whole number in `min..=max`.
    Int {
        min: i64,
        max: i64,
    },
    Bool,
    /// A `COLORREF`.
    Color,
    /// An index into these names.
    Choice(&'static [&'static str]),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    /// Unique in the list, stable across versions (saved presets name it).
    pub id: String,
    pub label: String,
    /// Parameters with the same group are shown together, in list order.
    pub group: String,
    pub kind: Kind,
}

impl Param {
    pub fn new(id: impl Into<String>, label: impl Into<String>, group: impl Into<String>, kind: Kind) -> Self {
        Self { id: id.into(), label: label.into(), group: group.into(), kind }
    }

    /// `v` as this parameter holds it: a whole number, a flag 0 or 1, a colour's 24
    /// bits, a choice in range. `None` for NaN and the infinities.
    pub fn clamp(&self, v: f64) -> Option<f64> {
        if !v.is_finite() {
            return None;
        }
        Some(match &self.kind {
            Kind::Float { .. } => v,
            Kind::Int { min, max } => v.round().clamp(*min as f64, *max as f64),
            Kind::Bool => (v != 0.0) as u8 as f64,
            Kind::Color => (v.round().clamp(0.0, 16777215.0) as u32) as f64,
            Kind::Choice(names) => v.round().clamp(0.0, names.len().saturating_sub(1) as f64),
        })
    }

    /// The value as saved: numbers as they are (round-trip exact), flags
    /// true/false, colours `#RRGGBB`, choices by name.
    pub fn format(&self, v: f64) -> String {
        match &self.kind {
            Kind::Float { .. } => format!("{v}"),
            Kind::Int { .. } => format!("{}", v as i64),
            Kind::Bool => (v != 0.0).to_string(),
            Kind::Color => {
                let c = v as u32;
                format!("#{:02X}{:02X}{:02X}", c & 0xff, c >> 8 & 0xff, c >> 16 & 0xff)
            }
            Kind::Choice(names) => names.get(v as usize).copied().unwrap_or("").to_string(),
        }
    }

    /// The inverse of [`format`](Self::format).
    pub fn parse(&self, s: &str) -> Option<f64> {
        let s = s.trim();
        let v = match &self.kind {
            Kind::Float { .. } | Kind::Int { .. } => s.parse().ok()?,
            Kind::Bool => match s {
                "true" | "1" => 1.0,
                "false" | "0" => 0.0,
                _ => return None,
            },
            Kind::Color => {
                let h = s.strip_prefix('#')?;
                let rgb = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)?;
                ((rgb >> 16) | (rgb & 0xff00) | (rgb & 0xff) << 16) as f64
            }
            Kind::Choice(names) => names.iter().position(|n| *n == s)? as f64,
        };
        self.clamp(v)
    }
}

/// The values of `vis`'s parameters, one `id=value` line each.
pub fn save(vis: &dyn Visualization) -> String {
    let mut out = String::new();
    for (i, p) in vis.params().iter().enumerate() {
        if let Some(v) = vis.param(i) {
            out += &format!("{}={}\n", p.id, p.format(v));
        }
    }
    out
}

/// Sets the values [`save`] wrote, in order (a line may bring parameters that
/// later lines set, as Battery's components do). Unknown ids and bad values are
/// skipped; returns how many were set.
pub fn load(vis: &mut dyn Visualization, text: &str) -> usize {
    let mut n = 0;
    for line in text.lines() {
        let Some((id, value)) = line.split_once('=') else { continue };
        let list = vis.params();
        let Some(i) = list.iter().position(|p| p.id == id.trim()) else { continue };
        if let Some(v) = list[i].parse(value)
            && vis.set_param(i, v)
        {
            n += 1;
        }
    }
    n
}

/// A preset of the user's: a stock preset with values set over it.
#[derive(Clone, Debug, PartialEq)]
pub struct Custom {
    /// The visualization's id ([`crate::catalog::Kind::id`]).
    pub vis: String,
    pub name: String,
    /// The preset selected before the values are set.
    pub base: usize,
    /// As [`save`] wrote them.
    pub values: String,
}

impl Custom {
    /// Selects the base preset and sets the values; false if the base cannot be
    /// selected.
    pub fn apply(&self, vis: &mut dyn Visualization) -> bool {
        if !vis.select_preset(self.base) {
            return false;
        }
        load(vis, &self.values);
        true
    }
}

/// Custom presets as text: for each, a `[vis] name` line, `base=N`, then its values.
pub fn write_customs(list: &[Custom]) -> String {
    let mut out = String::new();
    for c in list {
        out += &format!("[{}] {}\nbase={}\n{}", c.vis, c.name.replace('\n', " "), c.base, c.values);
        if !c.values.is_empty() && !c.values.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out
}

/// The inverse of [`write_customs`]; lines it cannot place are skipped.
pub fn read_customs(text: &str) -> Vec<Custom> {
    let mut list: Vec<Custom> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix('[')
            && let Some((vis, name)) = rest.split_once(']')
        {
            list.push(Custom { vis: vis.into(), name: name.trim().into(), base: 0, values: String::new() });
        } else if let Some(c) = list.last_mut() {
            if let Some(b) = line.strip_prefix("base=") {
                c.base = b.trim().parse().unwrap_or(0);
            } else if line.contains('=') {
                c.values += line;
                c.values.push('\n');
            }
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        let f = Param::new("f", "F", "", Kind::Float { min: 0.0, max: 1.0 });
        let v = f32::from_bits(0x3c23d70a) as f64;
        assert_eq!(f.parse(&f.format(v)), Some(v));
        let c = Param::new("c", "C", "", Kind::Color);
        assert_eq!(c.format(0x10ff20 as f64), "#20FF10");
        assert_eq!(c.parse("#20FF10"), Some(0x10ff20 as f64));
        assert_eq!(c.parse("#20FF1"), None);
        let ch = Param::new("m", "M", "", Kind::Choice(&["a", "b"]));
        assert_eq!(ch.parse(&ch.format(1.0)), Some(1.0));
        let i = Param::new("i", "I", "", Kind::Int { min: 0, max: 9 });
        assert_eq!(i.parse("12"), Some(9.0));
        assert_eq!(Param::new("b", "B", "", Kind::Bool).parse("true"), Some(1.0));
    }

    /// Every value saved comes back, on every visualization and preset.
    #[test]
    fn saved_values_load_back() {
        for kind in crate::catalog::Kind::ALL {
            let mut v = kind.create(7, 0);
            for preset in 0..v.preset_names().len().max(1) {
                if !v.select_preset(preset) && preset > 0 {
                    continue;
                }
                let text = save(v.as_ref());
                let mut w = kind.create(7, preset);
                load(w.as_mut(), &text);
                assert_eq!(save(w.as_ref()), text, "{} preset {preset}", kind.id());
            }
        }
    }

    /// Battery: an edited setup saved as a custom preset comes back on a fresh
    /// instance, and selecting the preset again undoes the edit.
    #[test]
    fn battery_custom_preset() {
        use crate::catalog::Kind as Vis;
        let mut b = Vis::Battery.create(7, 3);
        let stock = save(b.as_ref());
        let set = |b: &mut Box<dyn Visualization>, id: &str, v: f64| {
            let i = b.params().iter().position(|p| p.id == id).unwrap();
            assert!(b.set_param(i, v), "{id}");
        };
        set(&mut b, "movement", 2.0);
        set(&mut b, "movement.dbl1", 0.03);
        set(&mut b, "post1", 6.0);
        set(&mut b, "post1.dbl2", 3.0);
        set(&mut b, "palette_locked", 1.0);
        let edited = save(b.as_ref());
        assert_ne!(edited, stock);
        assert!(edited.contains("movement=CZoomShift\nmovement.dbl1=0.03\n"), "{edited}");
        let custom = Custom { vis: "battery".into(), name: "x".into(), base: 3, values: edited.clone() };
        let mut c = Vis::Battery.create(7, 0);
        assert!(custom.apply(c.as_mut()));
        assert_eq!(save(c.as_ref()), edited);
        // Removing the first slot removes the rest.
        set(&mut b, "post1", 0.0);
        assert!(!b.params().iter().any(|p| p.id == "post2"));
        b.select_preset(3);
        assert_eq!(save(b.as_ref()), stock);
    }

    /// Selecting a preset undoes the panel's edits, also of settings the preset
    /// does not set (Bars' presets leave most alone).
    #[test]
    fn preset_undoes_edits() {
        use crate::catalog::Kind as Vis;
        for (kind, presets) in [
            (Vis::Bars, 0..2),
            (Vis::Spikes, 0..2),
            (Vis::Particle, 0..2),
            (Vis::Ambience, 0..14),
            (Vis::Plenoptic, 0..7),
            (Vis::Alchemy, 0..1),
        ] {
            for preset in presets {
                let mut v = kind.create(7, preset);
                if v.params().is_empty() {
                    continue;
                }
                let before = save(v.as_ref());
                for i in 0..v.params().len() {
                    let p = &v.params()[i];
                    let new = match p.kind {
                        Kind::Float { max, .. } => max,
                        Kind::Int { max, .. } => max as f64,
                        Kind::Bool => 1.0 - v.param(i).unwrap(),
                        Kind::Color => 0x123456 as f64,
                        Kind::Choice(n) => (n.len() - 1) as f64,
                    };
                    v.set_param(i, new);
                }
                assert_ne!(save(v.as_ref()), before);
                v.select_preset(preset);
                assert_eq!(save(v.as_ref()), before, "{} preset {preset}", kind.id());
            }
        }
    }

    /// Editing Randomization keeps its combination.
    #[test]
    fn battery_randomization_freezes() {
        let mut b = crate::catalog::Kind::Battery.create(7, 0);
        let i = b.params().iter().position(|p| p.id == "palette_locked").unwrap();
        b.set_param(i, 1.0);
        assert_eq!(b.param(0), Some(1.0), "frozen");
    }

    #[test]
    fn customs_round_trip() {
        let list = vec![
            Custom { vis: "bars".into(), name: "Mine".into(), base: 1, values: "gain=1.5\nmode=Scope\n".into() },
            Custom { vis: "battery".into(), name: "Two words".into(), base: 3, values: String::new() },
        ];
        assert_eq!(read_customs(&write_customs(&list)), list);
    }
}
