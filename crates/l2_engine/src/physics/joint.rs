//! Doors, wheels, drawers and everything else that hangs on something.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use glam::{Quat, Vec3};
use l2_ecs::{Component, Entity, World};
use rapier3d::prelude as rapier;
use serde::{Deserialize, Serialize};

use super::{Bodies, from_vector, vector};
use crate::{
    Transform,
    hierarchy::{Parent, lineage, local_transform, origin},
    scene::Name,
};

/// Connects an entity to what it hangs on. For example, this is a door that falls shut:
///
/// ```
/// use l2_engine::math::Vec3;
/// use l2_engine::physics::{Joint, JointKind, Motor};
///
/// // It is 1 m wide and has the hinge on its left.
/// let door = Joint {
///     at: Vec3::X * -0.5,
///     motor: Some(Motor::to_position(0.0, 15.0)),
///     ..Joint::new(JointKind::Hinge {
///         axis: Vec3::Y,
///         range: (-100.0, 100.0),
///     })
/// };
/// ```
///
/// The entity needs a [`Collider`](super::Collider), and usually has a dynamic
/// [`RigidBody`](super::RigidBody). Place it where it is when the joint is at 0, such as a
/// door that is closed. To move the joint itself, change the entity's [`Transform`].
///
/// An entity has only one joint. To hold something at both ends, such as the last plank of a
/// bridge, give the thing at the other end a joint to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Joint {
    /// What the entity is connected to.
    pub to: Anchor,
    /// Where the joint is, in the entity's local space.
    pub at: Vec3,
    pub kind: JointKind,
    /// Moves a [hinge](JointKind::Hinge) or [slider](JointKind::Slider) on its own.
    pub motor: Option<Motor>,
    /// The joint breaks if it has to hold more than this force, in newtons. Holding a
    /// kilogram takes about 10. See [`Physics::broken`](super::Physics::broken).
    pub strength: f32,
    /// Whether the two things that it connects can touch each other.
    pub collides: bool,
    /// Where the entity is relative to what it is connected to when the joint is at 0. Leave
    /// this empty; the physics fill it in, so that a saved door still knows where it closes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rest: Option<Rest>,
}

impl Component for Joint {}

/// What something is connected to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Anchor {
    /// The nearest [`Parent`](crate::hierarchy::Parent) that has a
    /// [`RigidBody`](super::RigidBody). Without one, the place where it is.
    #[default]
    Parent,
    /// The entity with this [`Name`], which must have a [`Collider`](super::Collider). If
    /// several have it, those with the same parent come first.
    Named(String),
    /// Files cannot contain this.
    #[serde(skip)]
    Entity(Entity),
}

/// How the two sides of a [`Joint`] can move relative to each other. Axes are in the local
/// space of the joint's entity. Angles are in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum JointKind {
    /// Not at all.
    #[default]
    Fixed,
    /// Turns around an axis, like a door or a wheel.
    Hinge {
        axis: Vec3,
        /// How far it can turn from where it was placed, from at least -180 to at most 180.
        /// With both of these, it turns freely.
        #[serde(default = "full_circle")]
        range: (f32, f32),
    },
    /// Moves along an axis, like a drawer or a lift.
    Slider {
        axis: Vec3,
        /// In meters.
        #[serde(default = "endless")]
        range: (f32, f32),
    },
    /// Turns in every direction, like a link of a chain.
    Ball,
}

fn full_circle() -> (f32, f32) {
    (-180.0, 180.0)
}

fn endless() -> (f32, f32) {
    (f32::NEG_INFINITY, f32::INFINITY)
}

/// Moves a [`Joint`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Motor {
    pub goal: Goal,
    /// It cannot push harder than this, in N, or in N·m for a hinge. Opening a door takes
    /// about 10.
    pub force: f32,
    /// About how many seconds it takes to get to a [position](Goal::Position), if it is
    /// strong enough.
    #[serde(default = "one")]
    pub time: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Goal {
    /// In degrees or meters.
    Position(f32),
    /// Per second. A weak motor with a speed of 0 acts like friction.
    Speed(f32),
}

/// See [`Joint::rest`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rest {
    pub translation: Vec3,
    pub rotation: Quat,
}

impl Default for Joint {
    fn default() -> Self {
        Self::new(JointKind::default())
    }
}

