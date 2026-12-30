//! L2-Engine's main loop: window, input, timing, [`physics`], [parents and
//! children](hierarchy), [characters that walk](character), are [animated](animation) and
//! can [fall](ragdoll), [smoke, sparks and liquids](effects), [scene files](scene), the [`Game`] trait, and the components the
//! engine itself understands.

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
pub mod physics;
pub mod ragdoll;
pub mod scene;
mod shared;
mod sound;
#[cfg(test)]
mod test_util;
mod time;
mod ui_input;
mod watcher;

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
pub use sound::SoundSource;
pub use time::Time;
