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
//! A body can consist of several parts. Colliders of its [children](crate::hierarchy)
//! belong to it, unless they have a [`RigidBody`] of their own. For example, a table is
//! an entity with a [`RigidBody`], whose children are the top and the legs. In a
//! [`Collision`] or [`RayHit`], the entity is the part that was hit, and everything
//! that expects a body also accepts one of its parts.
//!
//! A [`Joint`] connects a body to something else, such as a door to its frame. A [`Rope`] ties
//! it to something.
//!
//! Units are meters, kilograms and seconds. The simulation itself is done by
//! [rapier](https://rapier.rs), which is not part of the interface.

#[cfg(test)]
mod hanging_tests;
mod joint;
mod past;
mod rope;
mod shape;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap},
    mem,
    sync::{Arc, Mutex, PoisonError},
};

use glam::{Quat, Vec3};
use l2_ecs::{Commands, Component, Entity, With, Without, World};
use l2_render::{MaterialHandle, Solid};
use rapier3d::prelude as rapier;
use serde::{Deserialize, Serialize};

pub use joint::{Anchor, Goal, Joint, JointKind, Motor, Rest};
pub use rope::{Rope, RopeEnd, RopeHit};
pub(crate) use rope::{Tie, Ties, bones as rope_bones, is_rope, tube as rope_tube};
pub use shape::{Geometry, Shape};

use joint::Joints;
use past::Past;
use rope::Ropes;

use crate::{
    PreviousTransform, Transform,
    character::{CharacterController, Characters, is_character},
    components::Drawn,
    hierarchy::{Parent, lineage, local_transform, origin, place_in_parent, world_transform},
    ragdoll::{BodyPart, Hooks, Ragdoll, Ragdolls, is_body_part},
};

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
    /// Whether people see through it, like glass. See [`Physics::is_clear`].
    pub see_through: bool,
    /// How much of the sound that hits it is gone, from 0 (marble) to 1 (thick curtains).
    /// Plaster has about 0.1. See [`Acoustics`](crate::Acoustics).
    pub absorption: f32,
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
            see_through: false,
            absorption: 0.1,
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

/// Lets an entity with a [`Collider`], or with children that have one, move. Such
/// entities are given a [`PreviousTransform`], so that they are drawn smoothly.
///
/// If the entity has a [`Parent`] itself, it still moves along when the parent does.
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
/// changing it changes the movement. This is relative to the world, even for children.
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
    /// What was hit, if the entity is a [`Ragdoll`].
    pub body_part: Option<BodyPart>,
}

/// The simulated copy of every [`Collider`] and [`RigidBody`].
pub struct Physics {
    /// Acceleration of all dynamic bodies, in m/s².
    pub gravity: Vec3,
    simulation: rapier::PhysicsWorld,
    /// Ordered, so that the same game gives the same result on every run.
    bodies: Bodies,
    parts: BTreeMap<Entity, Part>,
    entities: HashMap<rapier::ColliderHandle, Entity>,
    ragdolls: Ragdolls,
    characters: Characters,
    joints: Joints,
    ropes: Ropes,
    /// Never moves, and is not solid.
    ground: rapier::RigidBodyHandle,
    impulses: Vec<Impulse>,
    collisions: Vec<Collision>,
    steps: u64,
    /// Where people were.
    past: Past,
}

type Bodies = BTreeMap<Entity, Body>;

/// An entity's body, with the component values it was last synchronized to. Any
/// difference from the current components was made by the game.
struct Body {
    handle: rapier::RigidBodyHandle,
    /// In the world. The scale is not that of the body, but of its parts.
    transform: Transform,
    velocity: Velocity,
    rigid_body: Option<RigidBody>,
    asleep: bool,
    /// Whether any of its parts are usable. The body is disabled otherwise.
    usable: bool,
    /// The parts are different from the last step.
    reshaped: bool,
    /// The last step in which a part belonged to it.
    seen: u64,
}

