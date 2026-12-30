//! The sandbox's components and the systems that act on them.

use l2_engine::{
    Transform,
    ecs::{Commands, Component, Entity, World},
    math::{Quat, Vec3},
};

/// Marks the lamps that the debug panel controls.
#[derive(Clone, Copy)]
pub struct Lamp;
impl Component for Lamp {}

/// Rotation around each world axis, in radians per second.
pub struct Spin(pub Vec3);
impl Component for Spin {}

/// Seconds until the entity is despawned.
pub struct Lifetime(pub f32);
impl Component for Lifetime {}

pub fn spin(world: &World, dt: f32) {
    for (transform, spin) in world.query::<(&mut Transform, &Spin)>().iter() {
        let turn = Quat::from_scaled_axis(spin.0 * dt);
        transform.rotation = (turn * transform.rotation).normalize();
    }
}

pub fn expire(world: &mut World, dt: f32) {
    let mut commands = Commands::new();
    for (entity, lifetime) in world.query::<(Entity, &mut Lifetime)>().iter() {
        lifetime.0 -= dt;
        if lifetime.0 <= 0.0 {
            commands.despawn(entity);
        }
    }
    commands.apply(world);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entities_expire_on_time() {
        let mut world = World::new();
        let entity = world.spawn((Lifetime(1.0),));
        for _ in 0..3 {
            expire(&mut world, 0.3);
        }
        assert!(world.contains(entity));
        expire(&mut world, 0.3);
        assert!(!world.contains(entity));
    }
}
