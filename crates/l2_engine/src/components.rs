use std::{collections::HashMap, ops::Mul};

use glam::{Affine3A, Mat4, Quat, Vec3};
use l2_ecs::{Component, Entity, World};
use l2_render::{Camera, MaterialHandle, MeshHandle, PointLight, Scene};
use serde::{Deserialize, Serialize};

use crate::{
    Model,
    animation::{drawn_bone, drawn_bones},
    effects::DecalRenderer,
    hierarchy::{Parent, combine, lineage, local_transform},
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

/// Makes an entity stay in front of the camera, such as the arms and the weapon in a game
/// that is seen through the eyes of a person. Its [`Transform`] is relative to the camera,
/// which looks along -Z with Y as up. Everything that belongs to it moves along.
///
/// Such things never disappear into a wall, and cast no shadows. Physics ignore where the
/// camera is, so they should not have a [`Collider`](crate::physics::Collider).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewModel;

impl Component for ViewModel {}

/// Keeps an entity and everything that belongs to it from being drawn. Everything else about it
/// goes on. This is for the body of someone through whose eyes the player looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hidden;

impl Component for Hidden {}

/// View models are drawn smaller and nearer by this factor. That looks exactly the same, but
/// there is hardly ever a wall in between.
const VIEW_MODEL_SCALE: f32 = 0.3;

/// Finds where entities are between the latest two fixed updates.
pub(crate) struct Drawn<'a> {
    world: &'a World,
    alpha: f32,
    bones: HashMap<Entity, Vec<Affine3A>>,
    view_models: bool,
    any_hidden: bool,
    /// Where view models are. Until this is known, they are nowhere.
    camera: Option<Transform>,
}

impl<'a> Drawn<'a> {
    /// `alpha` goes from the previous fixed update (0) to the latest one (1).
    pub fn new(world: &'a World, alpha: f32) -> Self {
        Self {
            world,
            alpha,
            bones: drawn_bones(world, alpha),
            view_models: world.query::<&ViewModel>().iter().next().is_some(),
            any_hidden: world.query::<&Hidden>().iter().next().is_some(),
            camera: None,
        }
    }

    pub fn set_camera(&mut self, camera: &Camera) {
        self.camera = Some(Transform {
            translation: camera.position,
            rotation: camera.rotation,
            scale: Vec3::ONE,
        });
    }

    /// Whether the entity is, or belongs to, a [`ViewModel`].
    fn is_near(&self, entity: Entity) -> bool {
        let mut line = lineage(self.world, entity);
        self.view_models && line.any(|entity| self.world.get::<ViewModel>(entity).is_some())
    }

    fn is_hidden(&self, entity: Entity) -> bool {
        let mut line = lineage(self.world, entity);
        self.any_hidden && line.any(|entity| self.world.get::<Hidden>(entity).is_some())
    }

    /// `None` if the entity is not in the world, or not yet.
    pub fn place(&self, entity: Entity) -> Option<Transform> {
        let place = combine(self.world, entity, &|entity| {
            let transform = local_transform(self.world, entity);
            let transform = match self.world.get::<PreviousTransform>(entity) {
                Some(previous) => previous.0.interpolate(&transform, self.alpha),
                None => transform,
            };
            match drawn_bone(self.world, &self.bones, entity) {
                Some(bone) => bone * transform,
                None => transform,
            }
        })?;
        match self.is_near(entity) {
            true => Some(self.camera? * place),
            false => Some(place),
        }
    }

