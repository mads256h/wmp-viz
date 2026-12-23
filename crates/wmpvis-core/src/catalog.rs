//! Every visualization, created the way WMP9's host created it: for the hosts (the
//! desktop app and the web page), so they set them up alike.

use crate::Visualization;
use crate::alchemy::Alchemy;
use crate::debug::Scope;
use crate::wmp::{Ambience, Bars, Battery, Particle, Plenoptic, Spikes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Alchemy,
    Bars,
    Spikes,
    Particle,
    Plenoptic,
    Ambience,
    Battery,
    /// A debug view of the audio data (not a WMP visualization).
    Scope,
}

impl Kind {
    /// In WMP9's menu order, the debug view last.
    pub const ALL: [Kind; 8] = [
        Kind::Alchemy,
        Kind::Bars,
        Kind::Spikes,
        Kind::Particle,
        Kind::Plenoptic,
        Kind::Ambience,
        Kind::Battery,
        Kind::Scope,
    ];

    /// The short name the hosts take (`--vis`, the page's URL).
    pub fn id(self) -> &'static str {
        match self {
            Kind::Alchemy => "alchemy",
            Kind::Bars => "bars",
            Kind::Spikes => "spikes",
            Kind::Particle => "particle",
            Kind::Plenoptic => "plenoptic",
            Kind::Ambience => "ambience",
            Kind::Battery => "battery",
            Kind::Scope => "scope",
        }
    }

    /// The visualization's title (its `GetTitle`), without creating it.
    pub fn title(self) -> &'static str {
        match self {
            Kind::Alchemy => "Alchemy",
            Kind::Bars => "Bars and Waves",
            Kind::Spikes => "Spikes",
            Kind::Particle => "Particle",
            Kind::Plenoptic => "Plenoptic",
            Kind::Ambience => "Ambience",
            Kind::Battery => "Battery",
            Kind::Scope => "Debug scope",
        }
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == id)
    }

    /// The visualization with `rand()` seeded by `seed` (the original seeds with
    /// `time(NULL)`), on preset `preset`, told the audio is stereo.
    pub fn create(self, seed: u32, preset: usize) -> Box<dyn Visualization> {
        match self {
            Kind::Alchemy => Box::new(Alchemy::new(seed)),
            Kind::Bars => {
                // The window size arrives with the host's first resize.
                let mut b = Bars::new(384, 288);
                b.media_info(2);
                b.select_preset(preset);
                Box::new(b)
            }
            Kind::Spikes => {
                let mut s = Spikes::new(384, 288);
                s.media_info(2);
                s.select_preset(preset);
                Box::new(s)
            }
            Kind::Particle => {
                let mut p = Particle::new(384, 288);
                p.media_info(2);
                p.select_preset(preset);
                Box::new(p)
            }
            Kind::Plenoptic => {
                // Random's picks come from rand(), whose state WMP shares with other code.
                let mut p = Plenoptic::with_rand_state(seed);
                p.media_info(2);
                p.select_preset(preset);
                Box::new(p)
            }
            Kind::Ambience => {
                // Palette changes and Random's picks come from rand(); Random reseeds it
                // with time().
                let mut a = Ambience::with_rand_state(seed);
                a.set_time(seed);
                a.media_info(2);
                a.select_preset(preset);
                Box::new(a)
            }
            Kind::Battery => {
                // Palette changes come from rand(), seeded with time() on creation.
                let mut b = Battery::with_rand_state(seed);
                b.select_preset(preset);
                Box::new(b)
            }
            Kind::Scope => Box::new(Scope::new(384, 288)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_ids() {
        for k in Kind::ALL {
            assert_eq!(k.create(1, 0).title(), k.title());
            assert_eq!(Kind::from_id(k.id()), Some(k));
        }
    }
}