/// An entity's collider, like [`Body`].
struct Part {
    handle: rapier::ColliderHandle,
    /// The entity itself or one of its parents.
    body: Entity,
    collider: Collider,
    /// What the collider's geometry contained.
    geometry: Option<Arc<shape::Data>>,
    /// Relative to the body, which has no scale.
    placement: Transform,
    dynamic: bool,
    /// Whether the shape makes sense.
    usable: bool,
    /// The last step in which the entity had all required components.
    seen: u64,
}

/// The components of a body.
#[derive(Clone, Copy)]
struct BodyComponents {
    entity: Entity,
    /// In the world.
    transform: Transform,
    rigid_body: Option<RigidBody>,
    velocity: Option<Velocity>,
    /// What to put into a [`PreviousTransform`], if that is missing.
    missing_previous: Option<Transform>,
}

struct Impulse {
    entity: Entity,
    impulse: Vec3,
    /// The center of mass if `None`.
    point: Option<Vec3>,
}

impl Default for Physics {
    fn default() -> Self {
        Self::new()
    }
}

impl Physics {
    pub fn new() -> Self {
        let mut simulation = rapier::PhysicsWorld::new();
        let ground = simulation.insert_body(rapier::RigidBodyBuilder::fixed());
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
            simulation,
            ground,
            joints: Joints::default(),
            ropes: Ropes::default(),
            bodies: BTreeMap::new(),
            parts: BTreeMap::new(),
            entities: HashMap::new(),
            ragdolls: Ragdolls::default(),
            characters: Characters::default(),
            impulses: Vec::new(),
            collisions: Vec::new(),
            steps: 0,
            past: Past::default(),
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

    /// How far a [hinge](JointKind::Hinge) is turned, in degrees, or a
    /// [slider](JointKind::Slider) is moved, in meters. `None` for everything else and before
    /// the first step.
    pub fn joint_position(&self, entity: Entity) -> Option<f32> {
        self.joints.position(entity, &self.simulation)
    }

    /// Entities whose [`Joint`] or [`Rope`] had to hold more than its strength in the latest
    /// step. Such an entity has lost its [`Joint`]. A broken rope hangs in two pieces.
    pub fn broken(&self) -> impl Iterator<Item = Entity> {
        let broken = self.joints.broken().iter().chain(self.ropes.broken());
        broken.copied()
    }

    /// Finds the first [`Rope`] along a ray, which may miss it by `margin` in meters. This does
    /// not look for anything that is in the way.
    pub fn find_rope(
        &self,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        margin: f32,
    ) -> Option<RopeHit> {
        let direction = direction.try_normalize()?;
        self.ropes.find(origin, direction, max_distance, margin)
    }

    /// Cuts the [`Rope`] of an entity where it is closest to a point in the world. Both pieces
    /// stay, until the component is removed or changed. From then on, it describes what the
    /// entity still has: a [loose](RopeEnd::Loose) rope that is shorter. Returns whether there
    /// was a rope.
    pub fn cut_rope(&mut self, entity: Entity, point: Vec3) -> bool {
        self.ropes.cut(entity, point, &mut self.simulation)
    }

    /// See [`Ropes::drawn`].
    pub(crate) fn drawn_ropes(
        &self,
        alpha: f32,
    ) -> impl Iterator<Item = (f32, MaterialHandle, Vec<Vec3>)> {
        self.ropes.drawn(alpha)
    }

    /// The mass of a dynamic body or [`Ragdoll`] in kilograms. `None` for other entities
    /// and before the first step.
    pub fn mass(&self, entity: Entity) -> Option<f32> {
        if let Some(mass) = self.ragdolls.mass(entity) {
            return Some(mass);
        }
        let body = &self.simulation.bodies[self.body(entity)?.handle];
        body.is_dynamic().then(|| body.mass())
    }

    #[cfg(test)]
    pub(crate) fn doll(&self, entity: Entity) -> &crate::ragdoll::Doll {
        self.ragdolls.doll(entity)
    }

    /// How many bodies are simulated, without the one that things are fixed to.
    #[cfg(test)]
    pub(crate) fn body_count(&self) -> usize {
        self.simulation.bodies.len() - 1
    }

    pub(crate) fn simulation(&self) -> &rapier::PhysicsWorld {
        &self.simulation
    }

    /// The body that an entity is, or is a part of.
    fn body(&self, entity: Entity) -> Option<&Body> {
        let part = self.parts.get(&entity);
        self.bodies.get(&part.map_or(entity, |part| part.body))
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
        let accept = |handle, collider: &rapier::Collider| {
            !is_rope(collider) && accept(self.entities[&handle])
        };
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
            body_part: self.ragdolls.part(&self.simulation.colliders[handle]),
        })
    }

    /// Whether one can see from one point to the other. People do not hide anything, nor
    /// does what is [see-through](Collider::see_through).
    pub fn is_clear(&self, from: Vec3, to: Vec3) -> bool {
        let Some(direction) = (to - from).try_normalize() else {
            return true;
        };
        let accept = |_, collider: &rapier::Collider| {
            collider.user_data != SEE_THROUGH && !is_person(collider) && !is_rope(collider)
        };
        let filter = rapier::QueryFilter::new()
            .exclude_sensors()
            .predicate(&accept);
        let ray = rapier::Ray::new(vector(from), vector(direction));
        let hit = self
            .simulation
            .cast_ray(&ray, from.distance(to), true, filter);
        hit.is_none()
    }

    /// Like [`raycast`](Self::raycast) for sound, which people do not stop.
    pub(crate) fn sound_ray(&self, from: Vec3, direction: Vec3, reach: f32) -> Option<RayHit> {
        let accept = |_, collider: &rapier::Collider| !is_person(collider) && !is_rope(collider);
        let filter = rapier::QueryFilter::new()
            .exclude_sensors()
            .predicate(&accept);
        let ray = rapier::Ray::new(vector(from), vector(direction));
        let (handle, hit) = self
            .simulation
            .cast_ray_and_get_normal(&ray, reach, true, filter)?;
        Some(RayHit {
            entity: self.entities[&handle],
            point: from + direction * hit.time_of_impact,
            normal: from_vector(hit.normal),
            distance: hit.time_of_impact,
            body_part: None,
        })
    }

    /// From where the first thing between a listener and a sound begins to where the last
    /// one ends, in meters. 0 if there is nothing. What the sound itself is in does not
    /// count, since that is probably what makes it.
    pub(crate) fn thickness_between(&self, listener: Vec3, sound: Vec3) -> f32 {
        let accept = |_, collider: &rapier::Collider| !is_person(collider) && !is_rope(collider);
        let filter = rapier::QueryFilter::new()
            .exclude_sensors()
            .predicate(&accept);
        let cast = |from: Vec3, to: Vec3, solid: bool| {
            let direction = (to - from).try_normalize()?;
            let ray = rapier::Ray::new(vector(from), vector(direction));
            let hit = self
                .simulation
                .cast_ray(&ray, from.distance(to), solid, filter);
            hit.map(|(_, distance)| distance)
        };
        let mut sound = sound;
        let Some(mut end) = cast(sound, listener, true) else {
            return 0.0;
        };
        if end == 0.0 {
            // Start where it leaves what it is in.
            let Some(exit) = cast(sound, listener, false) else {
                return 0.0;
            };
            sound += (listener - sound).normalize() * (exit + 1e-3);
            let Some(next) = cast(sound, listener, true) else {
                return 0.0;
            };
            end = next;
        }
        let start = cast(listener, sound, false).unwrap_or(0.0);
        (listener.distance(sound) - start - end).max(0.0)
    }

    /// The name of the bone in the model of a [`Ragdoll`] that moves a part of its body. Use
    /// it to [attach](crate::hierarchy::attach_to_bone) something to that part. `None` before
    /// the first step, and for other entities.
    pub fn bone(&self, entity: Entity, part: BodyPart) -> Option<&str> {
        self.ragdolls.bone(entity, part)
    }

    /// Adds a simple version of everything solid, for effects. `dt` is the length of a step.
    pub(crate) fn add_solids(&self, drawn: &Drawn, alpha: f32, dt: f32, solids: &mut Vec<Solid>) {
        // The upper bits of an entity count how often its place was used again. Nobody will
        // miss the last few of them.
        let id = |entity: Entity, part: usize| entity.to_bits() << 5 | part as u64;
        for (entity, part) in &self.parts {
            let collider = &self.simulation.colliders[part.handle];
            let body = self.bodies.get(&part.body).filter(|body| body.usable);
            let (Some(body), true, false) = (body, part.usable, collider.is_sensor()) else {
                continue;
            };
            let Some((shape, center)) = shape::simplify(collider.shape()) else {
                continue;
            };
            let Some(place) = drawn.place(part.body) else {
                continue;
            };
            let place = rapier::Pose::from_parts(vector(place.translation), rotation(&place));
            let local = collider.position_wrt_parent().copied().unwrap_or_default();
            let pose = place * local * center;
            let body = &self.simulation.bodies[body.handle];
            let position = from_vector(pose.translation);
            let arm = position - from_vector(body.center_of_mass());
            let spin = from_vector(body.angvel());
            solids.push(Solid {
                id: id(*entity, 0),
                shape,
                position,
                rotation: Quat::from_array(pose.rotation.to_array()),
                velocity: from_vector(body.linvel()) + spin.cross(arm),
                spin,
            });
        }
        self.ragdolls.add_solids(alpha, dt, id, solids);
    }

    /// Advances the simulation by `dt` seconds. The engine does this after every
    /// fixed update. It is only public for tests that run without a window.
    pub fn step(&mut self, world: &mut World, dt: f32) {
        self.steps += 1;
        self.ragdolls
            .read(world, &mut self.simulation, &mut self.entities);
        self.read_components(world);
        self.remove_missing();
        self.finish_bodies();
        let simulation = &mut self.simulation;
        self.joints
            .read(world, &self.bodies, simulation, self.ground);
        self.ropes
            .read(world, &self.bodies, simulation, self.ground, self.gravity);
        self.push();

        let events = Events::default();
        let gravity = vector(self.gravity);
        if self.simulation.gravity != gravity {
            self.simulation.gravity = gravity;
            self.simulation.wake_up_all(true);
        }
        self.simulation.integration_parameters.dt = dt;
        let gravity = self.gravity.y;
        let bumps =
            self.characters
                .step(world, &mut self.simulation, &mut self.entities, gravity, dt);
        for (entity, impulse, point) in bumps {
            self.ragdolls.push(entity, impulse, Some(point));
        }
        self.ragdolls.act(world, &mut self.simulation, dt);
        let hooks = Hooks {
            ties: self.ropes.ties(),
            jointed: self.joints.bodies(&self.simulation),
        };
        self.simulation.step_with_events(&hooks, &events);

        self.store_collisions(events);
        self.write_components(world);
        self.joints.write(world, &mut self.simulation, dt);
        self.ropes.write(&mut self.simulation, dt);
        self.ragdolls.write(world, &self.simulation);
        self.past.store(&self.ragdolls, &self.simulation, dt);
    }

    /// Forgets everything that was moving, and starts again with what is in the world, without
    /// any time passing.
    pub(crate) fn restart(&mut self, world: &mut World) {
        *self = Self {
            gravity: self.gravity,
            past: mem::take(&mut self.past).emptied(),
            ..Self::new()
        };
        self.ragdolls
            .read(world, &mut self.simulation, &mut self.entities);
        self.read_components(world);
        self.finish_bodies();
        let simulation = &mut self.simulation;
        self.joints
            .read(world, &self.bodies, simulation, self.ground);
        self.ropes
            .read(world, &self.bodies, simulation, self.ground, self.gravity);
    }

    /// Brings the simulation up to date with changes made by the game.
    fn read_components(&mut self, world: &mut World) {
        let mut commands = Commands::new();
        type Solid<'a> = (
            Entity,
            &'a Collider,
            &'a Transform,
            Option<&'a Parent>,
            Option<&'a RigidBody>,
            Option<&'a Velocity>,
            Option<&'a PreviousTransform>,
        );
        type Rigid = (Without<Ragdoll>, Without<CharacterController>);
        let mut query = world.query_filtered::<Solid, Rigid>();
        let mut statics_changed = false;
        for (entity, collider, transform, parent, rigid_body, velocity, previous) in query.iter() {
            let (components, placement) = if parent.is_some() {
                match find_body(world, entity) {
                    Some(found) => found,
                    None => continue,
                }
            } else {
                // The same, but much faster, since most entities have no parent.
                let missing = rigid_body.is_some() && previous.is_none();
                let components = BodyComponents {
                    entity,
                    transform: *transform,
                    rigid_body: rigid_body.copied(),
                    velocity: velocity.copied(),
                    missing_previous: missing.then_some(*transform),
                };
                (components, scale_only(transform))
            };
            let owner = components.entity;

            let simulation = &mut self.simulation;
            let body = self.bodies.entry(owner).or_insert_with(|| {
                let place = pose(&components.transform);
                let new = rapier::RigidBodyBuilder::fixed().pose(place);
                Body::new(simulation.insert_body(new), components.transform)
            });
            if body.seen != self.steps {
                statics_changed |= body.update(&components, self.steps, simulation);
                if let Some(transform) = components.missing_previous {
                    commands.insert(owner, PreviousTransform(transform));
                }
            }

            let mut is_new = false;
            let handle = body.handle;
            let mut create = || {
                is_new = true;
                // `configure` fills in the rest.
                let new = rapier::ColliderBuilder::ball(1.0)
                    .active_events(rapier::ActiveEvents::COLLISION_EVENTS);
                let handle = simulation.insert_collider(new, Some(handle));
                self.entities.insert(handle, entity);
                Part {
                    handle,
                    body: owner,
                    collider: collider.clone(),
                    geometry: None,
                    placement,
                    dynamic: false,
                    usable: false,
                    seen: 0,
                }
            };
            let part = self.parts.entry(entity).or_insert_with(&mut create);
            if part.body != owner {
                // It has become a part of something else.
                let old = mem::replace(part, create());
                self.simulation.remove_collider(old.handle);
            }
            part.seen = self.steps;

            let geometry = collider.shape.geometry().map(Geometry::data);
            let dynamic = components.is_dynamic();
            let changed = is_new
                || part.collider != *collider
                || part.geometry.as_ref().map(Arc::as_ptr) != geometry.as_ref().map(Arc::as_ptr)
                || part.placement != placement
                || part.dynamic != dynamic;
            if changed {
                part.collider = collider.clone();
                part.geometry = geometry;
                part.placement = placement;
                part.dynamic = dynamic;
                let simulated = &mut self.simulation.colliders[part.handle];
                let result = part.configure(simulated);
                part.usable = result.is_ok();
                simulated.set_enabled(part.usable);
                if let Err(reason) = result {
                    log::error!("entity {entity:?} is left out of the physics: {reason}");
                }
                body.reshaped = true;
                statics_changed |= components.rigid_body.is_none() && !is_new;
            }
            body.usable |= part.usable;
        }
        drop(query);
        commands.apply(world);

        if statics_changed {
            // Something may have been resting on it.
            self.simulation.wake_up_all(true);
        }
    }

    /// Removes what belongs to entities that were despawned or lost a component.
    fn remove_missing(&mut self) {
        let simulation = &mut self.simulation;
        self.parts.retain(|_, part| {
            let keep = part.seen == self.steps;
            if !keep {
                simulation.remove_collider(part.handle);
                if let Some(body) = self.bodies.get_mut(&part.body) {
                    body.reshaped = true;
                }
            }
            keep
        });
        self.bodies.retain(|_, body| {
            let keep = body.seen == self.steps;
            if !keep {
                simulation.remove_body(body.handle);
            }
            keep
        });
    }

    /// Applies changes to the parts of bodies.
    fn finish_bodies(&mut self) {
        for body in self.bodies.values_mut() {
            if mem::take(&mut body.reshaped) {
                let simulated = &mut self.simulation.bodies[body.handle];
                simulated.set_enabled(body.usable);
                // The next step would do this too, but impulses need the mass before that.
                simulated.recompute_mass_properties_from_colliders(&self.simulation.colliders);
            }
        }
    }

    fn push(&mut self) {
        for push in mem::take(&mut self.impulses) {
            if self.ragdolls.contains(push.entity) {
                self.ragdolls.push(push.entity, push.impulse, push.point);
                continue;
            }
            let Some(handle) = self.body(push.entity).map(|body| body.handle) else {
                continue;
            };
            let body = &mut self.simulation.bodies[handle];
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
        for (event, impact) in &events {
            let colliders = [event.collider1(), event.collider2()];
            // Ropes are not in there. They touch things all the time.
            let entities = colliders.map(|handle| self.entities.get(&handle).copied());
            let [Some(first), Some(second)] = entities else {
                continue;
            };
            let entities = [first, second];
            if entities[0] == entities[1] {
                // Someone who touches themselves.
                continue;
            }
            self.collisions.push(Collision {
                entities,
                started: event.started(),
                sensor: event.sensor(),
                impact: impact.as_ref().map(|(impact, _)| *impact),
            });
            let Some((impact, momentum)) = impact else {
                continue;
            };
            for (i, sign) in [(0, -1.0), (1, 1.0)] {
                self.ragdolls.feel(
                    entities[i],
                    colliders[i],
                    impact.position,
                    *momentum * sign,
                    &self.simulation,
                );
            }
        }
        // Only now, because events can mention colliders that were just removed.
        let colliders = &self.simulation.colliders;
        self.entities
            .retain(|handle, _| colliders.contains(*handle));
    }

    /// Copies the new state of dynamic bodies to their entities.
    fn write_components(&mut self, world: &World) {
        type Moving<'a> = (Entity, &'a mut Transform, Option<&'a mut Velocity>);
        let mut query = world.query_filtered::<Moving, (With<RigidBody>, Without<Parent>)>();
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

            body.read_simulated(simulated);
            *transform = body.transform;
            if let Some(velocity) = velocity {
                *velocity = body.velocity;
            }
        }
        drop(query);

        // What has a parent is relative to it, so the parents come first.
        let mut query = world.query_filtered::<Entity, (With<RigidBody>, With<Parent>)>();
        let children = query
            .iter()
            .map(|entity| (lineage(world, entity).count(), entity));
        let mut children: Vec<_> = children.collect();
        drop(query);
        children.sort();
        for (_, entity) in children {
            let Some(body) = self.bodies.get_mut(&entity) else {
                continue;
            };
            let simulated = &self.simulation.bodies[body.handle];
            // Even if it is at rest, its parent may have moved.
            if !simulated.is_dynamic() || !simulated.is_enabled() {
                continue;
            }
            let Some(origin) = origin(world, entity) else {
                continue;
            };
            body.read_simulated(simulated);
            let local = body.transform.relative_to(&origin);
            if let Some(mut transform) = world.get_mut::<Transform>(entity) {
                transform.translation = local.translation;
                transform.rotation = local.rotation;
            }
            if let Some(mut velocity) = world.get_mut::<Velocity>(entity) {
                *velocity = body.velocity;
            }
            // Rounding makes this a little different. It must not look like a change
            // in the next step.
            if let Some(transform) = world_transform(world, entity) {
                body.transform = transform;
            }
        }
    }
}

