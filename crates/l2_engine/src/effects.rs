//! Smoke, sparks, blood, water, and marks on walls.
//!
//! Something that happens once, such as a splash, is one call:
//!
//! ```no_run
//! use l2_engine::{Engine, math::Vec3};
//! use l2_engine::render::{Liquid, LiquidBurst, ParticleBurst};
//!
//! fn burst_balloon(engine: &mut Engine, position: Vec3) {
//!     engine.effects.liquid(LiquidBurst {
//!         liquid: Liquid::water(),
//!         amount: 1.5,
//!         position,
//!         spread: 2.0,
//!         ..Default::default()
//!     });
//!     engine.effects.particles(ParticleBurst { position, ..Default::default() });
//! }
//! ```
//!
//! For what goes on for longer, there are components: [`ParticleEmitter`] for a chimney,
//! [`LiquidEmitter`] for a tap, and [`DecalRenderer`] for a poster. Like everything else,
//! they follow a [`Parent`](crate::hierarchy::Parent) or one of its
//! [bones](crate::hierarchy::attach_to_bone).
//!
//! Effects are simulated by the GPU, and only for the eye: the game cannot find out where
//! a drop has landed. They collide with every [`Collider`](crate::physics::Collider) and
//! [`Ragdoll`](crate::ragdoll::Ragdoll), in a simpler form:
//! [convex hulls](crate::physics::Shape::ConvexHull) are boxes to them, and they fall
//! through a [`Shape::Mesh`](crate::physics::Shape::Mesh). Give a level that consists of
//! one some invisible boxes where it matters.

use glam::Vec3;
use l2_ecs::{Component, World};
use l2_render::{Decal, Liquid, LiquidBurst, ParticleBurst, Scene};
use serde::{Deserialize, Serialize};

use crate::components::Drawn;

/// Starts effects. Found in [`Engine::effects`](crate::Engine::effects).
#[derive(Debug, Default)]
pub struct Effects {
    particles: Vec<ParticleBurst>,
    liquids: Vec<LiquidBurst>,
    /// When the emitters were last active, in seconds since the start.
    time: Option<f32>,
}

/// Bursts wait for the next frame. While the window is hidden, there is none.
const MAX_WAITING: usize = 1000;

impl Effects {
    /// Shows some particles from the next frame on.
    pub fn particles(&mut self, burst: ParticleBurst) {
        push(&mut self.particles, burst);
    }

    /// Pours some liquid from the next frame on.
    pub fn liquid(&mut self, burst: LiquidBurst) {
        push(&mut self.liquids, burst);
    }

    /// Adds everything that is new since the last frame to the scene.
    pub(crate) fn draw(&mut self, world: &World, drawn: &Drawn, scene: &mut Scene) {
        scene.particles.append(&mut self.particles);
        scene.liquids.append(&mut self.liquids);
        let time = scene.time;
        let dt = (time - self.time.replace(time).unwrap_or(time)).clamp(0.0, 0.1);
        if dt == 0.0 {
            return;
        }
        for (entity, emitter) in world
            .query::<(l2_ecs::Entity, &mut ParticleEmitter)>()
            .iter()
        {
            let bursts = emitter.advance(dt);
            if bursts == 0 {
                continue;
            }
            let Some(place) = drawn.place(entity) else {
                continue;
            };
            let burst = emitter.burst;
            scene.particles.push(ParticleBurst {
                count: burst.count.saturating_mul(bursts),
                position: place.translation + place.rotation * (place.scale * burst.position),
                velocity: place.rotation * burst.velocity,
                ..burst
            });
        }
        for (entity, emitter) in world.query::<(l2_ecs::Entity, &LiquidEmitter)>().iter() {
            // Also leaves out what is not a number.
            let flows = emitter.enabled && emitter.flow > 0.0;
            if let Some(place) = flows.then(|| drawn.place(entity)).flatten() {
                scene.liquids.push(LiquidBurst {
                    liquid: emitter.liquid,
                    amount: emitter.flow * dt,
                    position: place.translation,
                    radius: emitter.radius,
                    velocity: place.rotation * emitter.velocity,
                    spread: emitter.spread,
                });
            }
        }
    }
}

fn push<T>(waiting: &mut Vec<T>, burst: T) {
    if waiting.len() < MAX_WAITING {
        waiting.push(burst);
    }
}

/// Makes the same burst of particles again and again.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleEmitter {
    /// Position and velocity are relative to the entity.
    pub burst: ParticleBurst,
    /// Bursts per second.
    pub rate: f32,
    pub enabled: bool,
    /// Bursts that should have been there by now.
    #[serde(skip)]
    due: f32,
}

impl Component for ParticleEmitter {}

impl Default for ParticleEmitter {
    fn default() -> Self {
        Self::new(ParticleBurst::default(), 1.0)
    }
}

impl ParticleEmitter {
    pub fn new(burst: ParticleBurst, rate: f32) -> Self {
        Self {
            burst,
            rate,
            enabled: true,
            due: 0.0,
        }
    }

