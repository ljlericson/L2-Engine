use glam::{Vec3, Vec4};

use crate::TextureHandle;

/// How a surface looks. `T` identifies textures: a handle once uploaded, or for
/// example an index while a model is still being loaded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material<T = TextureHandle> {
    /// Linear color and alpha, multiplied with the texture.
    pub base_color: Vec4,
    pub texture: Option<T>,
    /// Leaves holes where alpha is below this value. With `None`, alpha has no
    /// effect.
    pub alpha_cutoff: Option<f32>,
    /// Also draw back faces, for thin surfaces such as leaves and cloth.
    pub double_sided: bool,
}

impl<T> Default for Material<T> {
    fn default() -> Self {
        Self {
            base_color: Vec4::ONE,
            texture: None,
            alpha_cutoff: None,
            double_sided: false,
        }
    }
}

impl<T> Material<T> {
    pub fn colored(color: Vec3) -> Self {
        Self {
            base_color: color.extend(1.0),
            ..Default::default()
        }
    }

    pub fn textured(texture: T) -> Self {
        Self {
            texture: Some(texture),
            ..Default::default()
        }
    }

    pub fn map_texture<U>(self, map: impl FnOnce(T) -> U) -> Material<U> {
        Material {
            base_color: self.base_color,
            texture: self.texture.map(map),
            alpha_cutoff: self.alpha_cutoff,
            double_sided: self.double_sided,
        }
    }
}
