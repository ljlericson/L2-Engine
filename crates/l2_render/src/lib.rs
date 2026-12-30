//! Rendering for L2-Engine.
//!
//! This crate knows nothing about windows or the main loop: [`Renderer`] draws a
//! [`Scene`] into any texture view. [`WindowSurface`] is the thin layer that
//! supplies such a view from a window.
//!
//! Conventions: right-handed world space, +Y up, -Z forward, counter-clockwise
//! front faces, and linear (not sRGB) colors.

mod camera;
mod gpu;
mod mesh;
mod renderer;
mod scene;
mod surface;

pub use camera::Camera;
pub use gpu::{GpuContext, GpuError};
pub use mesh::{MeshData, Vertex};
pub use renderer::{MeshHandle, Renderer};
pub use scene::{DirectionalLight, MeshInstance, Scene};
pub use surface::{Acquired, WindowSurface};
pub use wgpu;
