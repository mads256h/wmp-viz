//! The visualizations built into `wmp.dll`: Bars and Waves, Spikes, Particle,
//! Plenoptic, Ambience and Battery.

pub mod ambience;
pub mod bars;
pub mod battery;
pub mod dib;
pub(crate) mod fblur;
pub(crate) mod hires;
pub mod particle;
pub mod plenoptic;
pub mod spikes;

pub use ambience::Ambience;
pub use bars::Bars;
pub use battery::Battery;
pub use particle::Particle;
pub use plenoptic::Plenoptic;
pub use spikes::Spikes;
