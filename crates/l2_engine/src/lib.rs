//! L2-Engine's main loop: window, input, timing, [`physics`], [parents and
//! children](hierarchy), [characters that walk](character), are [animated](animation) and
//! can [fall](ragdoll), their [way through the world](navigation) and their [senses],
//! how the surroundings change [what the player hears](Acoustics), [smoke, sparks and liquids](effects), [scene files](scene), a
//! [`profiler`], the [`Game`] trait, and the components the engine itself understands.

mod acoustics;
pub mod animation;
mod app;
pub mod character;
mod components;
pub mod effects;
mod gui;
pub mod hierarchy;
mod input;
mod library;
mod model;
pub mod navigation;
pub mod physics;
pub mod profiler;
pub mod ragdoll;
mod resolution;
pub mod scene;
pub mod senses;
mod shared;
mod sound;
#[cfg(test)]
mod test_util;
mod time;
mod ui_input;
mod watcher;

pub use acoustics::Acoustics;
pub use app::{BoxError, Engine, EngineError, Game, WindowConfig, run};
pub use components::{Light, MeshRenderer, ModelRenderer, PreviousTransform, Transform, ViewModel};
pub use egui;
pub use glam as math;
pub use input::{Input, KeyCode, MouseButton};
pub use l2_assets as assets;
pub use l2_audio as audio;
pub use l2_ecs as ecs;
pub use l2_render as render;
pub use l2_ui as ui;
pub use model::{Model, ModelPart};
pub use resolution::AutoResolution;
pub use sound::SoundSource;
pub use time::Time;
