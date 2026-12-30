use std::ops::Mul;

use glam::{Affine3A, Mat4, Quat, Vec3};
use l2_ecs::{Component, Entity, World};
use l2_render::{MaterialHandle, MeshHandle, PointLight, Scene};
use serde::{Deserialize, Serialize};

use crate::{
    Model,
    animation::{drawn_bone, drawn_bones},
    hierarchy::{Parent, combine, local_transform},
};

/// An entity's position, orientation and size in the world, or relative to its
/// [`Parent`] if it has one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Component for Transform {}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    pub fn from_translation(translation: Vec3) -> Self {
        Self {
            translation,
            ..Default::default()
        }
    }

    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// The opposite of multiplying: finds the transform that a child of `parent` needs
    /// to be at `self`. Where the parent has no size, the result is zero.
    pub fn relative_to(&self, parent: &Self) -> Self {
        let turn_back = parent.rotation.inverse();
        let divide = |a: Vec3| {
            let quotient = a / parent.scale;
            Vec3::select(parent.scale.cmpeq(Vec3::ZERO), Vec3::ZERO, quotient)
        };
        Self {
            translation: divide(turn_back * (self.translation - parent.translation)),
            rotation: turn_back * self.rotation,
            scale: divide(self.scale),
        }
    }

    /// Blends from `self` (at 0) to `other` (at 1).
    pub fn interpolate(&self, other: &Self, amount: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, amount),
            rotation: self.rotation.slerp(other.rotation, amount),
            scale: self.scale.lerp(other.scale, amount),
        }
    }
}

/// `parent * child` is the place of something whose transform is relative to `parent`.
///
/// Things are never skewed: if the parent is stretched, a child that is turned is
/// stretched along its own axes.
impl Mul for Transform {
    type Output = Self;

    fn mul(self, child: Self) -> Self {
        Self {
            translation: self.translation + self.rotation * (self.scale * child.translation),
            rotation: self.rotation * child.rotation,
            scale: self.scale * child.scale,
        }
    }
}

/// The entity's [`Transform`] before the latest fixed update.
///
/// Add this to entities that move in `fixed_update`. The engine keeps it up to
/// date and draws the entity between the two transforms, which hides the fixed
/// rate. To teleport an entity without a visible slide, set both.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PreviousTransform(pub Transform);

impl Component for PreviousTransform {}

/// Draws a mesh at the entity's [`Transform`].
#[derive(Clone, Copy, Debug)]
pub struct MeshRenderer {
    pub mesh: MeshHandle,
    pub material: MaterialHandle,
}

impl Component for MeshRenderer {}

/// Draws a whole model at the entity's [`Transform`]. Entities can share one.
///
/// To play the model's animations, add an [`Animator`](crate::animation::Animator).
#[derive(Clone, Debug)]
pub struct ModelRenderer(pub Model);

impl Component for ModelRenderer {}

/// Shines from the entity's [`Transform`]. The scale has no effect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Light(pub PointLight);

impl Component for Light {}

/// Runs before every fixed update.
pub(crate) fn store_previous_transforms(world: &World) {
    let mut query = world.query::<(&mut PreviousTransform, &Transform)>();
    for (previous, current) in query.iter() {
        previous.0 = *current;
    }
}

