//! L2-Engine's main loop: window, input, timing and the [`Game`] trait.

mod app;
mod input;
mod time;

pub use app::{Engine, EngineError, Game, WindowConfig, run};
pub use glam as math;
pub use input::{Input, KeyCode, MouseButton};
pub use l2_render as render;
pub use time::Time;
