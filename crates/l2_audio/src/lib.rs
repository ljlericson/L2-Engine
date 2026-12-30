//! Sound effects with a place in the world, and music.
//!
//! ```no_run
//! # use l2_audio::{Audio, Music, Sound};
//! # use glam::Vec3;
//! let mut audio = Audio::new();
//! let music = Music::decode(std::fs::read("theme.ogg")?)?;
//! let bang = Sound::decode(std::fs::read("bang.wav")?)?;
//! audio.play_music(&music, 2.0);
//! audio.play_at(&bang, Vec3::new(3.0, 0.0, -10.0));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The mixer runs on a thread of the sound device, which must never wait. The game
//! therefore only sends it messages. Everything in here is meant for headphones or
//! two speakers.

mod audio;
mod decode;
mod device;
mod fade;
mod mixer;
mod sound;
mod spatial;
mod stream;

pub use audio::{Audio, Playback, Voice};
pub use decode::DecodeError;
pub use mixer::Group;
pub use sound::{Music, Sound};
pub use spatial::Place;

/// The left and the right sample at one point in time.
pub(crate) type Frame = [f32; 2];