/// Adds every entity with a [`MeshRenderer`], [`ModelRenderer`] or [`Light`] to
/// the scene.
pub(crate) fn draw_entities(world: &World, alpha: f32, scene: &mut Scene) {
    let bones = drawn_bones(world, alpha);
    // The place between the latest two fixed updates.
    let drawn = |entity, transform: &Transform, previous: Option<&PreviousTransform>, parent| {
        let parent: Option<&Parent> = parent;
        if parent.is_some() {
            return combine(world, entity, &|entity| {
                let transform = local_transform(world, entity);
                let transform = match world.get::<PreviousTransform>(entity) {
                    Some(previous) => previous.0.interpolate(&transform, alpha),
                    None => transform,
                };
                match drawn_bone(world, &bones, entity) {
                    Some(bone) => bone * transform,
                    None => transform,
                }
            });
        }
        Some(match previous {
            Some(previous) => previous.0.interpolate(transform, alpha),
            None => *transform,
        })
    };
    type Place<'a> = (
        Entity,
        &'a Transform,
        Option<&'a PreviousTransform>,
        Option<&'a Parent>,
    );

    let mut meshes = world.query::<(&MeshRenderer, Place)>();
    for (renderer, (entity, transform, previous, parent)) in meshes.iter() {
        if let Some(place) = drawn(entity, transform, previous, parent) {
            scene.draw(renderer.mesh, renderer.material, place.matrix());
        }
    }
    let mut models = world.query::<(&ModelRenderer, Place)>();
    for (model, (entity, transform, previous, parent)) in models.iter() {
        if let Some(place) = drawn(entity, transform, previous, parent) {
            let bones = bones.get(&entity);
            draw_model(&model.0, bones.map(Vec::as_slice), place.matrix(), scene);
        }
    }
    let mut lights = world.query::<(&Light, Place)>();
    for (light, (entity, transform, previous, parent)) in lights.iter() {
        if let Some(place) = drawn(entity, transform, previous, parent) {
            scene.add_light(light.0, place.translation);
        }
    }
}

/// Without `bones`, nothing in the model moves.
fn draw_model(model: &Model, bones: Option<&[Affine3A]>, place: Mat4, scene: &mut Scene) {
    let model = model.contents();
    // The model may have been replaced since the bones were moved.
    let bones = bones.filter(|bones| bones.len() == model.rest.len());
    let skins = model.rig.skins.iter();
    let skins = skins.map(|skin| scene.add_skin(&skin.matrices(bones.unwrap_or(&model.rest))));
    let skins: Vec<_> = skins.collect();
    for part in model.parts.iter() {
        let (mesh, material) = (part.mesh, part.material);
        match (part.skin, bones) {
            (Some(skin), _) => scene.draw_skinned(mesh, material, place, skins[skin]),
            (None, Some(bones)) => scene.draw(mesh, material, place * bones[part.bone]),
            (None, None) => scene.draw(mesh, material, place * part.transform),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lights_shine_from_where_their_entity_is_drawn() {
        let mut world = World::new();
        world.spawn((
            Light::default(),
            Transform {
                translation: Vec3::X * 2.0,
                scale: Vec3::splat(0.1),
                ..Default::default()
            },
            PreviousTransform::default(),
        ));
        let mut scene = Scene::default();
        draw_entities(&world, 0.25, &mut scene);
        assert_eq!(scene.lights.len(), 1);
        assert_eq!(scene.lights[0].position, Vec3::X * 0.5);
    }

    #[test]
    fn children_are_drawn_where_their_parent_is_drawn() {
        let mut world = World::new();
        let car = world.spawn((
            Transform::from_translation(Vec3::X * 2.0),
            PreviousTransform::default(),
        ));
        let lamp = Transform::from_translation(Vec3::Y);
        let lamp = world.spawn((Light::default(), lamp, Parent(car)));
        // Without the parent, its transform means nothing.
        let lost = world.spawn(());
        world.spawn((Light::default(), Transform::default(), Parent(lost)));
        world.despawn(lost).unwrap();

        let mut scene = Scene::default();
        draw_entities(&world, 0.25, &mut scene);
        assert_eq!(scene.lights.len(), 1);
        assert_eq!(scene.lights[0].position, Vec3::new(0.5, 1.0, 0.0));

        let moved = PreviousTransform(Transform::from_translation(Vec3::Y * 3.0));
        world.insert(lamp, moved).unwrap();
        scene.lights.clear();
        draw_entities(&world, 0.5, &mut scene);
        assert_eq!(scene.lights[0].position, Vec3::new(1.0, 2.0, 0.0));
    }

    #[test]
    fn previous_transform_trails_by_one_step() {
        let mut world = World::new();
        let entity = world.spawn((Transform::default(), PreviousTransform::default()));
        for step in 1..=3 {
            store_previous_transforms(&world);
            world.get_mut::<Transform>(entity).unwrap().translation.x = step as f32;
        }
        let previous = world.get::<PreviousTransform>(entity).unwrap().0;
        let current = *world.get::<Transform>(entity).unwrap();
        assert_eq!(previous.translation.x, 2.0);
        assert_eq!(previous.interpolate(&current, 0.25).translation.x, 2.25);
    }
}
