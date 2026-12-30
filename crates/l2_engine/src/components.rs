use glam::{Mat4, Quat, Vec3};
use l2_ecs::{Component, World};
use l2_render::{MaterialHandle, MeshHandle, PointLight, Scene};
use serde::{Deserialize, Serialize};

use crate::Model;

/// An entity's position, orientation and size in the world.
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

    /// Blends from `self` (at 0) to `other` (at 1).
    pub fn interpolate(&self, other: &Self, amount: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, amount),
            rotation: self.rotation.slerp(other.rotation, amount),
            scale: self.scale.lerp(other.scale, amount),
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
    let matrix = |transform: &Transform, previous: Option<&PreviousTransform>| match previous {
        Some(previous) => previous.0.interpolate(transform, alpha).matrix(),
        None => transform.matrix(),
    };

    let mut meshes = world.query::<(&MeshRenderer, &Transform, Option<&PreviousTransform>)>();
    for (renderer, transform, previous) in meshes.iter() {
        let matrix = matrix(transform, previous);
        scene.draw(renderer.mesh, renderer.material, matrix);
    }
    let mut models = world.query::<(&ModelRenderer, &Transform, Option<&PreviousTransform>)>();
    for (model, transform, previous) in models.iter() {
        let matrix = matrix(transform, previous);
        for part in model.0.parts().iter() {
            scene.draw(part.mesh, part.material, matrix * part.transform);
        }
    }
    let mut lights = world.query::<(&Light, &Transform, Option<&PreviousTransform>)>();
    for (light, transform, previous) in lights.iter() {
        let position = matrix(transform, previous).w_axis.truncate();
        scene.add_light(light.0, position);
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
