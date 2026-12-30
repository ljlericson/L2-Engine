//! Rigid body physics.
//!
//! Give an entity a [`Collider`] and other things bump into it. Add a
//! [`RigidBody`] to make it move, and a [`Velocity`] to throw it or to read its
//! speed:
//!
//! ```no_run
//! use l2_engine::{Engine, Transform, math::Vec3};
//! use l2_engine::physics::{Collider, RigidBody, Velocity};
//!
//! fn throw_ball(engine: &mut Engine) {
//!     engine.world.spawn((
//!         Transform::from_translation(Vec3::Y * 2.0),
//!         Collider::sphere(0.1),
//!         RigidBody::dynamic(),
//!         Velocity { linear: Vec3::X * 10.0, ..Default::default() },
//!     ));
//! }
//! ```
//!
//! The components are the truth: change, add or remove them at any time, or
//! despawn the entity, and the simulation follows. It advances after every
//! [`Game::fixed_update`](crate::Game::fixed_update). [`Physics`], found in
//! [`Engine::physics`](crate::Engine::physics), does everything that is not about
//! a single entity's state, such as [raycasts](Physics::raycast).
//!
//! Units are meters, kilograms and seconds. The simulation itself is done by
//! [rapier](https://rapier.rs), which is not part of the interface.

mod shape;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap},
    mem,
    sync::{Arc, Mutex, PoisonError},
};

use glam::{Quat, Vec3};
use l2_ecs::{Commands, Component, Entity, With, World};
use rapier3d::prelude as rapier;
use serde::{Deserialize, Serialize};

pub use shape::{Geometry, Shape};

use crate::{PreviousTransform, Transform};

/// Makes an entity solid. Without a [`RigidBody`] it stands still, like a wall.
#[derive(Clone, Debug, PartialEq)]
pub struct Collider {
    pub shape: Shape,
    /// Center of the shape in the entity's local space.
    pub offset: Vec3,
    /// From 0 (ice) to 1 (rubber) or more. Touching colliders use the average.
    pub friction: f32,
    /// How much speed is left after a bounce, from 0 to 1. Touching colliders
    /// use the average.
    pub bounciness: f32,
    /// In kg/m³. Water has 1000. Determines the mass of dynamic bodies.
    pub density: f32,
    /// Detects others without stopping them. See [`Physics::collisions`].
    pub sensor: bool,
}

impl Component for Collider {}

impl Collider {
    pub fn new(shape: Shape) -> Self {
        Self {
            shape,
            offset: Vec3::ZERO,
            friction: 0.5,
            bounciness: 0.0,
            density: 500.0,
            sensor: false,
        }
    }

    pub fn sphere(radius: f32) -> Self {
        Self::new(Shape::Sphere { radius })
    }

    /// A box with the given side lengths.
    pub fn cuboid(size: Vec3) -> Self {
        Self::new(Shape::Cuboid { size })
    }
}

/// Lets an entity with a [`Collider`] move. Such entities are given a
/// [`PreviousTransform`], so that they are drawn smoothly.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RigidBody {
    pub kind: BodyKind,
    /// Multiplies gravity: 0 floats, negative values rise.
    pub gravity_scale: f32,
    /// How quickly movement dies down on its own, like air drag.
    pub linear_damping: f32,
    /// How quickly rotation dies down on its own.
    pub angular_damping: f32,
    /// Keeps collisions from turning the body, for example a walking character.
    pub lock_rotation: bool,
    /// Keeps a small fast body, such as a bullet, from skipping past other moving
    /// bodies between two steps. Costs extra. Walls stop it either way.
    pub continuous: bool,
}

impl Component for RigidBody {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyKind {
    /// Moved by gravity, collisions and impulses.
    Dynamic,
    /// Moved only by changing its [`Transform`], in
    /// [`fixed_update`](crate::Game::fixed_update). Pushes dynamic bodies and is
    /// never pushed back, like an elevator.
    Kinematic,
}

impl Default for RigidBody {
    fn default() -> Self {
        Self::dynamic()
    }
}

impl RigidBody {
    pub fn dynamic() -> Self {
        Self::new(BodyKind::Dynamic)
    }

