//! Loads files into data that can be uploaded to an
//! [`l2_render::Renderer`]. Nothing here needs a GPU.

mod error;
mod model;
mod texture;

pub use error::{LoadError, LoadErrorKind};
pub use model::{ModelData, ModelPartData, load_model};
pub use texture::load_texture;