impl BodyComponents {
    fn is_dynamic(&self) -> bool {
        self.rigid_body
            .is_some_and(|body| body.kind == BodyKind::Dynamic)
    }
}

impl Body {
    fn new(handle: rapier::RigidBodyHandle, transform: Transform) -> Self {
        Self {
            handle,
            transform,
            velocity: Velocity::default(),
            rigid_body: None,
            asleep: false,
            usable: false,
            reshaped: true,
            seen: 0,
        }
    }

    /// Applies the components of the body, but not of its parts. Returns whether it is
    /// one that stands still and was changed anyway.
    fn update(
        &mut self,
        components: &BodyComponents,
        step: u64,
        simulation: &mut rapier::PhysicsWorld,
    ) -> bool {
        let BodyComponents {
            transform,
            rigid_body,
            velocity,
            ..
        } = *components;
        let is_new = self.seen == 0;
        self.seen = step;
        self.usable = false;
        let simulated = &mut simulation.bodies[self.handle];

        let changed = self.rigid_body != rigid_body;
        if changed {
            self.rigid_body = rigid_body;
            configure_body(simulated, rigid_body);
            self.reshaped = true;
        }
        let moved = (self.transform.translation, self.transform.rotation)
            != (transform.translation, transform.rotation);
        if moved {
            if simulated.is_kinematic() {
                simulated.set_next_kinematic_position(pose(&transform));
            } else {
                simulated.set_position(pose(&transform), true);
            }
        }
        self.transform = transform;

        if let Some(velocity) = velocity
            && velocity != self.velocity
            && simulated.is_dynamic()
        {
            simulated.set_linvel(vector(velocity.linear), true);
            simulated.set_angvel(vector(velocity.angular), true);
            self.velocity = velocity;
        }
        rigid_body.is_none() && !is_new && (moved || changed)
    }

