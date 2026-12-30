//! Entities that belong to other entities, such as the wheels of a car.
//!
//! Give an entity a [`Parent`], and its [`Transform`] is relative to that parent
//! instead of the world. It moves, turns and grows along with the parent, and is
//! despawned with it. Parents can have parents themselves.
//!
//! ```
//! use l2_engine::{Transform, ecs::World, math::Vec3};
//! use l2_engine::hierarchy::{Parent, world_transform};
//!
//! let mut world = World::new();
//! let car = world.spawn(Transform::from_translation(Vec3::X * 10.0));
//! let wheel = world.spawn((Transform::from_translation(Vec3::Z), Parent(car)));
//! let place = world_transform(&world, wheel).unwrap();
//! assert_eq!(place.translation, Vec3::new(10.0, 0.0, 1.0));
//! ```
//!
//! Setting the [`Parent`] keeps the numbers in the transform, so the entity jumps.
//! To pick something up or put it down, use [`attach`] and [`detach`], which keep it
//! where it is.
//!
//! [Colliders](crate::physics::Collider) of children become a part of the nearest
//! parent that has a [`RigidBody`](crate::physics::RigidBody).
//!
//! With a [`BoneAttachment`], an entity follows a bone of its parent's model. Use
//! [`attach_to_bone`] to keep it where it is.

use l2_ecs::{Commands, Component, Entity, World};

use crate::{
    PreviousTransform, Transform,
    animation::{BoneAttachment, attached_bone, bone_transform},
};

/// The entity that this one belongs to. See the [module](self).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parent(pub Entity);

impl Component for Parent {}

/// More levels than this are taken for a circle.
const MAX_DEPTH: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AttachError {
    #[error("one of the entities does not exist, or has lost its parent")]
    NoSuchEntity,
    #[error("the entity has no model with this bone")]
    NoSuchBone,
    #[error("an entity cannot belong to itself, not even indirectly")]
    Circle,
}

/// The entity itself, its parent, the parent of that one and so on.
pub fn lineage(world: &World, entity: Entity) -> impl Iterator<Item = Entity> {
    let parent = |entity: &Entity| Some(world.get::<Parent>(*entity)?.0);
    std::iter::successors(Some(entity), parent).take(MAX_DEPTH)
}

/// All entities whose [`Parent`] is `entity`. This looks at every child in the world.
pub fn children(world: &World, entity: Entity) -> Vec<Entity> {
    let mut query = world.query::<(Entity, &Parent)>();
    let children = query.iter().filter(|(_, parent)| parent.0 == entity);
    let mut children: Vec<_> = children.map(|(child, _)| child).collect();
    children.sort();
    children
}

/// Where an entity is in the world. For one without a [`Parent`], this is its
/// [`Transform`].
///
/// Returns `None` if the entity or one of its parents does not exist, or if they form
/// a circle. The engine does not show such entities.
pub fn world_transform(world: &World, entity: Entity) -> Option<Transform> {
    combine(world, entity, &|entity| place_in_parent(world, entity))
}

/// Where an entity is relative to its parent, even if it follows one of its bones.
pub(crate) fn place_in_parent(world: &World, entity: Entity) -> Transform {
    let transform = local_transform(world, entity);
    match attached_bone(world, entity) {
        Some(bone) => bone * transform,
        None => transform,
    }
}

/// What the entity's [`Transform`] is relative to: its parent, or a bone of that. `None`
/// if there is no parent.
pub(crate) fn origin(world: &World, entity: Entity) -> Option<Transform> {
    let parent = world_transform(world, world.get::<Parent>(entity)?.0)?;
    Some(match attached_bone(world, entity) {
        Some(bone) => parent * bone,
        None => parent,
    })
}

/// The entity's own [`Transform`]. Without one, it is where its parent is.
pub(crate) fn local_transform(world: &World, entity: Entity) -> Transform {
    let transform = world.get::<Transform>(entity);
    transform.map_or_else(Transform::default, |transform| *transform)
}