impl Joint {
    /// A joint in the middle of the entity that never breaks.
    pub fn new(kind: JointKind) -> Self {
        Self {
            to: Anchor::Parent,
            at: Vec3::ZERO,
            kind,
            motor: None,
            strength: f32::INFINITY,
            collides: false,
            rest: None,
        }
    }
}

impl Motor {
    /// Moves to an angle in degrees, or a distance in meters, within about a second.
    pub fn to_position(position: f32, force: f32) -> Self {
        Self {
            goal: Goal::Position(position),
            force,
            time: 1.0,
        }
    }

    /// Keeps moving, in degrees or meters per second.
    pub fn with_speed(speed: f32, force: f32) -> Self {
        Self {
            goal: Goal::Speed(speed),
            force,
            time: 1.0,
        }
    }
}

impl JointKind {
    /// The direction in which a motor moves it, in the space of a body.
    fn axis(&self) -> Option<Vec3> {
        match self {
            Self::Hinge { axis, .. } | Self::Slider { axis, .. } => axis.try_normalize(),
            _ => None,
        }
    }

    fn is_sensible(&self) -> bool {
        match *self {
            Self::Hinge { range, .. } | Self::Slider { range, .. } => {
                self.axis().is_some() && range.0 <= range.1
            }
            Self::Fixed | Self::Ball => true,
        }
    }

    /// `frames` are the place of the joint in both bodies, with its axis along +X. `inertia`
    /// is what a motor has to move, see [`inertia`].
    fn build(
        &self,
        motor: Option<Motor>,
        inertia: f32,
        frames: [rapier::Pose; 2],
    ) -> rapier::GenericJoint {
        use rapier::{JointAxesMask as Mask, JointAxis as Axis};
        /// Fast enough to follow, without shaking.
        const GRIP: f32 = 1000.0;

        let locked = match self {
            Self::Fixed => Mask::LOCKED_FIXED_AXES,
            Self::Hinge { .. } => Mask::LOCKED_REVOLUTE_AXES,
            Self::Slider { .. } => Mask::LOCKED_PRISMATIC_AXES,
            Self::Ball => Mask::LOCKED_SPHERICAL_AXES,
        };
        let mut joint = rapier::GenericJoint::new(locked);
        joint.set_local_frame1(frames[0]);
        joint.set_local_frame2(frames[1]);
        // Its axis, and how many of the simulation's units one of ours is.
        let (axis, unit) = match *self {
            Self::Hinge { range, .. } => {
                if range.0 > -180.0 || range.1 < 180.0 {
                    let limits = [range.0, range.1].map(f32::to_radians);
                    joint.set_limits(Axis::AngX, limits);
                }
                (Axis::AngX, 1_f32.to_radians())
            }
            Self::Slider { range, .. } => {
                if range != endless() {
                    let limits = [range.0, range.1].map(|limit| limit.clamp(-1e6, 1e6));
                    joint.set_limits(Axis::LinX, limits);
                }
                (Axis::LinX, 1.0)
            }
            Self::Fixed | Self::Ball => return joint,
        };
        if let Some(motor) = motor {
            joint.set_motor_model(axis, rapier::MotorModel::ForceBased);
            match motor.goal {
                Goal::Position(position) => {
                    // Without friction, it would arrive without swinging past the goal.
                    let speed = 4.0 / motor.time.max(0.02);
                    let (stiffness, damping) = (inertia * speed * speed, 2.0 * inertia * speed);
                    joint.set_motor_position(axis, position * unit, stiffness, damping);
                }
                Goal::Speed(speed) => {
                    joint.set_motor_velocity(axis, speed * unit, inertia * GRIP);
                }
            }
            joint.set_motor_max_force(axis, motor.force.max(0.0));
        }
        joint
    }
}

/// The simulated copy of every [`Joint`].
#[derive(Default)]
pub(super) struct Joints {
    links: BTreeMap<Entity, Link>,
    /// Entities that something is wrong with, so that it is only reported once.
    reported: BTreeSet<Entity>,
    /// Those that broke in the latest step.
    broken: Vec<Entity>,
}