    /// The scale stays as it is.
    fn read_simulated(&mut self, simulated: &rapier::RigidBody) {
        self.transform.translation = from_vector(simulated.translation());
        self.transform.rotation = Quat::from_array(simulated.rotation().to_array());
        self.velocity = Velocity {
            linear: from_vector(simulated.linvel()),
            angular: from_vector(simulated.angvel()),
        };
    }
}

/// Marks colliders in the physics that do not block the view. People have larger numbers.
const SEE_THROUGH: u128 = 1;

/// Whether a collider is someone, or a part of someone.
pub(crate) fn is_person(collider: &rapier::Collider) -> bool {
    is_character(collider) || is_body_part(collider)
}

/// Finds the body that a collider belongs to, and the place of the collider relative to
/// it. `None` if the entity is not in the world, because a parent is missing.
fn find_body(world: &World, entity: Entity) -> Option<(BodyComponents, Transform)> {
    let rigid_body = |entity| world.get::<RigidBody>(entity).map(|body| *body);
    let owner = lineage(world, entity).find(|entity| rigid_body(*entity).is_some());
    let owner = owner.unwrap_or(entity);
    let transform = world_transform(world, owner)?;
    let has_previous = world.get::<PreviousTransform>(owner).is_some();
    let missing = rigid_body(owner).is_some() && !has_previous;
    let components = BodyComponents {
        entity: owner,
        transform,
        rigid_body: rigid_body(owner),
        velocity: world.get::<Velocity>(owner).map(|velocity| *velocity),
        missing_previous: missing.then(|| local_transform(world, owner)),
    };
    let below = lineage(world, entity).take_while(|e| *e != owner);
    let below: Vec<_> = below.map(|entity| place_in_parent(world, entity)).collect();
    let placement = below
        .into_iter()
        .rev()
        .fold(scale_only(&transform), |place, part| place * part);
    Some((components, placement))
}

