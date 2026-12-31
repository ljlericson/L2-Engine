//! The simulated copy of a body: rigid parts, connected by joints with muscles.

use std::{array, collections::HashSet};

use glam::{Quat, Vec3};
use rapier3d::{parry::bounding_volume::BoundingVolume, prelude as rapier};

use super::{anatomy::*, figure::*};
use crate::{
    character::is_character,
    physics::{Tie, Ties, from_vector, vector},
};

/// Bodies do not get faster than this, in m/s and rad/s.
const FASTEST: f32 = 30.0;

pub(super) struct Body {
    parts: [rapier::RigidBodyHandle; PARTS],
    colliders: [rapier::ColliderHandle; PARTS],
    /// Between each part and its parent. The pelvis has none.
    muscles: [Option<rapier::ImpulseJointHandle>; PARTS],
    /// Stands still and is not solid. The sense of balance holds on to it.
    guide: rapier::RigidBodyHandle,
    /// Between the guide and the pelvis, and the guide and the chest.
    balance: [rapier::ImpulseJointHandle; 2],
    /// Marks the colliders. See [`Hooks`].
    id: u64,
    pub masses: [f32; PARTS],
    /// Compared to an adult of 75 kg.
    size: f32,
    /// The length of a leg in meters.
    reach: f32,
    /// Whether forces move it, rather than an animation.
    physical: bool,
}

/// Something that moves so fast that it hurts whoever is in its way.
pub(super) struct Threat {
    collider: rapier::ColliderHandle,
    /// The space that it moves through in the next two steps.
    path: rapier::Aabb,
    /// The body that it is a part of.
    owner: Option<u64>,
}

impl Threat {
    /// In m/s. Slower things are pushed aside.
    const FAST: f32 = 0.8;

    pub fn find_all(dt: f32, simulation: &rapier::PhysicsWorld) -> Vec<Self> {
        /// In kg·m/s.
        const HARD: f32 = 5.0;

        let mut threats = Vec::new();
        for (_, body) in simulation.active_bodies() {
            if !body.is_dynamic() {
                continue;
            }
            let velocity = from_vector(body.linvel());
            let speed = velocity.length();
            if speed < Self::FAST || speed * body.mass() < HARD {
                continue;
            }
            // Two steps ahead, because the animations are one step ahead already.
            let ahead = vector(velocity * dt * 2.5);
            for handle in body.colliders() {
                let collider = &simulation.colliders[*handle];
                if collider.is_sensor() {
                    continue;
                }
                let now = collider.compute_aabb();
                let later = rapier::Aabb::new(now.mins + ahead, now.maxs + ahead);
                threats.push(Self {
                    collider: *handle,
                    path: now.merged(&later),
                    owner: owner(collider),
                });
            }
        }
        threats
    }

    /// Whether it comes closer to a part of a body quickly, and not only because the part moves
    /// towards it. A door that someone pushes open moves fast too, but away from them.
    fn approaches(&self, part: &rapier::Collider, simulation: &rapier::PhysicsWorld) -> bool {
        let collider = &simulation.colliders[self.collider];
        let velocity = |collider: &rapier::Collider, point: rapier::Vector| {
            let body = collider.parent().map(|body| &simulation.bodies[body]);
            body.map_or(Vec3::ZERO, |body| {
                from_vector(body.velocity_at_point(point))
            })
        };
        let center = part.translation();
        let shape = collider.shape();
        let closest = shape.project_point(collider.position(), center, true).point;
        let way = from_vector(center - closest).try_normalize();
        // If it is inside already, there is no telling where it came from.
        way.is_none_or(|way| {
            let speed = velocity(collider, closest).dot(way);
            speed.min(speed - velocity(part, center).dot(way)) > Self::FAST
        })
    }
}

/// What a body does at the moment.
#[derive(Clone, Copy, Debug)]
pub(super) struct Motion {
    pub figure: Figure,
    pub joints: [Vec3; PARTS],
    /// The center of mass of each part, and how it moves.
    pub centers: [Vec3; PARTS],
    pub velocities: [Vec3; PARTS],
    pub spins: [Vec3; PARTS],
    /// Of the whole body.
    pub center: Vec3,
    pub velocity: Vec3,
}