/// Like [`world_transform`], but asks `local` where entities are in their parents.
pub(crate) fn combine(
    world: &World,
    entity: Entity,
    local: &impl Fn(Entity) -> Transform,
) -> Option<Transform> {
    // Few have more levels than this, and then it takes no memory allocation.
    let mut levels = [Transform::default(); 8];
    let mut deeper = Vec::new();
    let mut count = 0;
    for entity in lineage(world, entity) {
        if !world.contains(entity) {
            return None;
        }
        match levels.get_mut(count) {
            Some(level) => *level = local(entity),
            None => deeper.push(local(entity)),
        }
        count += 1;
    }
    if count == MAX_DEPTH {
        return None;
    }
    let levels = levels[..count.min(levels.len())].iter().chain(&deeper);
    levels.rev().copied().reduce(|parent, child| parent * child)
}

/// Makes `child` belong to `parent` without moving it in the world.
pub fn attach(world: &mut World, child: Entity, parent: Entity) -> Result<(), AttachError> {
    let place = world_transform(world, parent);
    attach_at(
        world,
        child,
        parent,
        place.ok_or(AttachError::NoSuchEntity)?,
    )?;
    world.remove::<BoneAttachment>(child);
    Ok(())
}

/// Makes `child` follow a bone of its new parent's model, without moving it in the world
/// at first.
pub fn attach_to_bone(
    world: &mut World,
    child: Entity,
    parent: Entity,
    bone: &str,
) -> Result<(), AttachError> {
    if world_transform(world, parent).is_none() {
        return Err(AttachError::NoSuchEntity);
    }
    let place = bone_transform(world, parent, bone).ok_or(AttachError::NoSuchBone)?;
    attach_at(world, child, parent, place)?;
    let _ = world.insert(child, BoneAttachment(bone.to_owned()));
    Ok(())
}

/// `place` is what the child's transform will be relative to.
fn attach_at(
    world: &mut World,
    child: Entity,
    parent: Entity,
    place: Transform,
) -> Result<(), AttachError> {
    if lineage(world, parent).any(|entity| entity == child) {
        return Err(AttachError::Circle);
    }
    let current = world_transform(world, child).ok_or(AttachError::NoSuchEntity)?;
    let transform = current.relative_to(&place);
    let _ = world.insert(child, (Parent(parent), transform));
    forget_movement(world, child, transform);
    Ok(())
}

/// Makes an entity independent of its parent without moving it in the world.
pub fn detach(world: &mut World, child: Entity) {
    if let Some(transform) = world_transform(world, child) {
        let _ = world.insert(child, transform);
        forget_movement(world, child, transform);
    }
    world.remove::<Parent>(child);
    world.remove::<BoneAttachment>(child);
}

/// Otherwise it would seem to come flying from where the same numbers were before.
pub(crate) fn forget_movement(world: &World, entity: Entity, transform: Transform) {
    if let Some(mut previous) = world.get_mut::<PreviousTransform>(entity) {
        previous.0 = transform;
    }
}