    /// Adds every entity with a [`MeshRenderer`], [`ModelRenderer`], [`Light`] or
    /// [`DecalRenderer`] to the scene. Without a camera, this leaves out the view models,
    /// and with a camera everything else.
    pub fn draw(&self, scene: &mut Scene) {
        if self.camera.is_some() && !self.view_models {
            return;
        }
        let world = self.world;
        type Place<'a> = (
            Entity,
            &'a Transform,
            Option<&'a PreviousTransform>,
            Option<&'a Parent>,
        );
        let find = |(entity, transform, previous, parent): Place| {
            if self.is_near(entity) != self.camera.is_some() {
                return None;
            }
            // Most are independent, and this is much faster.
            if parent.is_none() && self.camera.is_none() {
                return Some(match previous {
                    Some(previous) => previous.0.interpolate(transform, self.alpha),
                    None => *transform,
                });
            }
            self.place(entity)
        };
        // For what has a surface.
        let find_visible = |place: Place| {
            if self.is_hidden(place.0) {
                return None;
            }
            let mut place = find(place)?;
            if let Some(camera) = self.camera {
                let offset = place.translation - camera.translation;
                place.translation = camera.translation + VIEW_MODEL_SCALE * offset;
                place.scale *= VIEW_MODEL_SCALE;
            }
            Some(place)
        };

        let first = scene.instances.len();
        let mut meshes = world.query::<(&MeshRenderer, Place)>();
        for (renderer, place) in meshes.iter() {
            if let Some(place) = find_visible(place) {
                scene.draw(renderer.mesh, renderer.material, place.matrix());
            }
        }
        let mut models = world.query::<(&ModelRenderer, Place)>();
        for (model, place) in models.iter() {
            let bones = self.bones.get(&place.0);
            if let Some(place) = find_visible(place) {
                draw_model(&model.0, bones.map(Vec::as_slice), place.matrix(), scene);
            }
        }
        if self.camera.is_some() {
            for instance in &mut scene.instances[first..] {
                instance.casts_shadow = false;
            }
        }
        let mut decals = world.query::<(&DecalRenderer, Place)>();
        for (decal, place) in decals.iter() {
            if let Some(place) = find_visible(place) {
                scene.add_decal(decal.0, place.matrix());
            }
        }
        let mut lights = world.query::<(&Light, Place)>();
        for (light, place) in lights.iter() {
            if let Some(place) = find(place) {
                scene.add_light(light.0, place.translation);
            }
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
        Drawn::new(&world, 0.25).draw(&mut scene);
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
        Drawn::new(&world, 0.25).draw(&mut scene);
        assert_eq!(scene.lights.len(), 1);
        assert_eq!(scene.lights[0].position, Vec3::new(0.5, 1.0, 0.0));

        let moved = PreviousTransform(Transform::from_translation(Vec3::Y * 3.0));
        world.insert(lamp, moved).unwrap();
        scene.lights.clear();
        Drawn::new(&world, 0.5).draw(&mut scene);
        assert_eq!(scene.lights[0].position, Vec3::new(1.0, 2.0, 0.0));
    }

    #[test]
    fn view_models_stay_in_front_of_the_camera() {
        let mut world = World::new();
        let gun = Transform::from_translation(Vec3::NEG_Z);
        let gun = world.spawn((gun, ViewModel, Light::default()));
        let muzzle = Transform::from_translation(Vec3::NEG_Z);
        world.spawn((muzzle, Parent(gun), DecalRenderer::default()));
        world.spawn((Transform::default(), Light::default()));

        let mut scene = Scene::default();
        let mut drawn = Drawn::new(&world, 1.0);
        drawn.draw(&mut scene);
        assert_eq!((scene.lights.len(), scene.decals.len()), (1, 0));
        assert_eq!(drawn.place(gun), None);

        drawn.set_camera(&Camera {
            position: Vec3::X * 5.0,
            // Looks along -X.
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        });
        drawn.draw(&mut scene);
        assert_eq!((scene.lights.len(), scene.decals.len()), (2, 1));
        let light = scene.lights[1].position;
        assert!(light.abs_diff_eq(Vec3::X * 4.0, 1e-5), "{light}");
        // What has a surface is nearer, but in the same direction.
        let decal = scene.decals[0].transform.w_axis.truncate();
        let nearer = Vec3::X * (5.0 - 2.0 * VIEW_MODEL_SCALE);
        assert!(decal.abs_diff_eq(nearer, 1e-5), "{decal}");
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