    pub fn kinematic() -> Self {
        Self::new(BodyKind::Kinematic)
    }

    fn new(kind: BodyKind) -> Self {
        Self {
            kind,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            lock_rotation: false,
            continuous: false,
        }
    }
}

/// How a dynamic body moves. Optional; the simulation updates it, and
/// changing it changes the movement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Velocity {
    /// In meters per second.
    pub linear: Vec3,
    /// The rotation axis, with radians per second as its length.
    pub angular: Vec3,
}

impl Component for Velocity {}

/// Two colliders began or stopped touching.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Collision {
    pub entities: [Entity; 2],
    /// Whether they began to touch, rather than stopped.
    pub started: bool,
    /// Whether at least one of them is a [sensor](Collider::sensor).
    pub sensor: bool,
    /// How they hit each other, unless they stopped touching or one is a sensor.
    pub impact: Option<Impact>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impact {
    pub position: Vec3,
    /// How fast the surfaces approached each other, in m/s. Sliding along each other
    /// does not count.
    pub speed: f32,
}

impl Collision {
    /// The entity that `entity` collided with, or `None` if it was not involved.
    pub fn other(&self, entity: Entity) -> Option<Entity> {
        match self.entities {
            [a, b] if a == entity => Some(b),
            [a, b] if b == entity => Some(a),
            _ => None,
        }
    }
}

/// Where a ray hit a collider.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub entity: Entity,
    pub point: Vec3,
    /// Points away from the surface.
    pub normal: Vec3,
    pub distance: f32,
}

/// The simulated copy of every entity with a [`Collider`].
pub struct Physics {
    /// Acceleration of all dynamic bodies, in m/s².
    pub gravity: Vec3,
    simulation: rapier::PhysicsWorld,
    /// Ordered, so that the same game gives the same result on every run.
    bodies: BTreeMap<Entity, Body>,
    entities: HashMap<rapier::ColliderHandle, Entity>,
    impulses: Vec<Impulse>,
    collisions: Vec<Collision>,
    steps: u64,
}

/// An entity's body, with the component values it was last synchronized to. Any
/// difference from the current components was made by the game.
struct Body {
    handle: rapier::RigidBodyHandle,
    collider_handle: rapier::ColliderHandle,
    transform: Transform,
    velocity: Velocity,
    collider: Collider,
    /// What the collider's geometry contained.
    geometry: Option<Arc<shape::Data>>,
    rigid_body: Option<RigidBody>,
    asleep: bool,
    /// The last step in which the entity had all required components.
    seen: u64,
}

struct Impulse {
    entity: Entity,
    impulse: Vec3,
    /// The center of mass if `None`.
    point: Option<Vec3>,
}

