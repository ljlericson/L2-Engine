//! Rendering for L2-Engine.
//!
//! This crate knows nothing about windows or the main loop: [`Renderer`] draws a
//! [`Scene`] into any texture view. [`WindowSurface`] is the thin layer that
//! supplies such a view from a window.
//!
//! Conventions: right-handed world space, +Y up, -Z forward, counter-clockwise
//! front faces, linear (not sRGB) colors, and texture coordinates that start at
//! the top left of the image.

mod ambient_occlusion;
mod camera;
mod canvas;
mod clouds;
mod environment;
mod frame;
mod gpu;
mod gpu_util;
mod lights;
mod material;
mod mesh;
mod pipelines;
mod post;
mod renderer;
mod scene;
mod shadows;
mod skinning;
mod surface;
mod texture;

pub use camera::Camera;
pub use canvas::{Canvas, CanvasVertex, Paint, Rect};
pub use gpu::{GpuContext, GpuError};
pub use material::Material;
pub use mesh::{Bounds, MeshData, Vertex, VertexSkin};
pub use renderer::{MaterialHandle, MeshHandle, Renderer, TextureHandle};
pub use scene::{
    Atmosphere, Clouds, LightInstance, MeshInstance, PointLight, Scene, SkinInstance, Sky, Sun,
    ToneMapping,
};
pub use surface::{Acquired, WindowSurface};
pub use texture::{ColorSpace, Sampling, TextureData, Wrap};
pub use wgpu;
