//! How the engine's own components are written in files.

use std::fmt;

use glam::{DQuat, DVec3, EulerRot, Quat, Vec2, Vec3, Vec4};
use l2_render::{ColorSpace, Decal, MeshData};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use super::{
    LoadContext, Name, SaveContext, SceneComponent, component::ComponentType, format::parse_part,
};
use crate::{
    BoxError, Light, MeshRenderer, ModelRenderer, SoundSource, Transform, ViewModel,
    animation::{AnimationEvents, Animator, BoneAttachment, FootPlacement},
    character::CharacterController,
    effects::{DecalRenderer, LiquidEmitter, ParticleEmitter},
    navigation::Navigator,
    physics::{Collider, Geometry, Joint, RigidBody, Rope, RopeEnd, Shape, Velocity},
    ragdoll::Ragdoll,
};

pub(super) fn component_types() -> Vec<ComponentType> {
    // Files are saved in this order.
    vec![
        ComponentType::new::<Name>("name"),
        ComponentType::new::<Transform>("transform"),
        ComponentType::new::<BoneAttachment>("bone"),
        ComponentType::new::<MeshRenderer>("mesh"),
        ComponentType::new::<ModelRenderer>("model"),
        ComponentType::new::<Animator>("animation"),
        ComponentType::new::<AnimationEvents>("animation_events"),
        ComponentType::new::<FootPlacement>("foot_placement"),
        ComponentType::new::<Ragdoll>("ragdoll"),
        ComponentType::new::<CharacterController>("character"),
        ComponentType::new::<Navigator>("navigator"),
        ComponentType::new::<ViewModel>("view_model"),
        ComponentType::new::<Light>("light"),
        ComponentType::new::<DecalRenderer>("decal"),
        ComponentType::new::<ParticleEmitter>("particles"),
        ComponentType::new::<LiquidEmitter>("liquid"),
        ComponentType::new::<Collider>("collider"),
        ComponentType::new::<RigidBody>("rigid_body"),
        ComponentType::new::<Velocity>("velocity"),
        ComponentType::new::<Joint>("joint"),
        ComponentType::new::<Rope>("rope"),
        ComponentType::new::<SoundSource>("sound_source"),
    ]
}

/// A simple shape to [draw](MeshRenderer).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum MeshShape {
    /// See [`MeshData::cube`].
    Cube { size: f32 },
    /// See [`MeshData::plane`].
    Plane { size: Vec2 },
    /// See [`MeshData::sphere`].
    Sphere { radius: f32 },
}

impl MeshShape {
    pub(crate) fn build(&self) -> MeshData {
        match *self {
            Self::Cube { size } => MeshData::cube(size),
            Self::Plane { size } => MeshData::plane(size),
            Self::Sphere { radius } => MeshData::sphere(radius),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "Transform", default, deny_unknown_fields)]
pub struct TransformData {
    translation: Vec3,
    /// In degrees around each axis, first Z, then X, then Y.
    #[serde(skip_serializing_if = "is_zero")]
    rotation: Vec3,
    /// One number if it is the same in every direction.
    #[serde(with = "scale", skip_serializing_if = "is_one")]
    scale: Vec3,
}

fn is_zero(v: &Vec3) -> bool {
    *v == Vec3::ZERO
}

fn is_one(v: &Vec3) -> bool {
    *v == Vec3::ONE
}

impl Default for TransformData {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
        }
    }
}

impl SceneComponent for Transform {
    type Data = TransformData;

    fn load(data: TransformData, _: &mut LoadContext) -> Result<Self, BoxError> {
        Ok(data.into())
    }

    fn save(&self, _: &SaveContext) -> Option<TransformData> {
        Some(TransformData::new(self))
    }
}

impl From<TransformData> for Transform {
    fn from(data: TransformData) -> Self {
        Self {
            translation: data.translation,
            rotation: from_degrees(data.rotation),
            scale: data.scale,
        }
    }
}

impl From<Transform> for TransformData {
    fn from(transform: Transform) -> Self {
        Self::new(&transform)
    }
}

impl TransformData {
    pub(crate) fn read(text: &str) -> Option<Self> {
        parse_part(text, text).ok()
    }

