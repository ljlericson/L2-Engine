//! The sandbox's components and the systems that act on them.

use l2_engine::{
    Transform,
    ecs::{Commands, Component, Entity, World},
    math::{Quat, Vec3},
};

const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);

/// Rotation around each world axis, in radians per second.
pub struct Spin(pub Vec3);
impl Component for Spin {}

/// Meters per second. Entities with a velocity also fall and bounce.
pub struct Velocity(pub Vec3);
impl Component for Velocity {}

/// Seconds until the entity is despawned.
pub struct Lifetime(pub f32);
impl Component for Lifetime {}

pub fn spin(world: &World, dt: f32) {
    for (transform, spin) in world.query::<(&mut Transform, &Spin)>().iter() {
        let turn = Quat::from_scaled_axis(spin.0 * dt);
        transform.rotation = (turn * transform.rotation).normalize();
    }
}

pub fn fall_and_bounce(world: &World, dt: f32) {
    let mut query = world.query::<(&mut Transform, &mut Velocity)>();
    for (transform, velocity) in query.iter() {
        velocity.0 += GRAVITY * dt;
        transform.translation += velocity.0 * dt;

        let resting_height = transform.scale.y / 2.0;
        if transform.translation.y < resting_height && velocity.0.y < 0.0 {
            transform.translation.y = resting_height;
            velocity.0 *= Vec3::new(0.8, -0.5, 0.8);
        }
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
    fn thrown_cubes_stay_above_ground_and_then_expire() {
        let mut world = World::new();
        let cube = world.spawn((
            Transform::from_translation(Vec3::Y * 3.0),
            Velocity(Vec3::X),
            Lifetime(2.0),
        ));
        let dt = 1.0 / 60.0;
        for _ in 0..115 {
            fall_and_bounce(&world, dt);
            expire(&mut world, dt);
            assert!(world.get::<Transform>(cube).unwrap().translation.y >= 0.5);
        }
        for _ in 0..10 {
            expire(&mut world, dt);
        }
        assert!(!world.contains(cube));
    }
}