struct Link {
    /// `None` if one of the two has no body at the moment.
    handle: Option<rapier::ImpulseJointHandle>,
    /// As it was last read, with the rest filled in.
    joint: Joint,
    /// The entity's own transform after the last step. If it is something else now, the game
    /// has moved it.
    written: Transform,
    /// What it is connected to: an entity with a body, or `None` for the world.
    other: Option<Entity>,
    bodies: [rapier::RigidBodyHandle; 2],
    /// The place of the joint in the two bodies.
    frames: [rapier::Pose; 2],
    /// Of both bodies together.
    inertia: f32,
}

/// The place of a body, which has no scale.
#[derive(Clone, Copy)]
struct Place {
    translation: Vec3,
    rotation: Quat,
}

impl Place {
    const ORIGIN: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
    };

    fn of(transform: &Transform) -> Self {
        Self {
            translation: transform.translation,
            rotation: transform.rotation.normalize(),
        }
    }

    fn then(&self, rest: &Rest) -> Self {
        Self {
            translation: self.translation + self.rotation * rest.translation,
            rotation: (self.rotation * rest.rotation).normalize(),
        }
    }

    fn relative_to(&self, other: &Self) -> Rest {
        let back = other.rotation.inverse();
        Rest {
            translation: back * (self.translation - other.translation),
            rotation: (back * self.rotation).normalize(),
        }
    }

    fn pose(&self) -> rapier::Pose {
        let rotation = rapier::Rotation::from_array(self.rotation.to_array());
        rapier::Pose::from_parts(vector(self.translation), rotation)
    }
}

impl Joints {
    /// The bodies that joints hold at the moment.
    pub fn bodies(&self, simulation: &rapier::PhysicsWorld) -> HashSet<rapier::RigidBodyHandle> {
        let holds = |link: &&Link| {
            let handle = link.handle;
            handle.is_some_and(|handle| simulation.impulse_joints.contains(handle))
        };
        let links = self.links.values().filter(holds);
        links.flat_map(|link| link.bodies).collect()
    }

    pub fn broken(&self) -> &[Entity] {
        &self.broken
    }

    /// Brings the simulation up to date with the components. `ground` is a body that never
    /// moves.
    pub fn read(
        &mut self,
        world: &World,
        bodies: &Bodies,
        simulation: &mut rapier::PhysicsWorld,
        ground: rapier::RigidBodyHandle,
    ) {
        self.broken.clear();
        let mut query = world.query::<(Entity, &mut Joint)>();
        let mut found: Vec<_> = query.iter().collect();
        // So that the same game gives the same result on every run.
        found.sort_by_key(|(entity, _)| *entity);
        let present: BTreeSet<_> = found.iter().map(|(entity, _)| *entity).collect();
        self.reported.retain(|entity| present.contains(entity));
        self.links.retain(|entity, link| {
            let keep = present.contains(entity);
            if !keep {
                link.remove(simulation);
            }
            keep
        });
        for (entity, joint) in found {
            if let Err(problem) = self.connect(entity, joint, world, bodies, simulation, ground) {
                if let Some(link) = self.links.get_mut(&entity) {
                    link.remove(simulation);
                }
                if self.reported.insert(entity) {
                    log::error!("the joint of entity {entity:?} does nothing: {problem}");
                }
            } else {
                self.reported.remove(&entity);
            }
        }
    }

    fn connect(
        &mut self,
        entity: Entity,
        joint: &mut Joint,
        world: &World,
        bodies: &Bodies,
        simulation: &mut rapier::PhysicsWorld,
        ground: rapier::RigidBodyHandle,
    ) -> Result<(), &'static str> {
        if !joint.kind.is_sensible() {
            return Err("its axis or range makes no sense");
        }
        let body = bodies.get(&entity).ok_or("the entity has no collider")?;
        let local = local_transform(world, entity);
        let old = self.links.get(&entity);
        let was_moved = old.is_some_and(|link| !is_same_place(&link.written, &local));

