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
//! Sound needs time to travel, which also makes whatever approaches sound higher, and
//! lower once it has passed. A [`Room`] adds echoes and reverberation.
//!
//! The mixer runs on a thread of the sound device, which must never wait. The game
//! therefore only sends it messages. Everything in here is meant for headphones or
//! two speakers.

mod audio;
mod decode;
mod device;
mod fade;
mod mixer;
mod reverb;
mod sound;
mod spatial;
mod stream;
mod travel;

pub use audio::{Audio, Playback, Voice};
pub use decode::DecodeError;
pub use mixer::Group;
pub use reverb::{Echo, Room};
pub use sound::{Music, Sound};
pub use spatial::Place;

/// The left and the right sample at one point in time.
pub(crate) type Frame = [f32; 2];
