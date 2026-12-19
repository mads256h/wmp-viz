//! The visualizations built into `wmp.dll`: Bars and Waves, Spikes, Particle,
//! Plenoptic, Ambience and Battery.

pub mod bars;
pub mod dib;
pub mod particle;
pub mod spikes;

pub use bars::Bars;
pub use particle::Particle;
pub use spikes::Spikes;