        let known = old.filter(|link| link.joint.to == joint.to && link.handle.is_some());
        let other = match known {
            // Names and parents are only looked up once. What it hung on may be gone by now.
            Some(link) if link.other.is_none_or(|other| bodies.contains_key(&other)) => link.other,
            Some(_) => return Err("what it was connected to is gone"),
            None => find_anchor(world, bodies, entity, &joint.to)?,
        };
        let base = match other {
            Some(other) => Place::of(&bodies[&other].transform),
            None => origin(world, entity).map_or(Place::ORIGIN, |origin| Place::of(&origin)),
        };
        let place = Place::of(&body.transform);
        let rest = match (joint.rest, old) {
            _ if was_moved => place.relative_to(&base),
            (Some(rest), _) => rest,
            // The rest of the component was replaced, for example because its file was edited
            // while the door is open.
            (None, Some(link)) if link.other == other && link.handle.is_some() => {
                link.joint.rest.unwrap_or_else(|| place.relative_to(&base))
            }
            (None, _) => place.relative_to(&base),
        };
        joint.rest = Some(rest);

        let axis = joint.kind.axis().unwrap_or(Vec3::X);
        let own = Rest {
            translation: body.transform.scale * joint.at,
            rotation: Quat::from_rotation_arc(Vec3::X, axis),
        };
        let start = Place::ORIGIN.then(&rest).then(&own);
        let start = match other {
            Some(_) => start,
            // The ground is at the origin, but the parent may not be.
            None => base.then(&rest).then(&own),
        };
        let frames = [start.pose(), Place::ORIGIN.then(&own).pose()];
        let first = other.map_or(ground, |other| bodies[&other].handle);
        if first == body.handle {
            return Err("it is connected to itself");
        }
        let handles = [first, body.handle];

        let inertia = match joint.motor {
            Some(_) => inertia(simulation, handles, &joint.kind, &frames),
            None => 0.0,
        };

        let current = old.filter(|link| {
            let exists = |handle| simulation.impulse_joints.contains(handle);
            link.handle.is_some_and(exists)
                && link.joint == *joint
                && link.bodies == handles
                && link.frames == frames
                && link.inertia == inertia
        });
        if current.is_some() {
            return Ok(());
        }
        let mut data = joint.kind.build(joint.motor, inertia, frames);
        data.set_contacts_enabled(joint.collides);
        let reused = old.filter(|link| link.bodies == handles);
        let reused = reused.and_then(|link| link.handle);
        let handle = match reused.and_then(|handle| {
            let found = simulation.impulse_joints.get_mut(handle, true)?;
            found.data = data;
            Some(handle)
        }) {
            Some(handle) => handle,
            None => {
                if let Some(link) = self.links.get_mut(&entity) {
                    link.remove(simulation);
                }
                simulation.insert_impulse_joint(handles[0], handles[1], data)
            }
        };
        let link = Link {
            handle: Some(handle),
            joint: joint.clone(),
            written: local,
            other,
            bodies: handles,
            frames,
            inertia,
        };
        self.links.insert(entity, link);
        Ok(())
    }

    /// Finds joints that had to hold too much. Runs after the simulation, and after it has
    /// written the transforms.
    pub fn write(&mut self, world: &mut World, simulation: &mut rapier::PhysicsWorld, dt: f32) {
        for (entity, link) in &mut self.links {
            link.written = local_transform(world, *entity);
            let force = link
                .handle
                .map_or(0.0, |handle| force(simulation, handle, dt));
            if force > link.joint.strength {
                self.broken.push(*entity);
            }
        }
        for entity in &self.broken {
            if let Some(mut link) = self.links.remove(entity) {
                link.remove(simulation);
            }
            world.remove::<Joint>(*entity);
        }
    }

    /// See [`Physics::joint_position`](super::Physics::joint_position).
    pub fn position(&self, entity: Entity, simulation: &rapier::PhysicsWorld) -> Option<f32> {
        let link = self.links.get(&entity)?;
        link.handle?;
        let [first, second] = [0, 1].map(|i| {
            let pose = simulation.bodies.get(link.bodies[i]);
            pose.map(|body| body.position() * link.frames[i])
        });
        let (first, second) = (first?, second?);
        let turn = |pose: &rapier::Pose| Quat::from_array(pose.rotation.to_array());
        let back = turn(&first).inverse();
        match link.joint.kind {
            JointKind::Hinge { .. } => {
                let turned = back * turn(&second);
                let angle = 2.0 * turned.x.atan2(turned.w).to_degrees();
                // The same rotation has two quaternions.
                Some((angle + 180.0).rem_euclid(360.0) - 180.0)
            }
            JointKind::Slider { .. } => {
                let moved = from_vector(second.translation - first.translation);
                Some((back * moved).x)
            }
            _ => None,
        }
    }
}