/// What the muscles try to do.
#[derive(Clone, Copy, Debug)]
pub(super) struct Effort {
    /// How each part should be turned relative to its parent.
    pub bends: [Quat; PARTS],
    /// How much of the muscles' strength is used.
    pub tone: [f32; PARTS],
    /// How quickly they correct deviations, in 1/s.
    pub speed: [f32; PARTS],
}

impl Body {
    pub fn new(
        id: u64,
        anatomy: &Anatomy,
        figure: &Figure,
        scale: f32,
        mass: f32,
        simulation: &mut rapier::PhysicsWorld,
    ) -> Self {
        let joints = figure.joints();
        let masses = array::from_fn(|part| super::anatomy::mass(part, mass));
        let parts = array::from_fn(|part| {
            let body = rapier::RigidBodyBuilder::kinematic_position_based()
                .pose(pose(joints[part], figure.turns[part]))
                .linear_damping(0.05)
                .angular_damping(0.4)
                // Long chains of light parts need more precision than boxes.
                .additional_solver_iterations(4);
            simulation.insert_body(body)
        });
        let colliders = array::from_fn(|part| {
            let collider = build_flesh(&anatomy.flesh[part], scale)
                .mass(masses[part])
                .friction(if part >= FOOT { 1.2 } else { 0.7 })
                .user_data(u128::from(id) << 8 | part as u128)
                .active_hooks(rapier::ActiveHooks::FILTER_CONTACT_PAIRS)
                .active_events(rapier::ActiveEvents::COLLISION_EVENTS);
            simulation.insert_collider(collider, Some(parts[part]))
        });
        for part in parts {
            let body = &mut simulation.bodies[part];
            body.recompute_mass_properties_from_colliders(&simulation.colliders);
        }

        let muscles = array::from_fn(|part| {
            if part == PELVIS {
                return None;
            }
            let joint = joint(part);
            let mut data = rapier::GenericJointBuilder::new(rapier::JointAxesMask::LIN_AXES)
                .local_frame1(pose(figure.anchors[part], joint.center))
                .contacts_enabled(false)
                .build();
            for (axis, range) in AXES.into_iter().zip(joint.range.to_array()) {
                data.set_limits(axis, [-range, range]);
            }
            prepare_motors(&mut data);
            Some(simulation.insert_impulse_joint(parts[PARENT[part]], parts[part], data))
        });
        let guide = simulation.insert_body(rapier::RigidBodyBuilder::fixed());
        let balance = [PELVIS, CHEST].map(|part| {
            let mut data = rapier::GenericJointBuilder::new(rapier::JointAxesMask::empty()).build();
            prepare_motors(&mut data);
            simulation.insert_impulse_joint(guide, parts[part], data)
        });
        let body = Self {
            parts,
            colliders,
            muscles,
            guide,
            balance,
            id,
            masses,
            size: mass / 75.0 * scale,
            reach: figure.anchors[SHIN].length() + figure.anchors[FOOT].length(),
            physical: false,
        };
        body.enable_joints(false, simulation);
        body
    }

    pub fn remove(&self, simulation: &mut rapier::PhysicsWorld) {
        for body in self.parts.into_iter().chain([self.guide]) {
            simulation.remove_body(body);
        }
    }

    pub fn colliders(&self) -> [rapier::ColliderHandle; PARTS] {
        self.colliders
    }

    pub fn is_physical(&self) -> bool {
        self.physical
    }

    /// Moves the body like an animation, from the previous figure to the next.
    pub fn follow(&mut self, figure: &Figure, simulation: &mut rapier::PhysicsWorld) {
        let was_physical = std::mem::replace(&mut self.physical, false);
        if was_physical {
            self.enable_joints(false, simulation);
        }
        let joints = figure.joints();
        for part in 0..PARTS {
            let body = &mut simulation.bodies[self.parts[part]];
            if was_physical {
                body.reset_forces(false);
                body.reset_torques(false);
                body.set_body_type(rapier::RigidBodyType::KinematicPositionBased, true);
            }
            let place = pose(joints[part], figure.turns[part]);
            if from_vector(body.translation()).distance(joints[part]) > 1.0 {
                // It did not walk there.
                body.set_position(place, true);
            }
            body.set_next_kinematic_position(place);
        }
    }