    /// All of it as text, even what is as usual.
    pub(crate) fn complete(&self) -> String {
        let [t, r, s] = [self.translation, self.rotation, self.scale].map(vector_text);
        format!("(translation: {t}, rotation: {r}, scale: {s})")
    }

    pub(super) fn new(transform: &Transform) -> Self {
        Self {
            translation: transform.translation,
            rotation: to_degrees(transform.rotation),
            scale: transform.scale,
        }
    }
}

/// As short as possible, and exact to a tenth of a millimeter.
pub(crate) fn number_text(value: f32) -> String {
    let rounded = (f64::from(value) * 1e4).round() / 1e4 + 0.0;
    format!("{rounded}")
}

pub(crate) fn vector_text(v: Vec3) -> String {
    let [x, y, z] = v.to_array().map(number_text);
    format!("({x}, {y}, {z})")
}

// Single precision is too coarse for things that are tilted by about 90 degrees.

fn from_degrees(degrees: Vec3) -> Quat {
    let DVec3 { x, y, z } = degrees.as_dvec3() * 1_f64.to_radians();
    DQuat::from_euler(EulerRot::YXZ, y, x, z).as_quat()
}

pub(crate) fn to_degrees(rotation: Quat) -> Vec3 {
    let (y, x, z) = rotation.as_dquat().normalize().to_euler(EulerRot::YXZ);
    // Far finer than anyone can see, and shows 30 rather than 30.000002. Adding zero
    // turns -0 into 0.
    let round = |angle: f64| ((angle.to_degrees() * 1e4).round() / 1e4 + 0.0) as f32;
    Vec3::new(round(x), round(y), round(z))
}

mod scale {
    use super::*;

