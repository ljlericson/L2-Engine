//! L2-Engine's main loop: window, input, timing, the [`Game`] trait, and the
//! components the engine itself understands.

mod app;
mod components;
mod input;
mod model;
mod time;

pub use app::{BoxError, Engine, EngineError, Game, WindowConfig, run};
pub use components::{MeshRenderer, ModelRenderer, PreviousTransform, Transform};
pub use glam as math;
pub use input::{Input, KeyCode, MouseButton};
pub use l2_assets as assets;
pub use l2_ecs as ecs;
pub use l2_render as render;
pub use model::{Model, ModelPart};
pub use time::Time;
