//! Remembers where people were a moment ago.

use std::collections::{BTreeMap, VecDeque};

use glam::Vec3;
use l2_ecs::Entity;
use rapier3d::prelude as rapier;

use super::{Physics, RayHit, from_vector, vector};
use crate::ragdoll::{Ragdolls, is_body_part};

/// Someone with a slower connection has to aim ahead.
const LONGEST: f32 = 0.5;

type Parts = Vec<(rapier::ColliderHandle, rapier::Pose)>;

#[derive(Default)]
pub(super) struct Past {
    enabled: bool,
    /// The latest steps, starting with the current one.
    steps: VecDeque<BTreeMap<Entity, Parts>>,
    dt: f32,
}

impl Past {
    /// Only remembers whether it is needed.
    pub fn emptied(self) -> Self {
        Self {
            enabled: self.enabled,
            ..Self::default()
        }
    }

    pub fn store(&mut self, ragdolls: &Ragdolls, simulation: &rapier::PhysicsWorld, dt: f32) {
        if !self.enabled {
            return;
        }
        self.dt = dt;
        let place =
            |handle: rapier::ColliderHandle| (handle, *simulation.colliders[handle].position());
        let people = ragdolls.colliders();
        let people = people.map(|(entity, parts)| (entity, parts.map(place).to_vec()));
        self.steps.push_front(people.collect());
        self.steps.truncate((LONGEST / dt).ceil() as usize + 1);
    }

    fn find(&self, delay: f32) -> Option<&BTreeMap<Entity, Parts>> {
        let count = (delay / self.dt.max(1e-3)).round().max(0.0) as usize;
        self.steps.get(count.min(self.steps.len().checked_sub(1)?))
    }
}

impl Physics {
    /// Needed for [`raycast_delayed`](Self::raycast_delayed).
    pub(crate) fn remember_people(&mut self, enabled: bool) {
        self.past.enabled = enabled;
        if !enabled {
            self.past.steps.clear();
        }
    }

    /// Like [`raycast_where`](Self::raycast_where), but people with a
    /// [`Ragdoll`](crate::ragdoll::Ragdoll) are where they were `delay` seconds ago. The
    /// hit is on the same spot of their body, at the place where that is now.
    ///
    /// In [multiplayer](crate::multiplayer), this lets the host decide about the shot of
    /// someone who has not seen the latest movements yet. It remembers half a second.
    pub fn raycast_delayed(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        delay: f32,
        accept: impl Fn(Entity) -> bool,
    ) -> Option<RayHit> {
        let people = self.past.find(delay).filter(|_| delay > 0.0);
        let Some(people) = people else {
            return self.raycast_where(origin, direction, max_distance, accept);
        };
        let direction = direction.try_normalize()?;
        let mut nearest = self.raycast_where(origin, direction, max_distance, |entity| {
            !people.contains_key(&entity) && accept(entity)
        });
        let ray = rapier::Ray::new(vector(origin), vector(direction));
        for (entity, parts) in people.iter().filter(|(entity, _)| accept(**entity)) {
            for (handle, before) in parts {
                let Some(collider) = self.simulation.colliders.get(*handle) else {
                    continue;
                };
                let reach = nearest.map_or(max_distance, |hit| hit.distance);
                let shape = collider.shape();
                let Some(hit) = shape.cast_ray_and_get_normal(before, &ray, reach, true) else {
                    continue;
                };
                debug_assert!(is_body_part(collider));
                let now = *collider.position() * before.inverse();
                let point = vector(origin + direction * hit.time_of_impact);
                nearest = Some(RayHit {
                    entity: *entity,
                    point: from_vector(now * point),
                    normal: from_vector(now.rotation * hit.normal),
                    distance: hit.time_of_impact,
                    body_part: self.ragdolls.part(collider),
                });
            }
        }
        nearest
    }
}