    pub fn serialize<S: Serializer>(scale: &Vec3, serializer: S) -> Result<S::Ok, S::Error> {
        if *scale == Vec3::splat(scale.x) {
            serializer.serialize_f32(scale.x)
        } else {
            scale.serialize(serializer)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec3, D::Error> {
        deserializer.deserialize_any(Visitor)
    }

    struct Visitor;

    impl<'de> de::Visitor<'de> for Visitor {
        type Value = Vec3;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a number or (x, y, z)")
        }

        fn visit_f64<E>(self, scale: f64) -> Result<Vec3, E> {
            Ok(Vec3::splat(scale as f32))
        }

        fn visit_f32<E>(self, scale: f32) -> Result<Vec3, E> {
            Ok(Vec3::splat(scale))
        }

        fn visit_i64<E>(self, scale: i64) -> Result<Vec3, E> {
            Ok(Vec3::splat(scale as f32))
        }

        fn visit_u64<E>(self, scale: u64) -> Result<Vec3, E> {
            Ok(Vec3::splat(scale as f32))
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, parts: A) -> Result<Vec3, A::Error> {
            Vec3::deserialize(de::value::SeqAccessDeserializer::new(parts))
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "Mesh", deny_unknown_fields)]
pub struct MeshRendererData {
    shape: MeshShape,
    /// One of the scene's materials.
    material: String,
}

impl SceneComponent for MeshRenderer {
    type Data = MeshRendererData;

    fn load(data: MeshRendererData, context: &mut LoadContext) -> Result<Self, BoxError> {
        Ok(Self {
            material: context.material(&data.material)?,
            mesh: context.mesh(data.shape),
        })
    }

    fn save(&self, context: &SaveContext) -> Option<MeshRendererData> {
        Some(MeshRendererData {
            shape: context.mesh_shape(self.mesh)?,
            material: context.material_name(self.material)?,
        })
    }
}

impl SceneComponent for ModelRenderer {
    type Data = String;

    fn load(path: String, context: &mut LoadContext) -> Result<Self, BoxError> {
        Ok(Self(context.model(&path)?))
    }

    fn save(&self, context: &SaveContext) -> Option<String> {
        context.model_path(&self.0)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "Decal", default, deny_unknown_fields)]
pub struct DecalData {
    texture: Option<String>,
    color: Vec4,
    roughness: f32,
}

impl Default for DecalData {
    fn default() -> Self {
        let Decal {
            color, roughness, ..
        } = Decal::default();
        Self {
            texture: None,
            color,
            roughness,
        }
    }
}

impl SceneComponent for DecalRenderer {
    type Data = DecalData;

    fn load(data: DecalData, context: &mut LoadContext) -> Result<Self, BoxError> {
        let texture = data.texture;
        let texture = texture.map(|path| context.texture(&path, ColorSpace::Srgb));
        Ok(Self(Decal {
            texture: texture.transpose()?,
            color: data.color,
            roughness: data.roughness,
        }))
    }

    fn save(&self, context: &SaveContext) -> Option<DecalData> {
        let Decal {
            texture,
            color,
            roughness,
        } = self.0;
        let texture = match texture {
            Some(texture) => Some(context.texture_path(texture)?),
            None => None,
        };
        Some(DecalData {
            texture,
            color,
            roughness,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "Animation", deny_unknown_fields)]
pub struct AnimatorData {
    /// Nothing if empty.
    clip: String,
    #[serde(default = "one")]
    speed: f32,
    #[serde(default = "yes")]
    looping: bool,
    #[serde(default)]
    time: f32,
}

impl SceneComponent for Animator {
    type Data = AnimatorData;

    fn load(data: AnimatorData, _: &mut LoadContext) -> Result<Self, BoxError> {
        let mut animator = Self::default();
        animator.speed = data.speed;
        if data.clip.is_empty() {
            return Ok(animator);
        }
        if data.looping {
            animator.play(data.clip, 0.0);
        } else {
            animator.play_once(data.clip, 0.0);
        }
        animator.set_time(data.time);
        Ok(animator)
    }

    fn save(&self, _: &SaveContext) -> Option<AnimatorData> {
        Some(AnimatorData {
            clip: self.clip().to_owned(),
            speed: self.speed,
            looping: self.looping(),
            // A mixture of clips begins again when the game asks for it.
            time: if self.is_blend() { 0.0 } else { self.time() },
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "Collider", default, deny_unknown_fields)]
pub struct ColliderData {
    shape: ShapeData,
    offset: Vec3,
    friction: f32,
    bounciness: f32,
    density: f32,
    sensor: bool,
    see_through: bool,
    absorption: f32,
}

/// Like [`Shape`], with paths to models.
#[derive(Serialize, Deserialize)]
#[serde(rename = "Shape", deny_unknown_fields)]
enum ShapeData {
    Sphere { radius: f32 },
    Cuboid { size: Vec3 },
    Capsule { radius: f32, height: f32 },
    ConvexHull(String),
    Mesh(String),
    HalfSpace,
}

impl Default for ColliderData {
    /// The outline of a cube with a size of 1.
    fn default() -> Self {
        let Collider {
            shape: _,
            offset,
            friction,
            bounciness,
            density,
            sensor,
            see_through,
            absorption,
        } = Collider::cuboid(Vec3::ONE);
        Self {
            shape: ShapeData::Cuboid { size: Vec3::ONE },
            offset,
            friction,
            bounciness,
            density,
            sensor,
            see_through,
            absorption,
        }
    }
}

impl SceneComponent for Collider {
    type Data = ColliderData;

    fn load(data: ColliderData, context: &mut LoadContext) -> Result<Self, BoxError> {
        let shape = match data.shape {
            ShapeData::Sphere { radius } => Shape::Sphere { radius },
            ShapeData::Cuboid { size } => Shape::Cuboid { size },
            ShapeData::Capsule { radius, height } => Shape::Capsule { radius, height },
            ShapeData::ConvexHull(path) => Shape::ConvexHull(context.geometry(&path)?),
            ShapeData::Mesh(path) => Shape::Mesh(context.geometry(&path)?),
            ShapeData::HalfSpace => Shape::HalfSpace,
        };
        Ok(Self {
            shape,
            offset: data.offset,
            friction: data.friction,
            bounciness: data.bounciness,
            density: data.density,
            sensor: data.sensor,
            see_through: data.see_through,
            absorption: data.absorption,
        })
    }

    fn save(&self, context: &SaveContext) -> Option<ColliderData> {
        let path = |geometry: &Geometry| context.geometry_path(geometry);
        let shape = match &self.shape {
            Shape::Sphere { radius } => ShapeData::Sphere { radius: *radius },
            Shape::Cuboid { size } => ShapeData::Cuboid { size: *size },
            Shape::Capsule { radius, height } => ShapeData::Capsule {
                radius: *radius,
                height: *height,
            },
            Shape::ConvexHull(geometry) => ShapeData::ConvexHull(path(geometry)?),
            Shape::Mesh(geometry) => ShapeData::Mesh(path(geometry)?),
            Shape::HalfSpace => ShapeData::HalfSpace,
        };
        Some(ColliderData {
            shape,
            offset: self.offset,
            friction: self.friction,
            bounciness: self.bounciness,
            density: self.density,
            sensor: self.sensor,
            see_through: self.see_through,
            absorption: self.absorption,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "Rope", default, deny_unknown_fields)]
pub struct RopeData {
    at: Vec3,
    to: RopeEnd,
    #[serde(skip_serializing_if = "Option::is_none")]
    length: Option<f32>,
    radius: f32,
    density: f32,
    strength: f32,
    /// One of the scene's materials.
    #[serde(skip_serializing_if = "Option::is_none")]
    material: Option<String>,
}

impl Default for RopeData {
    fn default() -> Self {
        let Rope {
            at,
            to,
            length,
            radius,
            density,
            strength,
            material: _,
        } = Rope::new(RopeEnd::Loose);
        Self {
            at,
            to,
            length,
            radius,
            density,
            strength,
            material: None,
        }
    }
}

impl SceneComponent for Rope {
    type Data = RopeData;

    fn load(data: RopeData, context: &mut LoadContext) -> Result<Self, BoxError> {
        let material = data.material.map(|name| context.material(&name));
        Ok(Self {
            at: data.at,
            to: data.to,
            length: data.length,
            radius: data.radius,
            density: data.density,
            strength: data.strength,
            material: material.transpose()?,
        })
    }

    fn save(&self, context: &SaveContext) -> Option<RopeData> {
        let material = match self.material {
            Some(material) => Some(context.material_name(material)?),
            None => None,
        };
        Some(RopeData {
            at: self.at,
            to: self.to.clone(),
            length: self.length,
            radius: self.radius,
            density: self.density,
            strength: self.strength,
            material,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename = "SoundSource", deny_unknown_fields)]
pub struct SoundSourceData {
    sound: String,
    #[serde(default = "one")]
    volume: f32,
    #[serde(default = "one")]
    speed: f32,
    #[serde(default = "yes")]
    looping: bool,
    // The usual values if left out.
    #[serde(default)]
    radius: Option<f32>,
    #[serde(default)]
    range: Option<f32>,
}

fn one() -> f32 {
    1.0
}

fn yes() -> bool {
    true
}

impl SceneComponent for SoundSource {
    type Data = SoundSourceData;

    fn load(data: SoundSourceData, context: &mut LoadContext) -> Result<Self, BoxError> {
        let usual = Self::new(context.sound(&data.sound)?);
        Ok(Self {
            volume: data.volume,
            speed: data.speed,
            looping: data.looping,
            radius: data.radius.unwrap_or(usual.radius),
            range: data.range.unwrap_or(usual.range),
            ..usual
        })
    }

    fn save(&self, context: &SaveContext) -> Option<SoundSourceData> {
        Some(SoundSourceData {
            sound: context.sound_path(&self.sound)?,
            volume: self.volume,
            speed: self.speed,
            looping: self.looping,
            radius: Some(self.radius),
            range: Some(self.range),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotations_survive_being_written_in_degrees() {
        assert_eq!(
            to_degrees(from_degrees(Vec3::new(30.0, -45.0, 10.0))),
            Vec3::new(30.0, -45.0, 10.0)
        );
        // Looking straight up or down is where these angles are ambiguous.
        for x in [-90.0, -89.99, -30.0, 0.0, 90.0, 90.01] {
            for y in [-170.0, 0.0, 45.0, 90.0] {
                for z in [-90.0, 0.0, 20.0, 180.0] {
                    let rotation = from_degrees(Vec3::new(x, y, z));
                    let restored = from_degrees(to_degrees(rotation));
                    // Opposite signs mean the same rotation.
                    let sine = (rotation.inverse() * restored).xyz().length();
                    assert!(sine < 1e-5, "{x} {y} {z}: {sine}");
                }
            }
        }
    }
}