impl Physics {
    pub(crate) fn new() -> Self {
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
            simulation: rapier::PhysicsWorld::new(),
            bodies: BTreeMap::new(),
            entities: HashMap::new(),
            impulses: Vec::new(),
            collisions: Vec::new(),
            steps: 0,
        }
    }

    /// Everything that began or stopped touching in the latest step. Read this in
    /// [`fixed_update`](crate::Game::fixed_update) to see each collision exactly
    /// once.
    ///
    /// Entities that were despawned while touching something are reported too, so
    /// an entity in here may no longer exist.
    pub fn collisions(&self) -> &[Collision] {
        &self.collisions
    }

    /// Pushes a dynamic body at its center of mass, changing its speed by
    /// `impulse` (in kg·m/s) divided by its mass. Takes effect in the next step.
    ///
    /// For a lasting force, apply `force * fixed_delta` in every fixed update.
    pub fn apply_impulse(&mut self, entity: Entity, impulse: Vec3) {
        self.impulses.push(Impulse {
            entity,
            impulse,
            point: None,
        });
    }

    /// Like [`apply_impulse`](Self::apply_impulse), but pushes at a point in the
    /// world, which also makes the body turn.
    pub fn apply_impulse_at(&mut self, entity: Entity, impulse: Vec3, point: Vec3) {
        self.impulses.push(Impulse {
            entity,
            impulse,
            point: Some(point),
        });
    }

    /// The mass of a dynamic body in kilograms. `None` for other entities and
    /// before the first step.
    pub fn mass(&self, entity: Entity) -> Option<f32> {
        let body = &self.simulation.bodies[self.bodies.get(&entity)?.handle];
        body.is_dynamic().then(|| body.mass())
    }

    /// Finds the first collider along a ray. Sensors are ignored. A ray that
    /// starts inside a collider hits it at distance 0.
    ///
    /// This sees the world as it was after the latest step.
    pub fn raycast(&self, origin: Vec3, direction: Vec3, max_distance: f32) -> Option<RayHit> {
        self.raycast_where(origin, direction, max_distance, |_| true)
    }

    /// Like [`raycast`](Self::raycast), but passes through entities for which
    /// `accept` returns false.
    pub fn raycast_where(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        accept: impl Fn(Entity) -> bool,
    ) -> Option<RayHit> {
        let direction = direction.try_normalize()?;
        let accept = |handle, _: &rapier::Collider| accept(self.entities[&handle]);
        let filter = rapier::QueryFilter::new()
            .exclude_sensors()
            .predicate(&accept);
        let ray = rapier::Ray::new(vector(origin), vector(direction));
        let (handle, hit) =
            self.simulation
                .cast_ray_and_get_normal(&ray, max_distance, true, filter)?;
        Some(RayHit {
            entity: self.entities[&handle],
            point: origin + direction * hit.time_of_impact,
            normal: from_vector(hit.normal),
            distance: hit.time_of_impact,
        })
    }

    /// Advances the simulation by `dt` seconds. The engine does this after every
    /// fixed update.
    pub(crate) fn step(&mut self, world: &mut World, dt: f32) {
        self.steps += 1;
        self.read_components(world);
        self.remove_missing();
        self.push();

        let events = Events::default();
        let gravity = vector(self.gravity);
        if self.simulation.gravity != gravity {
            self.simulation.gravity = gravity;
            self.simulation.wake_up_all(true);
        }
        self.simulation.integration_parameters.dt = dt;
        self.simulation.step_with_events(&(), &events);

        self.store_collisions(events);
        self.write_components(world);
    }

    /// Brings the simulation up to date with changes made by the game.
    fn read_components(&mut self, world: &mut World) {
        let mut commands = Commands::new();
        let mut query = world.query::<(
            Entity,
            &Transform,
            &Collider,
            Option<&RigidBody>,
            Option<&Velocity>,
            Option<&PreviousTransform>,
        )>();
        let mut statics_changed = false;
        for (entity, transform, collider, rigid_body, velocity, previous) in query.iter() {
            if rigid_body.is_some() && previous.is_none() {
                commands.insert(entity, PreviousTransform(*transform));
            }

            let geometry = collider.shape.geometry().map(Geometry::data);
            let simulation = &mut self.simulation;
            let mut is_new = false;
            let body = self.bodies.entry(entity).or_insert_with(|| {
                is_new = true;
                // `configure` fills in the rest.
                let (handle, collider_handle) = simulation.insert(
                    rapier::RigidBodyBuilder::fixed().pose(pose(transform)),
                    rapier::ColliderBuilder::ball(1.0)
                        .active_events(rapier::ActiveEvents::COLLISION_EVENTS),
                );
                self.entities.insert(collider_handle, entity);
                Body {
                    handle,
                    collider_handle,
                    transform: *transform,
                    velocity: Velocity::default(),
                    collider: collider.clone(),
                    geometry: geometry.clone(),
                    rigid_body: rigid_body.copied(),
                    asleep: false,
                    seen: 0,
                }
            });
            body.seen = self.steps;

            let reconfigured = is_new
                || body.collider != *collider
                || body.geometry.as_ref().map(Arc::as_ptr) != geometry.as_ref().map(Arc::as_ptr)
                || body.rigid_body.as_ref() != rigid_body
                || body.transform.scale != transform.scale;
            if reconfigured {
                body.collider = collider.clone();
                body.geometry = geometry;
                body.rigid_body = rigid_body.copied();
                if let Err(reason) = configure(simulation, body, transform.scale) {
                    log::error!("entity {entity:?} is left out of the physics: {reason}");
                }
            }

            let moved = (body.transform.translation, body.transform.rotation)
                != (transform.translation, transform.rotation);
            let simulated = &mut simulation.bodies[body.handle];
            if moved {
                if simulated.is_kinematic() {
                    simulated.set_next_kinematic_position(pose(transform));
                } else {
                    simulated.set_position(pose(transform), true);
                }
            }
            body.transform = *transform;
            statics_changed |= rigid_body.is_none() && !is_new && (moved || reconfigured);

            if let Some(velocity) = velocity
                && *velocity != body.velocity
                && simulated.is_dynamic()
            {
                simulated.set_linvel(vector(velocity.linear), true);
                simulated.set_angvel(vector(velocity.angular), true);
                body.velocity = *velocity;
            }
        }
        drop(query);
        commands.apply(world);

        if statics_changed {
            // Something may have been resting on it.
            self.simulation.wake_up_all(true);
        }
    }

    /// Removes the bodies of entities that were despawned or lost a component.
    fn remove_missing(&mut self) {
        let simulation = &mut self.simulation;
        self.bodies.retain(|_, body| {
            let keep = body.seen == self.steps;
            if !keep {
                simulation.remove_body(body.handle);
            }
            keep
        });
    }

    fn push(&mut self) {
        for push in mem::take(&mut self.impulses) {
            let Some(body) = self.bodies.get(&push.entity) else {
                continue;
            };
            let body = &mut self.simulation.bodies[body.handle];
            let impulse = vector(push.impulse);
            match push.point {
                Some(point) => body.apply_impulse_at_point(impulse, vector(point), true),
                None => body.apply_impulse(impulse, true),
            }
        }
    }

    fn store_collisions(&mut self, events: Events) {
        let events = events
            .0
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        self.collisions.clear();
        self.collisions
            .extend(events.iter().map(|(event, impact)| Collision {
                entities:
                    [event.collider1(), event.collider2()].map(|handle| self.entities[&handle]),
                started: event.started(),
                sensor: event.sensor(),
                impact: *impact,
            }));
        // Only now, because events can mention colliders that were just removed.
        let colliders = &self.simulation.colliders;
        self.entities
            .retain(|handle, _| colliders.contains(*handle));
    }

    /// Copies the new state of dynamic bodies to their entities.
    fn write_components(&mut self, world: &World) {
        let mut query = world
            .query_filtered::<(Entity, &mut Transform, Option<&mut Velocity>), With<RigidBody>>();
        for (entity, transform, velocity) in query.iter() {
            let Some(body) = self.bodies.get_mut(&entity) else {
                continue;
            };
            let simulated = &self.simulation.bodies[body.handle];
            // Bodies at rest are most of a typical scene.
            let was_asleep = mem::replace(&mut body.asleep, simulated.is_sleeping());
            if !simulated.is_dynamic() || !simulated.is_enabled() || (was_asleep && body.asleep) {
                continue;
            }

            transform.translation = from_vector(simulated.translation());
            transform.rotation = Quat::from_array(simulated.rotation().to_array());
            body.transform = *transform;
            body.velocity = Velocity {
                linear: from_vector(simulated.linvel()),
                angular: from_vector(simulated.angvel()),
            };
            if let Some(velocity) = velocity {
                *velocity = body.velocity;
            }
        }
    }
}

