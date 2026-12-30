use std::{convert::Infallible, fmt};

use glam::{Vec3, Vec4};
use serde::{Deserialize, Deserializer, Serialize, de};

use crate::{ColorSpace, TextureHandle};

/// How a surface looks, described by physical properties so that it is right
/// under any lighting. This is the metallic-roughness model of glTF.
///
/// `T` identifies textures: a handle once uploaded, or for example an index
/// while a model is still being loaded. Each texture is multiplied with the
/// matching value. Only the base color and emissive textures hold colors; the
/// others need [`ColorSpace::Linear`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Material<T = TextureHandle> {
    /// Linear color and alpha. In files, alpha can be left out. Light that goes
    /// [through](Self::transmission) the surface takes on this color.
    #[serde(deserialize_with = "color_with_optional_alpha")]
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
    /// effect, except for [`blend`](Self::blend).
    pub alpha_cutoff: Option<f32>,
    /// Lets what is behind the surface shine through where alpha is below 1, as if the
    /// surface was not there. This is for things that thin out, such as gauze and labels
    /// with soft edges. Glass is still there when it is perfectly clear, and needs
    /// [`transmission`](Self::transmission) instead.
    pub blend: bool,
    /// How much of the light that is not reflected goes through, from 0 to 1 for glass and
    /// water. If the surface is rough, things behind it are blurred, more so the further
    /// they are away from it. Metal lets nothing through.
    pub transmission: f32,
    /// How much light slows down inside. It is bent more, and reflected more, if this is
    /// further from 1. Glass and most other things have about 1.5, water has 1.33 and
    /// diamond 2.4.
    pub refractive_index: f32,
    /// How far light travels inside before it comes out again, in the units of the mesh.
    /// With 0, the surface is a thin sheet, such as a window pane or a soap bubble, and
    /// nothing behind it appears to be shifted.
    pub thickness: f32,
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
            blend: false,
            transmission: 0.0,
            refractive_index: 1.5,
            thickness: 0.0,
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

    /// A thin sheet of glass that turns light into this color. White is clear.
    pub fn glass(color: Vec3) -> Self {
        Self {
            transmission: 1.0,
            roughness: 0.0,
            ..Self::colored(color)
        }
    }

    pub fn map_textures<U>(self, mut map: impl FnMut(T) -> U) -> Material<U> {
        let Ok(material) = self.try_map_textures(|texture, _| Ok::<_, Infallible>(map(texture)));
        material
    }

    /// Like [`map_textures`](Self::map_textures), but stops at the first error. Also
    /// passes the color space that each texture needs.
    pub fn try_map_textures<U, E>(
        self,
        mut map: impl FnMut(T, ColorSpace) -> Result<U, E>,
    ) -> Result<Material<U>, E> {
        let mut map = |texture: Option<T>, color_space| {
            let mapped = texture.map(|texture| map(texture, color_space));
            mapped.transpose()
        };
        Ok(Material {
            base_color: self.base_color,
            base_color_texture: map(self.base_color_texture, ColorSpace::Srgb)?,
            metallic: self.metallic,
            roughness: self.roughness,
            metallic_roughness_texture: map(self.metallic_roughness_texture, ColorSpace::Linear)?,
            normal_texture: map(self.normal_texture, ColorSpace::Linear)?,
            normal_strength: self.normal_strength,
            occlusion_texture: map(self.occlusion_texture, ColorSpace::Linear)?,
            occlusion_strength: self.occlusion_strength,
            emissive: self.emissive,
            emissive_texture: map(self.emissive_texture, ColorSpace::Srgb)?,
            alpha_cutoff: self.alpha_cutoff,
            blend: self.blend,
            transmission: self.transmission,
            refractive_index: self.refractive_index,
            thickness: self.thickness,
            double_sided: self.double_sided,
        })
    }
}

fn color_with_optional_alpha<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec4, D::Error> {
    struct Visitor;

    impl<'de> de::Visitor<'de> for Visitor {
        type Value = Vec4;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a color with three or four components")
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut parts: A) -> Result<Vec4, A::Error> {
            let mut color = Vec4::ONE;
            for i in 0..4 {
                match parts.next_element()? {
                    Some(value) => color[i] = value,
                    None if i == 3 => {}
                    None => return Err(de::Error::invalid_length(i, &self)),
                }
            }
            Ok(color)
        }
    }

    deserializer.deserialize_tuple(4, Visitor)
}