    /// Lets go of the animation. `figure` is where that would have been after `dt`.
    pub fn let_go(&mut self, figure: &Figure, dt: f32, simulation: &mut rapier::PhysicsWorld) {
        if std::mem::replace(&mut self.physical, true) {
            return;
        }
        self.enable_joints(true, simulation);
        let joints = figure.joints();
        for part in 0..PARTS {
            if let Some(joint) = self.muscles[part]
                && let Some(joint) = simulation.impulse_joints.get_mut(joint, true)
            {
                let place = pose(figure.anchors[part], super::anatomy::joint(part).center);
                joint.data.set_local_frame1(place);
            }
            let body = &mut simulation.bodies[self.parts[part]];
            let old = body.position();
            let old_turn = from_rotation(&old.rotation);
            let moved = joints[part] - from_vector(old.translation);
            let turned = rotation_vector(figure.turns[part] * old_turn.inverse()) / dt;
            let center = old_turn * from_vector(body.local_center_of_mass());
            let velocity = moved / dt + turned.cross(center);
            body.set_body_type(rapier::RigidBodyType::Dynamic, true);
            body.set_linvel(vector(velocity.clamp_length_max(8.0)), true);
            body.set_angvel(vector(turned.clamp_length_max(12.0)), true);
        }
    }

    /// The simulation would solve them even if nothing can move.
    fn enable_joints(&self, enabled: bool, simulation: &mut rapier::PhysicsWorld) {
        for joint in self.muscles.iter().flatten().chain(&self.balance) {
            if let Some(joint) = simulation.impulse_joints.get_mut(*joint, enabled) {
                joint.data.set_enabled(enabled);
            }
        }
    }

    /// Changes the place of a physical body, for example because the game teleported it.
    pub fn shift(&self, figure: &Figure, simulation: &mut rapier::PhysicsWorld) {
        let joints = figure.joints();
        for part in 0..PARTS {
            let body = &mut simulation.bodies[self.parts[part]];
            body.set_position(pose(joints[part], figure.turns[part]), true);
        }
    }

    /// `anchors` are those of the figure that it had when it let go.
    pub fn motion(&self, anchors: &[Vec3; PARTS], simulation: &rapier::PhysicsWorld) -> Motion {
        let bodies = self.parts.map(|part| &simulation.bodies[part]);
        let figure = Figure {
            root: from_vector(bodies[PELVIS].translation()),
            turns: bodies.map(|body| from_rotation(body.rotation()).normalize()),
            anchors: *anchors,
        };
        let centers = bodies.map(|body| from_vector(body.center_of_mass()));
        let velocities = bodies.map(|body| from_vector(body.linvel()));
        let total: f32 = self.masses.iter().sum();
        let average = |values: &[Vec3; PARTS]| {
            let weighted = values.iter().zip(self.masses);
            weighted.map(|(value, mass)| *value * mass).sum::<Vec3>() / total
        };
        Motion {
            figure,
            joints: figure.joints(),
            centers,
            velocities,
            spins: bodies.map(|body| from_vector(body.angvel())),
            center: average(&centers),
            velocity: average(&velocities),
        }
    }

    /// Whether the simulation has lost control over it.
    pub fn is_broken(&self, motion: &Motion, simulation: &rapier::PhysicsWorld) -> bool {
        let finite = motion
            .velocities
            .iter()
            .all(|velocity| velocity.is_finite());
        let gap = self.gap(motion, simulation);
        !finite || !gap.is_finite() || gap > 0.5
    }

    /// How far the joints are pulled apart at most.
    pub fn gap(&self, motion: &Motion, simulation: &rapier::PhysicsWorld) -> f32 {
        let gap = |part: usize| {
            let place = from_vector(simulation.bodies[self.parts[part]].translation());
            place.distance(motion.joints[part])
        };
        (0..PARTS)
            .map(gap)
            .fold(0.0, |a, b| if b > a || b.is_nan() { b } else { a })
    }

    /// Whether characters can step over it.
    pub fn set_lying(&self, lying: bool, simulation: &mut rapier::PhysicsWorld) {
        // It is the same for all of them.
        let marked = simulation.colliders[self.colliders[PELVIS]].user_data & LYING != 0;
        if marked != lying {
            for collider in self.colliders {
                simulation.colliders[collider].user_data ^= LYING;
            }
        }
    }

    pub fn is_asleep(&self, simulation: &rapier::PhysicsWorld) -> bool {
        simulation.bodies[self.parts[PELVIS]].is_sleeping()
    }

