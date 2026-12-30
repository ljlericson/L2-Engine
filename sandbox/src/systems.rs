//! The sandbox's components and the systems that act on them.

use l2_engine::{
    Engine, Transform,
    audio::{Place, Playback, Sound},
    ecs::{Commands, Component, Entity, World},
    math::{Quat, Vec3},
};

/// Marks the lamps that the debug panel controls.
#[derive(Clone, Copy)]
pub struct Lamp;
impl Component for Lamp {}

/// What the entity sounds like when something hits it.
#[derive(Clone)]
pub struct ImpactSound {
    pub sound: Sound,
    pub volume: f32,
    pub speed: f32,
}
impl Component for ImpactSound {}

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

/// Plays the sounds of everything that was hit in the latest step.
pub fn play_impacts(engine: &mut Engine) {
    /// In m/s. Slower impacts are silent and faster ones as loud as possible.
    const SPEEDS: std::ops::Range<f32> = 0.5..9.0;
    /// More at the same moment only add noise.
    const MOST: usize = 6;

    let impacts = engine.physics.collisions().iter().filter_map(|collision| {
        let impact = collision.impact?;
        (impact.speed > SPEEDS.start).then_some((collision.entities, impact))
    });
    let mut impacts: Vec<_> = impacts.collect();
    impacts.sort_by(|(_, a), (_, b)| b.speed.total_cmp(&a.speed));
    for (entities, impact) in impacts.into_iter().take(MOST) {
        for entity in entities {
            let Some(material) = engine.world.get::<ImpactSound>(entity) else {
                continue;
            };
            // A little different each time, depending on where it was hit.
            let variation = (impact.position.element_sum() * 17.0).sin() * 0.08;
            let playback = Playback {
                volume: material.volume * (impact.speed / SPEEDS.end).min(1.0),
                speed: material.speed * (1.0 + variation),
                place: Some(Place::new(impact.position)),
                ..Default::default()
            };
            engine.audio.play_with(&material.sound, playback);
        }
    }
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