/// Applies the settings of `body.collider` and `body.rigid_body`. If they are
/// unusable, the body is disabled until they change.
fn configure(
    simulation: &mut rapier::PhysicsWorld,
    body: &Body,
    scale: Vec3,
) -> Result<(), &'static str> {
    let simulated = &mut simulation.bodies[body.handle];
    let kind = match body.rigid_body.map(|b| b.kind) {
        None => rapier::RigidBodyType::Fixed,
        Some(BodyKind::Dynamic) => rapier::RigidBodyType::Dynamic,
        Some(BodyKind::Kinematic) => rapier::RigidBodyType::KinematicPositionBased,
    };
    simulated.set_body_type(kind, true);
    if let Some(settings) = body.rigid_body {
        simulated.set_gravity_scale(settings.gravity_scale, true);
        simulated.set_linear_damping(settings.linear_damping);
        simulated.set_angular_damping(settings.angular_damping);
        simulated.lock_rotations(settings.lock_rotation, true);
        simulated.enable_ccd(settings.continuous);
    }

    let shape = body.collider.shape.build(scale, simulated.is_dynamic());
    simulated.set_enabled(shape.is_ok());
    let shape = shape?;

    let collider = &mut simulation.colliders[body.collider_handle];
    collider.set_shape(shape);
    collider.set_translation_wrt_parent(vector(body.collider.offset * scale));
    collider.set_friction(body.collider.friction);
    collider.set_restitution(body.collider.bounciness);
    collider.set_density(body.collider.density);
    collider.set_sensor(body.collider.sensor);
    // Nothing can push a kinematic body, so by default rapier does not check it
    // against walls. Sensors should still notice it.
    let mut pairs = rapier::ActiveCollisionTypes::default();
    if body.collider.sensor {
        pairs |= rapier::ActiveCollisionTypes::KINEMATIC_FIXED
            | rapier::ActiveCollisionTypes::KINEMATIC_KINEMATIC;
    }
    collider.set_active_collision_types(pairs);

    // The next step would do this too, but impulses need the mass before that.
    simulation.bodies[body.handle].recompute_mass_properties_from_colliders(&simulation.colliders);
    Ok(())
}