    /// Sets what the muscles do in the next step.
    pub fn flex(&self, effort: &Effort, motion: &Motion, simulation: &mut rapier::PhysicsWorld) {
        for part in 1..PARTS {
            let Some(handle) = self.muscles[part] else {
                continue;
            };
            let parent = motion.figure.turns[PARENT[part]];
            let goal = parent * effort.bends[part];
            let error = rotation_vector(goal * motion.figure.turns[part].inverse());
            let spin = (error * effort.speed[part]).clamp_length_max(20.0);
            let joint = joint(part);
            let axes = parent * joint.center;
            let torque = joint.torque * self.size * effort.tone[part];
            if let Some(joint) = simulation.impulse_joints.get_mut(handle, false) {
                set_motors(&mut joint.data, axes.inverse() * spin, torque);
            }
        }
    }

    /// Turns pelvis and chest toward `goals`, with at most `torque` (in N·m for a person of
    /// 75 kg), as if they could hold on to the world.
    pub fn keep_upright(
        &self,
        goals: Option<[Quat; 2]>,
        torque: f32,
        motion: &Motion,
        simulation: &mut rapier::PhysicsWorld,
    ) {
        for (i, part) in [PELVIS, CHEST].into_iter().enumerate() {
            let Some(joint) = simulation.impulse_joints.get_mut(self.balance[i], false) else {
                continue;
            };
            let (spin, torque) = match goals {
                Some(goals) => {
                    let error = goals[i] * motion.figure.turns[part].inverse();
                    let spin = rotation_vector(error) * 9.0;
                    (spin.clamp_length_max(6.0), torque * self.size)
                }
                None => (Vec3::ZERO, 0.0),
            };
            set_motors(&mut joint.data, spin, torque);
        }
    }

    pub fn clear_forces(&self, simulation: &mut rapier::PhysicsWorld) {
        for part in self.parts {
            simulation.bodies[part].reset_forces(false);
        }
    }

    /// Pushes a part at its center of mass during the next step.
    pub fn add_force(&self, part: usize, force: Vec3, simulation: &mut rapier::PhysicsWorld) {
        simulation.bodies[self.parts[part]].add_force(vector(force), true);
    }

    /// Changes the speed of a physical body at once. What is too much for the part at
    /// `point` moves the parts that it is attached to. Without a point, it moves everything.
    /// Returns the part that was hit.
    pub fn push(
        &self,
        impulse: Vec3,
        point: Option<Vec3>,
        motion: &Motion,
        simulation: &mut rapier::PhysicsWorld,
    ) -> Option<usize> {
        /// In m/s. More would tear at the joints.
        const JOLT: f32 = 4.0;

        let mut rest = impulse;
        let hit = point.map(|point| self.closest(point, simulation));
        let mut next = hit;
        while let (Some(part), Some(point)) = (next, point) {
            let most = JOLT * self.masses[part];
            let share = rest.clamp_length_max(most);
            rest -= share;
            let body = &mut simulation.bodies[self.parts[part]];
            if Some(part) == hit {
                // Off center, but not so far that it spins like a top.
                let center = motion.centers[part];
                let point = center + (point - center).clamp_length_max(0.08);
                body.apply_impulse_at_point(vector(share), vector(point), true);
            } else {
                body.apply_impulse(vector(share), true);
            }
            next = (part != PELVIS).then(|| PARENT[part]);
        }
        let total: f32 = self.masses.iter().sum();
        for part in 0..PARTS {
            let body = &mut simulation.bodies[self.parts[part]];
            body.apply_impulse(vector(rest * self.masses[part] / total), true);
            let velocity = from_vector(body.linvel()).clamp_length_max(FASTEST);
            body.set_linvel(vector(velocity), true);
            let spin = from_vector(body.angvel()).clamp_length_max(FASTEST);
            body.set_angvel(vector(spin), true);
        }
        hit
    }

    fn closest(&self, point: Vec3, simulation: &rapier::PhysicsWorld) -> usize {
        let distance = |part: &usize| {
            let collider = &simulation.colliders[self.colliders[*part]];
            let place = collider.position();
            let shape = collider.shape();
            shape.distance_to_point(place, vector(point), true)
        };
        let closest = (0..PARTS).min_by(|a, b| distance(a).total_cmp(&distance(b)));
        closest.unwrap_or(PELVIS)
    }

