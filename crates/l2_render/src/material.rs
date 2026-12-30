use glam::{Vec3, Vec4};

use crate::TextureHandle;

/// How a surface looks, described by physical properties so that it is right
/// under any lighting. This is the metallic-roughness model of glTF.
///
/// `T` identifies textures: a handle once uploaded, or for example an index
/// while a model is still being loaded. Each texture is multiplied with the
/// matching value. Only the base color and emissive textures hold colors; the
/// others need [`ColorSpace::Linear`](crate::ColorSpace::Linear).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material<T = TextureHandle> {
    /// Linear color and alpha.
    pub base_color: Vec4,
    pub base_color_texture: Option<T>,
    /// 1 for bare metal and 0 for everything else.
    pub metallic: f32,
    /// From 0 for a mirror to 1 for a matte surface.
    pub roughness: f32,
    /// Roughness in the green channel and metallic in the blue one.
    pub metallic_roughness_texture: Option<T>,
    /// Adds small bumps. X (red) points right and Y (green) up in the image.
    pub normal_texture: Option<T>,
    pub normal_strength: f32,
    /// Darkens crevices that are too small for the renderer to find, in red.
    pub occlusion_texture: Option<T>,
    pub occlusion_strength: f32,
    /// Light that the surface gives off by itself. It does not light up
    /// other objects.
    pub emissive: Vec3,
    pub emissive_texture: Option<T>,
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
            base_color_texture: None,
            metallic: 0.0,
            roughness: 0.6,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_strength: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            emissive: Vec3::ZERO,
            emissive_texture: None,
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
            base_color_texture: Some(texture),
            ..Default::default()
        }
    }

    pub fn map_textures<U>(self, mut map: impl FnMut(T) -> U) -> Material<U> {
        Material {
            base_color: self.base_color,
            base_color_texture: self.base_color_texture.map(&mut map),
            metallic: self.metallic,
            roughness: self.roughness,
            metallic_roughness_texture: self.metallic_roughness_texture.map(&mut map),
            normal_texture: self.normal_texture.map(&mut map),
            normal_strength: self.normal_strength,
            occlusion_texture: self.occlusion_texture.map(&mut map),
            occlusion_strength: self.occlusion_strength,
            emissive: self.emissive,
            emissive_texture: self.emissive_texture.map(&mut map),
            alpha_cutoff: self.alpha_cutoff,
            double_sided: self.double_sided,
        }
    }
}