/// Collects what happens during a step.
#[derive(Default)]
struct Events(Mutex<Vec<(rapier::CollisionEvent, Option<Impact>)>>);

impl rapier::EventHandler for Events {
    fn handle_collision_event(
        &self,
        bodies: &rapier::RigidBodySet,
        colliders: &rapier::ColliderSet,
        event: rapier::CollisionEvent,
        pair: Option<&rapier::ContactPair>,
    ) {
        let pair = pair.filter(|_| event.started());
        let impact = pair.and_then(|pair| impact(bodies, colliders, pair));
        let mut events = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        events.push((event, impact));
    }

    fn handle_contact_force_event(
        &self,
        _: f32,
        _: &rapier::RigidBodySet,
        _: &rapier::ColliderSet,
        _: &rapier::ContactPair,
        _: f32,
    ) {
    }

    fn handle_soft_body_tear_event(&self, _: &rapier::SoftBodySet, _: &rapier::SoftBodyTearEvent) {}
}

/// This is called before the collision changes any velocities.
fn impact(
    bodies: &rapier::RigidBodySet,
    colliders: &rapier::ColliderSet,
    pair: &rapier::ContactPair,
) -> Option<Impact> {
    let (manifold, contact) = pair.find_deepest_contact()?;
    let first = colliders.get(pair.collider1)?;
    let part = manifold.subshape_pos1().copied().unwrap_or_default();
    let position = first.position() * (part * contact.local_p1);
    let velocity = |body: Option<rapier::RigidBodyHandle>| {
        let body = body.and_then(|handle| bodies.get(handle));
        body.map_or(Vec3::ZERO, |body| {
            from_vector(body.velocity_at_point(position))
        })
    };
    let approach = velocity(manifold.data.rigid_body1) - velocity(manifold.data.rigid_body2);
    Some(Impact {
        position: from_vector(position),
        speed: approach.dot(from_vector(manifold.data.normal)).max(0.0),
    })
}

// Rapier uses a different version of glam than we do.

fn vector(v: Vec3) -> rapier::Vector {
    rapier::Vector::from_array(v.to_array())
}

fn from_vector(v: rapier::Vector) -> Vec3 {
    Vec3::from_array(v.to_array())
}

fn pose(transform: &Transform) -> rapier::Pose {
    let rotation = transform.rotation.normalize().to_array();
    rapier::Pose::from_parts(
        vector(transform.translation),
        rapier::Rotation::from_array(rotation),
    )
}
