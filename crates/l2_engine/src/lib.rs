//! L2-Engine's main loop: window, input with [`controls`] that players can change, timing,
//! [`settings`] that last, [`physics`], [parents and
//! children](hierarchy), [characters that walk](character), are [animated](animation) and
//! can [fall](ragdoll), their [way through the world](navigation) and their [senses],
//! how the surroundings change [what the player hears](Acoustics), [smoke, sparks and
//! liquids](effects), [scene files](scene) with an [`editor`] and saved games, [where a
//! game's files are](files), [loading in the background](Engine::preload), [playing with
//! others](multiplayer), [reports about crashes](crash), a [`profiler`], [new
//! code while the game runs](mod@live), the [`Game`] trait, and the components the engine itself understands.

mod acoustics;
pub mod animation;
mod app;
mod binding;
pub mod character;
mod components;
pub mod controls;
pub mod crash;
pub mod editor;
pub mod effects;
pub mod files;
mod gamepad;
mod gui;
pub mod hierarchy;
mod input;
mod library;
pub mod live;
mod loading;
mod model;
pub mod multiplayer;
pub mod navigation;
pub mod physics;
pub mod profiler;
pub mod ragdoll;
mod resolution;
mod rope_meshes;
pub mod scene;
pub mod senses;
pub mod settings;
mod shared;
mod sound;
#[cfg(test)]
mod test_util;
mod time;
mod ui_input;
mod watcher;

pub use acoustics::Acoustics;
pub use app::{BoxError, Engine, EngineError, Game, WindowConfig, run};
pub use binding::{
    Binding, Direction, GamepadButton, GamepadStyle, InputDevice, Stick, UnknownBinding,
};
pub use components::{
    Hidden, Light, MeshRenderer, ModelRenderer, PreviousTransform, Transform, ViewModel,
};
pub use egui;
pub use gamepad::Gamepads;
pub use glam as math;
pub use input::{Input, KeyCode, MouseButton};
pub use l2_assets as assets;
pub use l2_audio as audio;
pub use l2_ecs as ecs;
pub use l2_render as render;
pub use l2_ui as ui;
pub use loading::Preload;
pub use model::{Model, ModelPart};
pub use resolution::AutoResolution;
pub use sound::SoundSource;
pub use time::Time;