    /// Whether the body is about to be hit by one of the threats.
    pub fn is_threatened(&self, threats: &[Threat], simulation: &rapier::PhysicsWorld) -> bool {
        let mut threats = threats
            .iter()
            .filter(|threat| threat.owner != Some(self.id));
        threats.any(|threat| {
            // The pelvis is in the middle, and nothing is farther away than a whole body.
            let size = 2.0 * self.reach;
            let pelvis = simulation.bodies[self.parts[PELVIS]].translation();
            let around = rapier::Aabb::from_half_extents(pelvis, rapier::Vector::splat(size));
            let touches = |part: &rapier::ColliderHandle| {
                let part = &simulation.colliders[*part];
                let space = part.compute_aabb().loosened(0.03);
                space.intersects(&threat.path) && threat.approaches(part, simulation)
            };
            around.intersects(&threat.path)
                && self.colliders.iter().any(touches)
                && !self.is_touched_by(threat, simulation)
        })
    }

    /// What touches a body already pushes it, but does not hit it anymore.
    fn is_touched_by(&self, threat: &Threat, simulation: &rapier::PhysicsWorld) -> bool {
        let parent = |collider: rapier::ColliderHandle| simulation.colliders[collider].parent();
        let threat = parent(threat.collider);
        self.colliders.iter().any(|part| {
            let mut pairs = simulation.narrow_phase.contact_pairs_with(*part);
            pairs.any(|pair| {
                let other = match pair.collider1 == *part {
                    true => pair.collider2,
                    false => pair.collider1,
                };
                let touches = |(_, contact): (_, &rapier::Contact)| contact.dist < 0.01;
                parent(other) == threat && pair.find_deepest_contact().is_some_and(touches)
            })
        })
    }

    /// Finds what is in the way of a ray, other than the body itself. Returns the distance
    /// and the normal.
    pub fn look(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        simulation: &rapier::PhysicsWorld,
    ) -> Option<(f32, Vec3)> {
        let others = |_: rapier::ColliderHandle, collider: &rapier::Collider| {
            owner(collider) != Some(self.id)
        };
        let filter = rapier::QueryFilter::new()
            .exclude_sensors()
            .predicate(&others);
        let ray = rapier::Ray::new(vector(from), vector(direction));
        let (_, hit) = simulation.cast_ray_and_get_normal(&ray, distance, true, filter)?;
        Some((hit.time_of_impact, from_vector(hit.normal)))
    }

    /// The height of the ground at most `depth` below a point, or a little above it.
    pub fn ground(
        &self,
        point: Vec3,
        depth: f32,
        simulation: &rapier::PhysicsWorld,
    ) -> Option<f32> {
        const ABOVE: f32 = 0.35;
        let from = point + Vec3::Y * ABOVE;
        let (distance, normal) = self.look(from, Vec3::NEG_Y, ABOVE + depth, simulation)?;
        (normal.y > 0.5).then_some(point.y + ABOVE - distance)
    }
}

const AXES: [rapier::JointAxis; 3] = [
    rapier::JointAxis::AngX,
    rapier::JointAxis::AngY,
    rapier::JointAxis::AngZ,
];

fn prepare_motors(joint: &mut rapier::GenericJoint) {
    for axis in AXES {
        joint.set_motor_model(axis, rapier::MotorModel::ForceBased);
    }
    set_motors(joint, Vec3::ZERO, 0.0);
}

/// Makes the second body of a joint turn with this speed relative to the first, as far as
/// `torque` can. `spin` is relative to the joint's axes.
fn set_motors(joint: &mut rapier::GenericJoint, spin: Vec3, torque: f32) {
    /// The torque per rad/s of deviation. So much that only the limit matters.
    const FIRM: f32 = 1e4;
    for (axis, spin) in AXES.into_iter().zip(spin.to_array()) {
        joint.set_motor_velocity(axis, spin, FIRM);
        joint.set_motor_max_force(axis, torque);
    }
}

fn build_flesh(flesh: &Flesh, scale: f32) -> rapier::ColliderBuilder {
    match *flesh {
        Flesh::Capsule { ends, radius } => {
            let [a, b] = ends.map(|end| vector(end * scale));
            rapier::ColliderBuilder::capsule_from_endpoints(a, b, radius * scale)
        }
        Flesh::Block { center, size } => {
            let half = size * scale / 2.0;
            let edge = half.min_element() * 0.3;
            let half = half - edge;
            rapier::ColliderBuilder::round_cuboid(half.x, half.y, half.z, edge)
                .translation(vector(center * scale))
        }
    }
}

