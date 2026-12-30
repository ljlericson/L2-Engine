//! Rendering for L2-Engine.
//!
//! This crate knows nothing about windows or the main loop: [`Renderer`] draws a
//! [`Scene`] into any texture view. [`WindowSurface`] is the thin layer that
//! supplies such a view from a window.
//!
//! Conventions: right-handed world space, +Y up, -Z forward, counter-clockwise
//! front faces, linear (not sRGB) colors, and texture coordinates that start at
//! the top left of the image.

mod camera;
mod gpu;
mod material;
mod mesh;
mod renderer;
mod scene;
mod surface;
mod texture;

pub use camera::Camera;
pub use gpu::{GpuContext, GpuError};
pub use material::Material;
pub use mesh::{Bounds, MeshData, Vertex};
pub use renderer::{MaterialHandle, MeshHandle, Renderer, TextureHandle};
pub use scene::{DirectionalLight, MeshInstance, Scene};
pub use surface::{Acquired, WindowSurface};
pub use texture::{Sampling, TextureData, Wrap};
pub use wgpu;
