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
mod details;
mod draws;
mod encoding;
mod environment;
mod frame;
mod gpu;
mod gpu_util;
mod lights;
mod liquid;
mod liquid_surface;
mod material;
mod materials;
mod mesh;
mod mesh_buffers;
mod particles;
mod pipelines;
mod post;
mod quality;
mod random;
mod renderer;
mod scene;
mod shadows;
mod simplify;
mod skinning;
mod solids;
mod surface;
mod texture;
mod timer;
mod transparency;
mod visibility;

pub use camera::Camera;
pub use canvas::{Canvas, CanvasVertex, Paint, Rect};
pub use details::{Decal, DecalInstance};
pub use gpu::{GpuContext, GpuError};
pub use liquid::{Liquid, LiquidBurst};
pub use material::Material;
pub use mesh::{Bounds, MeshData, Vertex, VertexSkin};
pub use particles::{ParticleBurst, ParticleLook};
pub use quality::Quality;
pub use renderer::{FrameStats, MaterialHandle, MeshHandle, Renderer, TextureHandle};
pub use scene::{
    Atmosphere, Clouds, Fog, LightInstance, MeshInstance, PointLight, Scene, SkinInstance, Sky,
    Sun, ToneMapping,
};
pub use simplify::MeshVersions;
pub use solids::{Solid, SolidShape};
pub use surface::{Acquired, WindowSurface};
pub use texture::{ColorSpace, Sampling, TextureData, Wrap};
pub use wgpu;