fn pose(place: Vec3, turn: Quat) -> rapier::Pose {
    let turn = rapier::Rotation::from_array(turn.normalize().to_array());
    rapier::Pose::from_parts(vector(place), turn)
}

fn from_rotation(rotation: &rapier::Rotation) -> Quat {
    Quat::from_array(rotation.to_array())
}

/// Marks the colliders of those who lie on the ground.
const LYING: u128 = 0x80;

/// Which body a collider belongs to, if it is part of one.
fn owner(collider: &rapier::Collider) -> Option<u64> {
    let id = (collider.user_data >> 8) as u64;
    (id != 0 && !is_character(collider)).then_some(id)
}

/// Which part of a body a collider is.
pub(super) fn part(collider: &rapier::Collider) -> Option<usize> {
    owner(collider).map(|_| (collider.user_data & 0x7f) as usize)
}

pub(crate) fn is_body_part(collider: &rapier::Collider) -> bool {
    owner(collider).is_some()
}

/// Whether a collider belongs to someone who lies on the ground, where others can step over
/// them.
pub(crate) fn lies_on_ground(collider: &rapier::Collider) -> bool {
    owner(collider).is_some() && collider.user_data & LYING != 0
}

/// Decides which parts of a body can touch each other.
pub(crate) struct Hooks<'a> {
    pub ties: &'a Ties,
    /// The bodies that hang on [joints](crate::physics::Joint).
    pub jointed: HashSet<rapier::RigidBodyHandle>,
}

impl Hooks<'_> {
    /// Whether an arm or a leg that follows an animation touches a door or something like it.
    /// Nothing can stop such a limb, so it would press the door against the frame until it
    /// shoots away. The rest of the body still opens it.
    fn is_limb_at_joint(
        &self,
        context: &rapier::PairFilterContext,
        limb: rapier::ColliderHandle,
        other: Option<rapier::RigidBodyHandle>,
    ) -> bool {
        let limb = &context.colliders[limb];
        let is_animated = || {
            let body = limb.parent().map(|body| &context.bodies[body]);
            body.is_some_and(rapier::RigidBody::is_kinematic)
        };
        part(limb).is_some_and(|part| part >= UPPER_ARM)
            && other.is_some_and(|other| self.jointed.contains(&other))
            && is_animated()
    }
}

impl rapier::PhysicsHooks for Hooks<'_> {
    fn filter_contact_pair(
        &self,
        context: &rapier::PairFilterContext,
    ) -> Option<rapier::SolverFlags> {
        let first = &context.colliders[context.collider1];
        let second = &context.colliders[context.collider2];
        let is_tied = |rope, body: Option<rapier::RigidBodyHandle>| {
            let ends = self.ties.get(&rope);
            body.is_some() && ends.is_some_and(|ends| ends.contains(&body.map(Tie::Body)))
        };
        if is_tied(context.collider1, second.parent()) || is_tied(context.collider2, first.parent())
        {
            return None;
        }
        let touch = match (part(first), part(second)) {
            (Some(a), Some(b)) => owner(first) != owner(second) || can_touch(a, b),
            (Some(_), None) => !(is_character(second) && lies_on_ground(first)),
            (None, Some(_)) => !(is_character(first) && lies_on_ground(second)),
            (None, None) => true,
        };
        if !touch {
            return None;
        }
        let passes = self.is_limb_at_joint(context, context.collider1, second.parent())
            || self.is_limb_at_joint(context, context.collider2, first.parent());
        // They touch without any effect then.
        Some(match passes {
            true => rapier::SolverFlags::empty(),
            false => rapier::SolverFlags::COMPUTE_RIGID_IMPULSES,
        })
    }

    /// Only runs for ropes.
    fn modify_solver_contacts(&self, context: &mut rapier::ContactModificationContext) {
        let colliders = [context.collider1, context.collider2];
        let Some(contacts) = context.rigid_mut() else {
            return;
        };
        let segments = [contacts.manifold.subshape1, contacts.manifold.subshape2];
        let at_knot = |(rope, segment)| {
            let ends = self.ties.get(rope);
            ends.is_some_and(|ends| ends.contains(&Some(Tie::Knot(segment))))
        };
        if colliders.iter().zip(segments).any(at_knot) {
            contacts.solver_contacts.clear();
        }
    }
}
