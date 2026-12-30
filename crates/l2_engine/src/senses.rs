//! What characters notice: whether they [see](Vision) something, and which [`Noises`] they
//! hear.
//!
//! What to do about it is up to the game.

use std::mem;

use glam::Vec3;
use l2_ecs::Entity;

use crate::physics::Physics;

/// The part of the world that someone can see, in the shape of a cone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vision {
    /// In meters.
    pub range: f32,
    /// From one side to the other, in degrees. More than 180 also covers what is behind.
    pub angle: f32,
}

impl Vision {
    /// Whether a point is in the cone. This does not look for walls.
    pub fn covers(&self, eyes: Vec3, forward: Vec3, point: Vec3) -> bool {
        let way = point - eyes;
        let distance = way.length();
        let limit = (self.angle.clamp(0.0, 360.0) / 2.0).to_radians().cos();
        let forward = forward.normalize_or_zero();
        distance <= self.range && way.dot(forward) >= limit * distance
    }

    /// Whether someone sees a point. Other people do not hide it.
    pub fn sees(&self, physics: &Physics, eyes: Vec3, forward: Vec3, point: Vec3) -> bool {
        self.covers(eyes, forward, point) && physics.is_clear(eyes, point)
    }
}

/// Something that can be heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Noise {
    pub position: Vec3,
    /// How far away it can be heard, in meters. Behind walls, it is half of that.
    pub range: f32,
    /// Who made it, if anyone. They hear it too, so this helps to ignore it.
    pub source: Option<Entity>,
}

/// What can be heard right now. This has nothing to do with [sounds](crate::audio), which
/// are only for the player.
///
/// A noise that is made at any time is there during the next
/// [`Game::fixed_update`](crate::Game::fixed_update), and gone after it.
#[derive(Clone, Debug, Default)]
pub struct Noises {
    new: Vec<Noise>,
    current: Vec<Noise>,
}

impl Noises {
    pub fn make(&mut self, noise: Noise) {
        self.new.push(noise);
    }

    /// Everything that someone hears, in the order in which it was made.
    pub fn heard(&self, physics: &Physics, ears: Vec3) -> impl Iterator<Item = &Noise> {
        self.current.iter().filter(move |noise| {
            let distance = noise.position.distance(ears);
            // Not from inside the floor that something fell on.
            let source = noise.position + Vec3::Y * 0.1;
            distance <= noise.range / 2.0
                || distance <= noise.range && physics.is_clear(ears, source)
        })
    }

    /// Runs before every fixed update.
    pub(crate) fn step(&mut self) {
        self.current.clear();
        mem::swap(&mut self.new, &mut self.current);
    }
}

#[cfg(test)]
mod tests {
    use l2_ecs::World;

    use super::*;
    use crate::{Transform, character::CharacterController, physics::Collider};

    fn physics_with_wall() -> Physics {
        let mut world = World::new();
        let wall = Transform::from_translation(Vec3::Z * 5.0);
        world.spawn((wall, Collider::cuboid(Vec3::new(4.0, 4.0, 0.2))));
        let mut physics = Physics::new();
        physics.step(&mut world, 1.0 / 60.0);
        physics
    }

    #[test]
    fn people_see_what_is_in_front_of_them_and_not_behind_a_wall() {
        let physics = physics_with_wall();
        let vision = Vision {
            range: 20.0,
            angle: 90.0,
        };
        let sees = |point| vision.sees(&physics, Vec3::ZERO, Vec3::Z, point);
        assert!(sees(Vec3::Z * 4.0));
        assert!(!sees(Vec3::Z * 6.0));
        assert!(!sees(Vec3::Z * -4.0));
        // To the side, just inside and outside of the cone.
        assert!(sees(Vec3::new(3.8, 0.0, 4.0)));
        assert!(!sees(Vec3::new(4.2, 0.0, 4.0)));
        // Past the wall, and too far away.
        assert!(sees(Vec3::new(8.0, 0.0, 10.0)));
        assert!(!sees(Vec3::new(14.0, 0.0, 16.0)));

        let everything = Vision {
            range: 20.0,
            angle: 360.0,
        };
        assert!(everything.sees(&physics, Vec3::ZERO, Vec3::Z, Vec3::Z * -4.0));
    }

    #[test]
    fn people_see_through_glass_but_not_past_what_is_behind_it() {
        let mut world = World::new();
        let pane = Transform::from_translation(Vec3::Z * 2.0);
        let glass = Collider {
            see_through: true,
            ..Collider::cuboid(Vec3::new(4.0, 4.0, 0.01))
        };
        let pane = world.spawn((pane, glass));
        let mut physics = Physics::new();
        physics.step(&mut world, 1.0 / 60.0);
        assert!(physics.is_clear(Vec3::ZERO, Vec3::Z * 4.0));
        // It is still solid.
        assert!(physics.raycast(Vec3::ZERO, Vec3::Z, 4.0).is_some());

        // Someone closes the curtain.
        world.get_mut::<Collider>(pane).unwrap().see_through = false;
        physics.step(&mut world, 1.0 / 60.0);
        assert!(!physics.is_clear(Vec3::ZERO, Vec3::Z * 4.0));
    }

    #[test]
    fn walls_muffle_noises_that_last_for_one_step() {
        let physics = physics_with_wall();
        let mut noises = Noises::default();
        noises.make(Noise {
            position: Vec3::Z * 8.0,
            range: 12.0,
            source: None,
        });
        let count = |noises: &Noises, ears| noises.heard(&physics, ears).count();
        assert_eq!(count(&noises, Vec3::Z * 8.0), 0);
        noises.step();
        // Eight meters away behind the wall, five behind the wall, and ten in the open.
        assert_eq!(count(&noises, Vec3::ZERO), 0);
        assert_eq!(count(&noises, Vec3::Z * 3.0), 1);
        assert_eq!(count(&noises, Vec3::Z * 18.0), 1);
        assert_eq!(count(&noises, Vec3::Z * 21.0), 0);
        noises.step();
        assert_eq!(count(&noises, Vec3::Z * 8.0), 0);
    }

    #[test]
    fn people_do_not_block_the_view() {
        let mut world = World::new();
        let place = Transform::from_translation(Vec3::Z * 2.0);
        world.spawn((place, CharacterController::default()));
        let mut physics = Physics::new();
        for _ in 0..3 {
            physics.step(&mut world, 1.0 / 60.0);
        }
        let (from, to) = (Vec3::Y, Vec3::new(0.0, 1.0, 4.0));
        assert!(physics.raycast(from, Vec3::Z, 4.0).is_some());
        assert!(physics.is_clear(from, to));
    }
}