    /// How many bursts there are in the next `dt` seconds.
    fn advance(&mut self, dt: f32) -> u32 {
        if !self.enabled || !self.rate.is_finite() {
            return 0;
        }
        self.due += self.rate.max(0.0) * dt;
        let bursts = self.due.floor();
        self.due -= bursts;
        bursts as u32
    }
}

/// Lets a liquid flow out of the entity, such as water from a tap.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidEmitter {
    pub liquid: Liquid,
    /// In liters per second.
    pub flow: f32,
    /// How wide the opening is, in meters.
    pub radius: f32,
    /// In m/s, relative to how the entity is turned.
    pub velocity: Vec3,
    /// How much the speed differs between drops in m/s, in all directions.
    pub spread: f32,
    pub enabled: bool,
}

impl Component for LiquidEmitter {}

impl Default for LiquidEmitter {
    /// A tap that is open.
    fn default() -> Self {
        Self {
            liquid: Liquid::water(),
            flow: 0.15,
            radius: 0.008,
            velocity: Vec3::NEG_Y,
            spread: 0.05,
            enabled: true,
        }
    }
}

/// Covers surfaces with a picture, such as a poster or a bullet hole.
///
/// It is on all surfaces in a box around the entity that face along the entity's Y axis, or
/// away from it. The entity's scale is the size of that box in meters: X and Z are those of
/// the picture, whose top is toward -Z, and Y is how far it reaches into the depth.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DecalRenderer(pub Decal);

impl Component for DecalRenderer {}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;
    use crate::{Transform, hierarchy::Parent};

    /// What the emitters add over some seconds, at 50 frames per second.
    fn run(world: &World, effects: &mut Effects, seconds: f32) -> Scene {
        let mut scene = Scene::default();
        let start = effects.time.unwrap_or(0.0);
        effects.time = Some(start);
        for frame in 1..=(seconds * 50.0).round() as u32 {
            scene.time = start + frame as f32 / 50.0;
            effects.draw(world, &Drawn::new(world, 1.0), &mut scene);
        }
        scene
    }

    #[test]
    fn bursts_appear_in_one_frame_only() {
        let mut effects = Effects::default();
        effects.particles(ParticleBurst::default());
        effects.liquid(LiquidBurst::default());
        let world = World::new();
        let mut scene = Scene::default();
        effects.draw(&world, &Drawn::new(&world, 1.0), &mut scene);
        assert_eq!((scene.particles.len(), scene.liquids.len()), (1, 1));
        scene.clear();
        effects.draw(&world, &Drawn::new(&world, 1.0), &mut scene);
        assert_eq!((scene.particles.len(), scene.liquids.len()), (0, 0));
    }

    #[test]
    fn bursts_do_not_pile_up_while_nothing_is_drawn() {
        let mut effects = Effects::default();
        for _ in 0..10_000 {
            effects.particles(ParticleBurst::default());
        }
        assert_eq!(effects.particles.len(), MAX_WAITING);
    }

    #[test]
    fn emitters_keep_their_rate_and_follow_their_parent() {
        let mut world = World::new();
        let ship = world.spawn(Transform {
            translation: Vec3::X * 5.0,
            rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            scale: Vec3::splat(2.0),
        });
        let burst = ParticleBurst {
            count: 3,
            position: Vec3::X,
            velocity: Vec3::X,
            ..Default::default()
        };
        let chimney = Transform::from_translation(Vec3::Y);
        let chimney = world.spawn((chimney, ParticleEmitter::new(burst, 7.3), Parent(ship)));
        let mut effects = Effects::default();
        let scene = run(&world, &mut effects, 10.0);
        let count: u32 = scene.particles.iter().map(|burst| burst.count).sum();
        assert!(count.abs_diff(3 * 73) <= 3, "{count}");
        let first = scene.particles[0];
        // Y points toward -X, and X toward Y.
        let position = Vec3::new(5.0 - 2.0, 2.0, 0.0);
        assert!(first.position.abs_diff_eq(position, 1e-5), "{first:?}");
        assert!(first.velocity.abs_diff_eq(Vec3::Y, 1e-5), "{first:?}");

        world.get_mut::<ParticleEmitter>(chimney).unwrap().enabled = false;
        assert!(run(&world, &mut effects, 1.0).particles.is_empty());
    }

    #[test]
    fn a_tap_fills_a_glass_in_time() {
        let mut world = World::new();
        world.spawn((Transform::default(), LiquidEmitter::default()));
        // Nowhere, because its parent is gone.
        let lost = world.spawn(());
        world.spawn((Transform::default(), LiquidEmitter::default(), Parent(lost)));
        world.despawn(lost).unwrap();
        let scene = run(&world, &mut Effects::default(), 2.0);
        let amount: f32 = scene.liquids.iter().map(|burst| burst.amount).sum();
        assert!((amount - 0.3).abs() < 1e-3, "{amount}");
    }
}