/// Where the collider of a body is relative to the body. The body itself does not have a
/// scale, so its parts do.
fn scale_only(transform: &Transform) -> Transform {
    Transform {
        scale: transform.scale,
        ..Default::default()
    }
}

fn configure_body(simulated: &mut rapier::RigidBody, settings: Option<RigidBody>) {
    let kind = match settings.map(|body| body.kind) {
        None => rapier::RigidBodyType::Fixed,
        Some(BodyKind::Dynamic) => rapier::RigidBodyType::Dynamic,
        Some(BodyKind::Kinematic) => rapier::RigidBodyType::KinematicPositionBased,
    };
    simulated.set_body_type(kind, true);
    if let Some(settings) = settings {
        simulated.set_gravity_scale(settings.gravity_scale, true);
        simulated.set_linear_damping(settings.linear_damping);
        simulated.set_angular_damping(settings.angular_damping);
        simulated.lock_rotations(settings.lock_rotation, true);
        simulated.enable_ccd(settings.continuous);
    }
}

impl Part {
    /// Explains why if the settings are unusable.
    fn configure(&self, simulated: &mut rapier::Collider) -> Result<(), &'static str> {
        let collider = &self.collider;
        let shape = collider.shape.build(self.placement.scale, self.dynamic)?;
        simulated.set_shape(shape);
        let place = self.placement * Transform::from_translation(collider.offset);
        simulated.set_position_wrt_parent(pose(&place));
        simulated.set_friction(collider.friction);
        simulated.set_restitution(collider.bounciness);
        simulated.set_density(collider.density);
        simulated.set_sensor(collider.sensor);
        simulated.user_data = match collider.see_through {
            true => SEE_THROUGH,
            false => 0,
        };
        // Nothing can push a kinematic body, so by default rapier does not check it
        // against walls. Sensors should still notice it.
        let mut pairs = rapier::ActiveCollisionTypes::default();
        if collider.sensor {
            pairs |= rapier::ActiveCollisionTypes::KINEMATIC_FIXED
                | rapier::ActiveCollisionTypes::KINEMATIC_KINEMATIC;
        }
        simulated.set_active_collision_types(pairs);
        Ok(())
    }
}

