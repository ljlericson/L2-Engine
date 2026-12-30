//! Skeletons and how they move: the part of animation that is only math.
//!
//! A [`Rig`] is what a model file contains: a [`Skeleton`] made of bones, [`Clip`]s that
//! move them, and [`Skin`]s that tell how the surface follows. Sampling a clip at some
//! time gives a [`Pose`], and poses can be blended.

mod clip;
mod skeleton;

pub use clip::{Clip, Interpolation, KeyValue, Keys, KeysError, Motion, Track};
pub use skeleton::{Bone, BonePose, Pose, Rig, Skeleton, Skin};