/// Despawns entities whose parent does not exist anymore.
pub(crate) fn despawn_orphans(world: &mut World) {
    let mut commands = Commands::new();
    for (entity, _) in world.query::<(Entity, &Parent)>().iter() {
        let last = lineage(world, entity).last();
        if last.is_some_and(|last| !world.contains(last)) {
            commands.despawn(entity);
        }
    }
    commands.apply(world);
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use glam::{Quat, Vec3};

    use super::*;

    fn at(x: f32, y: f32, z: f32) -> Transform {
        Transform::from_translation(Vec3::new(x, y, z))
    }

    #[track_caller]
    fn assert_same(a: Transform, b: Transform) {
        let same = a.translation.abs_diff_eq(b.translation, 1e-5)
            && a.rotation.abs_diff_eq(b.rotation, 1e-5)
            && a.scale.abs_diff_eq(b.scale, 1e-5);
        assert!(same, "{a:?}\n{b:?}");
    }

    #[test]
    fn children_move_turn_and_grow_with_their_parents() {
        let mut world = World::new();
        let car = world.spawn(Transform {
            rotation: Quat::from_rotation_y(FRAC_PI_2),
            scale: Vec3::splat(2.0),
            ..at(10.0, 0.0, 0.0)
        });
        // Has no place of its own.
        let axle = world.spawn(Parent(car));
        let wheel = world.spawn((at(1.0, 0.5, 0.0), Parent(axle)));
        let place = world_transform(&world, wheel).unwrap();
        let expected = Transform {
            rotation: Quat::from_rotation_y(FRAC_PI_2),
            scale: Vec3::splat(2.0),
            ..at(10.0, 1.0, -2.0)
        };
        assert_same(place, expected);
        assert_eq!(children(&world, car), [axle]);
        assert!(lineage(&world, wheel).eq([wheel, axle, car]));
    }

    #[test]
    fn long_chains_add_up() {
        let mut world = World::new();
        let mut entity = world.spawn(at(1.0, 0.0, 0.0));
        for _ in 1..20 {
            entity = world.spawn((at(1.0, 0.0, 0.0), Parent(entity)));
        }
        let place = world_transform(&world, entity).unwrap();
        assert_eq!(place.translation.x, 20.0);
    }

    #[test]
    fn attaching_and_detaching_keeps_the_place() {
        let mut world = World::new();
        let hand = world.spawn(Transform {
            rotation: Quat::from_rotation_x(0.5),
            scale: Vec3::new(1.0, 2.0, 0.5),
            ..at(1.0, 2.0, 3.0)
        });
        let start = Transform {
            rotation: Quat::from_rotation_z(1.0),
            ..at(5.0, 0.0, 1.0)
        };
        let ball = world.spawn((start, PreviousTransform(at(9.0, 9.0, 9.0))));
        attach(&mut world, ball, hand).unwrap();
        assert_same(world_transform(&world, ball).unwrap(), start);
        let previous = world.get::<PreviousTransform>(ball).unwrap().0;
        assert_eq!(previous, *world.get::<Transform>(ball).unwrap());

        world.get_mut::<Transform>(hand).unwrap().translation.x += 1.0;
        detach(&mut world, ball);
        assert!(world.get::<Parent>(ball).is_none());
        let place = *world.get::<Transform>(ball).unwrap();
        assert_same(
            place,
            Transform {
                translation: start.translation + Vec3::X,
                ..start
            },
        );
    }

    #[test]
    fn circles_are_refused_or_not_shown() {
        let mut world = World::new();
        let a = world.spawn(at(1.0, 0.0, 0.0));
        let b = world.spawn((at(1.0, 0.0, 0.0), Parent(a)));
        assert_eq!(attach(&mut world, a, b), Err(AttachError::Circle));
        assert_eq!(attach(&mut world, a, a), Err(AttachError::Circle));
        world.insert(a, Parent(b)).unwrap();
        assert_eq!(world_transform(&world, b), None);
        despawn_orphans(&mut world);
        assert!(world.contains(a) && world.contains(b));
        detach(&mut world, a);
        assert!(world_transform(&world, b).is_some());
    }

    #[test]
    fn children_are_despawned_with_their_parents() {
        let mut world = World::new();
        let car = world.spawn(at(0.0, 0.0, 0.0));
        let wheel = world.spawn((at(0.0, 0.0, 0.0), Parent(car)));
        let bolt = world.spawn((at(0.0, 0.0, 0.0), Parent(wheel)));
        let other = world.spawn(at(0.0, 0.0, 0.0));
        world.despawn(car).unwrap();
        assert_eq!(world_transform(&world, bolt), None);
        assert_eq!(
            attach(&mut world, bolt, other),
            Err(AttachError::NoSuchEntity)
        );
        despawn_orphans(&mut world);
        assert!(!world.contains(wheel) && !world.contains(bolt));
        assert!(world.contains(other));
    }
}