/// Collects what happens during a step.
#[derive(Default)]
struct Events(Mutex<Vec<(rapier::CollisionEvent, Option<(Impact, Vec3)>)>>);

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

/// Also returns the momentum that the first body gives to the second, roughly. This is
/// called before the collision changes any velocities.
fn impact(
    bodies: &rapier::RigidBodySet,
    colliders: &rapier::ColliderSet,
    pair: &rapier::ContactPair,
) -> Option<(Impact, Vec3)> {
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
    let normal = from_vector(manifold.data.normal);
    let impact = Impact {
        position: from_vector(position),
        speed: approach.dot(normal).max(0.0),
    };
    // What stands still, such as the ground, does not hurt anyone who only steps on it.
    let mass = |body: Option<rapier::RigidBodyHandle>| {
        let body = body.and_then(|handle| bodies.get(handle));
        let body = body.filter(|body| body.is_dynamic());
        body.map_or(0.0, |body| body.mass())
    };
    let lighter = mass(manifold.data.rigid_body1).min(mass(manifold.data.rigid_body2));
    Some((impact, normal * impact.speed * lighter))
}

// Rapier uses a different version of glam than we do.

pub(crate) fn vector(v: Vec3) -> rapier::Vector {
    rapier::Vector::from_array(v.to_array())
}

pub(crate) fn from_vector(v: rapier::Vector) -> Vec3 {
    Vec3::from_array(v.to_array())
}

fn pose(transform: &Transform) -> rapier::Pose {
    rapier::Pose::from_parts(vector(transform.translation), rotation(transform))
}

fn rotation(transform: &Transform) -> rapier::Rotation {
    rapier::Rotation::from_array(transform.rotation.normalize().to_array())
}