impl Link {
    fn remove(&mut self, simulation: &mut rapier::PhysicsWorld) {
        if let Some(handle) = self.handle.take() {
            // It is gone already if one of the bodies is.
            simulation.remove_impulse_joint(handle);
        }
    }
}

/// How much the two bodies resist being moved by a motor, in kg, or in kg·m² for a hinge.
/// The simulation's own estimate ignores that a door does not turn around its center.
fn inertia(
    simulation: &rapier::PhysicsWorld,
    bodies: [rapier::RigidBodyHandle; 2],
    kind: &JointKind,
    frames: &[rapier::Pose; 2],
) -> f32 {
    let ease = |i: usize| {
        let body = simulation.bodies.get(bodies[i]);
        let Some(body) = body.filter(|body| body.is_dynamic() && body.mass() > 0.0) else {
            return 0.0;
        };
        if matches!(kind, JointKind::Slider { .. }) {
            return 1.0 / body.mass();
        }
        let properties = &body.mass_properties().local_mprops;
        let axis = frames[i].rotation * rapier::Vector::X;
        let principal = properties.principal_inertia_local_frame.inverse() * axis;
        let own = (properties.principal_inertia() * principal * principal).element_sum();
        let arm = from_vector(properties.local_com - frames[i].translation);
        let distance = arm.cross(from_vector(axis)).length_squared();
        1.0 / (own + body.mass() * distance)
    };
    let ease = ease(0) + ease(1);
    if ease > 0.0 { 1.0 / ease } else { 0.0 }
}

/// How hard a joint pulled in the latest step, in newtons.
pub(super) fn force(
    simulation: &rapier::PhysicsWorld,
    handle: rapier::ImpulseJointHandle,
    dt: f32,
) -> f32 {
    let joint = simulation.impulse_joints.get(handle);
    let steps = simulation.integration_parameters.num_solver_iterations;
    joint.map_or(0.0, |joint| {
        // From what holds it, what stops it, and what moves it.
        let data = &joint.data;
        let along = |i: usize| joint.impulses[i] + data.limits[i].impulse + data.motors[i].impulse;
        let impulse = Vec3::new(along(0), along(1), along(2));
        impulse.length() * steps as f32 / dt
    })
}

fn is_same_place(a: &Transform, b: &Transform) -> bool {
    a.translation == b.translation && a.rotation == b.rotation
}

/// Finds the entity whose body something is connected to. `None` is the world.
pub(super) fn find_anchor(
    world: &World,
    bodies: &Bodies,
    entity: Entity,
    anchor: &Anchor,
) -> Result<Option<Entity>, &'static str> {
    let with_body = |entity| lineage(world, entity).find(|entity| bodies.contains_key(entity));
    match anchor {
        Anchor::Parent => {
            let parent = world.get::<Parent>(entity).map(|parent| parent.0);
            let moves = |entity: &Entity| world.get::<super::RigidBody>(*entity).is_some();
            Ok(parent.and_then(|parent| {
                let parents = lineage(world, parent).filter(|e| bodies.contains_key(e));
                parents.into_iter().find(moves)
            }))
        }
        Anchor::Entity(other) => with_body(*other)
            .map(Some)
            .ok_or("what it is connected to has no collider"),
        Anchor::Named(name) => {
            let other = find_named(world, entity, name).ok_or("there is nothing with that name")?;
            with_body(other)
                .map(Some)
                .ok_or("what it is connected to has no collider")
        }
    }
}

/// The nearest entity with a name: first among those with the same parent and what belongs to
/// them, then among those with the same grandparent and so on.
fn find_named(world: &World, entity: Entity, name: &str) -> Option<Entity> {
    let above: Vec<_> = lineage(world, entity).skip(1).collect();
    let mut query = world.query::<(Entity, &Name)>();
    let named = query.iter().filter(|(_, other)| other.0 == name);
    let named = named
        .map(|(other, _)| other)
        .filter(|other| *other != entity);
    named.min_by_key(|other| {
        let common = lineage(world, *other).find_map(|e| above.iter().position(|a| *a == e));
        (common.unwrap_or(above.len()), *other)
    })
}
