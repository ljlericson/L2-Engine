//! Ropes, chains and cables that hang, swing and can be cut.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use glam::{Quat, Vec3};
use l2_ecs::{Component, Entity, World};
use l2_render::MaterialHandle;
use rapier3d::prelude as rapier;
use serde::{Deserialize, Serialize};

use super::{
    Anchor, Bodies, from_vector,
    joint::{find_anchor, force},
    vector,
};
use crate::{
    Transform,
    hierarchy::{origin, world_transform},
};

/// A rope that begins at an entity. For example, this lets a lamp hang from the ceiling:
///
/// ```
/// use l2_engine::math::Vec3;
/// use l2_engine::physics::{Rope, RopeEnd};
///
/// let rope = Rope::new(RopeEnd::Point(Vec3::new(4.0, 3.0, 0.0)));
/// ```
///
/// An entity with a dynamic [`RigidBody`](super::RigidBody) hangs on its rope, however heavy
/// it is. Without a body, the entity is what the rope is tied to. The rope bends around things
/// and is pushed aside by them, but around a corner it can hold less weight: it stretches.
///
/// Rays do not see ropes. [`Physics::find_rope`](super::Physics::find_rope) does, and
/// [`Physics::cut_rope`](super::Physics::cut_rope) cuts them.
#[derive(Clone, Debug, PartialEq)]
pub struct Rope {
    /// Where it begins, in the entity's local space.
    pub at: Vec3,
    pub to: RopeEnd,
    /// In meters. If this is `None`, the physics fill in the distance between its ends when it
    /// appears.
    pub length: Option<f32>,
    pub radius: f32,
    /// In kg/m³. Rope has about 1000, and steel cables 5000.
    pub density: f32,
    /// It breaks if it has to hold more than this force, in newtons. Holding a kilogram takes
    /// about 10. See [`Physics::broken`](super::Physics::broken).
    pub strength: f32,
    /// What it looks like. `None` is invisible.
    pub material: Option<MaterialHandle>,
}

impl Component for Rope {}

/// Where a [`Rope`] ends.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum RopeEnd {
    /// It is not tied to anything. The rope needs a [length](Rope::length).
    #[default]
    Loose,
    /// A place that does not move. Like the entity's [`Transform`], it is relative to the
    /// [`Parent`](crate::hierarchy::Parent), if there is one.
    Point(Vec3),
    /// Something else that is solid.
    Body {
        to: Anchor,
        /// In the local space of that.
        #[serde(default)]
        at: Vec3,
    },
}

impl Rope {
    pub fn new(to: RopeEnd) -> Self {
        Self {
            at: Vec3::ZERO,
            to,
            length: None,
            radius: 0.012,
            density: 1000.0,
            strength: f32::INFINITY,
            material: None,
        }
    }

    fn is_sensible(&self) -> bool {
        let numbers = [self.radius, self.density, self.length.unwrap_or(1.0)];
        numbers.iter().all(|n| n.is_finite() && *n > 0.0)
    }
}

/// A place on a [`Rope`], found by [`Physics::find_rope`](super::Physics::find_rope).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RopeHit {
    pub entity: Entity,
    pub point: Vec3,
    /// From where one looked.
    pub distance: f32,
}

/// How stiff ropes are, as a frequency in Hz.
const STIFFNESS: f32 = 60.0;

/// How far a segment stretches for every segment that hangs on it, in meters for a gravity of
/// 1 m/s². Measured with this stiffness, and the same for all lengths and weights.
const SAG: f32 = 2.15e-5;

/// Marks the colliders of ropes. Small enough not to be a part of a body.
const MARK: u128 = 2;

pub(crate) fn is_rope(collider: &rapier::Collider) -> bool {
    collider.user_data == MARK
}

/// What the ends of each rope are tied to, by its collider.
pub(crate) type Ties = HashMap<rapier::ColliderHandle, [Option<Tie>; 2]>;

/// A rope begins inside what it is tied to, which would push it out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tie {
    /// The two never touch each other.
    Body(rapier::RigidBodyHandle),
    /// The segment with this number touches nothing. It begins exactly at the surface of the
    /// ceiling, for example, which gives contacts in all directions.
    Knot(u32),
}

/// The simulated copy of every [`Rope`].
#[derive(Default)]
pub(super) struct Ropes {
    lines: BTreeMap<Entity, Line>,
    ties: Ties,
    /// So that a problem is only reported once.
    reported: BTreeSet<Entity>,
    broken: Vec<Entity>,
}

struct Line {
    /// As it was last read.
    rope: Rope,
    /// The length of its segments when nothing pulls.
    segment: f32,
    ends: [End; 2],
    /// More than one if it was cut.
    pieces: Vec<Piece>,
    /// What the component said before the rope was cut. The other piece is still tied to it.
    before_cut: Option<RopeEnd>,
    /// Bears the weight. The soft rope would stretch.
    limit: Option<rapier::ImpulseJointHandle>,
}

/// What an end of a rope is tied to.
#[derive(Clone, Copy, PartialEq)]
enum End {
    Loose,
    Point(Vec3),
    Body {
        entity: Entity,
        handle: rapier::RigidBodyHandle,
        /// Relative to the body, which has no scale.
        at: Vec3,
    },
}

impl End {
    fn is_same_thing(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Point(_), Self::Point(_)) => true,
            _ => self == other,
        }
    }

    fn body(&self) -> Option<rapier::RigidBodyHandle> {
        match self {
            Self::Body { handle, .. } => Some(*handle),
            _ => None,
        }
    }

    /// In the world.
    fn place(&self, bodies: &Bodies) -> Option<Vec3> {
        match self {
            Self::Loose => None,
            Self::Point(point) => Some(*point),
            Self::Body { entity, at, .. } => {
                let transform = &bodies.get(entity)?.transform;
                Some(transform.translation + transform.rotation * *at)
            }
        }
    }
}

/// A part of a rope that is in one piece.
struct Piece {
    handle: rapier::SoftBodyHandle,
    /// After the last step, and the one before.
    points: Vec<Vec3>,
    previous: Vec<Vec3>,
    /// Whether it still has the first and the last end of the rope.
    has_end: [bool; 2],
    asleep: bool,
}

/// How a piece begins.
struct Shape {
    points: Vec<Vec3>,
    velocities: Vec<Vec3>,
    /// The lengths between the points when nothing pulls.
    lengths: Vec<f32>,
    has_end: [bool; 2],
}

impl Ropes {
    pub fn ties(&self) -> &Ties {
        &self.ties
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
        gravity: Vec3,
    ) {
        self.broken.clear();
        let mut query = world.query::<(Entity, &mut Rope)>();
        let mut found: Vec<_> = query.iter().collect();
        // So that the same game gives the same result on every run.
        found.sort_by_key(|(entity, _)| *entity);
        let present: BTreeSet<_> = found.iter().map(|(entity, _)| *entity).collect();
        self.reported.retain(|entity| present.contains(entity));
        let gone = |entity: &Entity| !present.contains(entity);
        for entity in self.lines.keys().copied().filter(gone).collect::<Vec<_>>() {
            self.remove(entity, simulation);
        }
        for (entity, rope) in found {
            if let Some(line) = self.lines.get_mut(&entity) {
                line.tell_about_cut(rope);
            }
            let ends = find_ends(entity, rope, world, bodies, self.lines.get(&entity));
            let result = ends.and_then(|ends| {
                self.update(entity, rope, ends, bodies, simulation, ground, gravity)
            });
            match result {
                Ok(length) => {
                    rope.length = Some(length);
                    self.reported.remove(&entity);
                }
                Err(problem) => {
                    self.remove(entity, simulation);
                    if self.reported.insert(entity) {
                        log::error!("the rope of entity {entity:?} is missing: {problem}");
                    }
                }
            }
        }
    }

    /// Returns the length of the rope.
    #[expect(clippy::too_many_arguments)]
    fn update(
        &mut self,
        entity: Entity,
        rope: &Rope,
        ends: [End; 2],
        bodies: &Bodies,
        simulation: &mut rapier::PhysicsWorld,
        ground: rapier::RigidBodyHandle,
        gravity: Vec3,
    ) -> Result<f32, &'static str> {
        if let Some(line) = self.lines.get_mut(&entity) {
            for (i, end) in ends.iter().enumerate() {
                if *end == End::Loose && line.ends[i] != End::Loose && rope.to == line.rope.to {
                    line.untie(i, simulation);
                }
            }
            let looks_same = Rope {
                material: line.rope.material,
                strength: line.rope.strength,
                length: rope.length.or(line.rope.length),
                ..rope.clone()
            };
            let same_ends = line.ends.iter().zip(&ends).all(|(a, b)| a.is_same_thing(b));
            if looks_same == line.rope && same_ends {
                line.rope.material = rope.material;
                line.rope.strength = rope.strength;
                line.follow(ends, simulation);
                return line.rope.length.ok_or("it needs a length");
            }
        }

        if !rope.is_sensible() {
            return Err("its length, radius or density makes no sense");
        }
        self.remove(entity, simulation);
        let [first, last] = ends.map(|end| end.place(bodies));
        let first = first.ok_or("it does not begin anywhere")?;
        let distance = last.map(|last| first.distance(last));
        let length = rope.length.or(distance).ok_or("it needs a length")?;
        if length < 1e-3 {
            return Err("it has no length");
        }
        let down = gravity.normalize_or(Vec3::NEG_Y);
        let points = hang(first, last, length, count(length, rope.radius), down);
        let limit = limit(ends, length, simulation, ground);
        let segments = (points.len() - 1) as f32;
        let mut segment = length / segments;
        if limit.is_some() || ends.contains(&End::Loose) {
            // Its own weight stretches the soft rope. If its ends are held at the right
            // distance, there would be too much of it at the bottom, and it would bend there.
            let stretch = gravity.length() * SAG * (segments + 1.0) / 2.0;
            segment -= stretch.min(0.06 * segment);
        }
        let shape = Shape {
            velocities: vec![Vec3::ZERO; points.len()],
            lengths: vec![segment; points.len() - 1],
            points,
            has_end: [true, true],
        };
        let mut line = Line {
            rope: Rope {
                length: Some(length),
                ..rope.clone()
            },
            segment,
            ends,
            pieces: Vec::new(),
            before_cut: None,
            limit,
        };
        line.add(shape, simulation, &mut self.ties);
        self.lines.insert(entity, line);
        Ok(length)
    }

    fn remove(&mut self, entity: Entity, simulation: &mut rapier::PhysicsWorld) {
        if let Some(mut line) = self.lines.remove(&entity) {
            line.release(simulation);
            for piece in &line.pieces {
                piece.remove(simulation, &mut self.ties);
            }
        }
    }

    /// Copies the new state, and tears ropes that had to hold too much.
    pub fn write(&mut self, simulation: &mut rapier::PhysicsWorld, dt: f32) {
        for (entity, line) in &mut self.lines {
            for piece in &mut line.pieces {
                piece.read(simulation);
            }
            let pull = line.limit.map_or(0.0, |limit| force(simulation, limit, dt));
            if pull > line.rope.strength {
                // Knots are where ropes are weakest.
                line.cut(0, 1, 0.0, simulation, &mut self.ties);
                self.broken.push(*entity);
            }
        }
    }

    /// See [`Physics::find_rope`](super::Physics::find_rope).
    pub fn find(&self, from: Vec3, direction: Vec3, reach: f32, margin: f32) -> Option<RopeHit> {
        let hits = self.lines.iter().flat_map(|(entity, line)| {
            let near = line.rope.radius + margin;
            let segments = line.segments().map(|(_, _, a, b)| (a, b));
            segments.filter_map(move |(a, b)| {
                let (along, amount) = closest(from, direction, reach, a, b);
                let point = a.lerp(b, amount);
                let hits = point.distance(from + direction * along) <= near;
                hits.then_some(RopeHit {
                    entity: *entity,
                    point,
                    distance: along,
                })
            })
        });
        hits.min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    /// See [`Physics::cut_rope`](super::Physics::cut_rope).
    pub fn cut(
        &mut self,
        entity: Entity,
        point: Vec3,
        simulation: &mut rapier::PhysicsWorld,
    ) -> bool {
        let Some(line) = self.lines.get_mut(&entity) else {
            return false;
        };
        let near = |a: Vec3, b: Vec3| {
            let along = b - a;
            let amount = (point - a).dot(along) / along.length_squared().max(1e-12);
            let amount = amount.clamp(0.0, 1.0);
            (point.distance(a + along * amount), amount)
        };
        let segments = line.segments().map(|(piece, segment, a, b)| {
            let (distance, amount) = near(a, b);
            (distance, piece, segment, amount)
        });
        let nearest = segments.min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, piece, segment, amount)) = nearest else {
            return false;
        };
        line.cut(piece, segment, amount, simulation, &mut self.ties);
        true
    }

    /// The pieces of all visible ropes at a time between the last two steps: their radius,
    /// material and points.
    pub fn drawn(&self, alpha: f32) -> impl Iterator<Item = (f32, MaterialHandle, Vec<Vec3>)> {
        self.lines.values().flat_map(move |line| {
            let looks = line.rope.material.map(|m| (line.rope.radius, m));
            looks.into_iter().flat_map(move |(radius, material)| {
                line.pieces.iter().map(move |piece| {
                    let points = piece.previous.iter().zip(&piece.points);
                    let points = points.map(|(old, new)| old.lerp(*new, alpha));
                    (radius, material, points.collect())
                })
            })
        })
    }

    #[cfg(test)]
    pub fn points(&self, entity: Entity) -> Vec<Vec<Vec3>> {
        let pieces = self.lines[&entity].pieces.iter();
        pieces.map(|piece| piece.points.clone()).collect()
    }
}

impl Line {
    /// The piece, the number within it, and both ends.
    fn segments(&self) -> impl Iterator<Item = (usize, usize, Vec3, Vec3)> {
        self.pieces.iter().enumerate().flat_map(|(i, piece)| {
            let segments = piece.points.windows(2).enumerate();
            segments.map(move |(j, ends)| (i, j, ends[0], ends[1]))
        })
    }

    /// Lets the component say what is left of a rope that was cut. It would be whole again
    /// after saving and loading the game otherwise.
    fn tell_about_cut(&mut self, rope: &mut Rope) {
        if self.before_cut.is_some() || self.pieces.len() < 2 || rope.to != self.rope.to {
            return;
        }
        let first = self.pieces.iter().find(|piece| piece.has_end[0]);
        let length = first.map_or(0.0, |piece| {
            piece.points.windows(2).map(|p| p[0].distance(p[1])).sum()
        });
        let to = std::mem::replace(&mut rope.to, RopeEnd::Loose);
        rope.length = Some(length.max(0.05));
        self.before_cut = Some(to);
        self.rope.to = RopeEnd::Loose;
        self.rope.length = rope.length;
    }

    /// Moves the ends that are tied to a place.
    fn follow(&mut self, ends: [End; 2], simulation: &mut rapier::PhysicsWorld) {
        for (i, end) in ends.into_iter().enumerate() {
            let End::Point(point) = end else {
                continue;
            };
            if self.ends[i] == end {
                continue;
            }
            self.ends[i] = end;
            for piece in self.pieces.iter().filter(|piece| piece.has_end[i]) {
                if let Some(soft) = simulation.soft_bodies.get_mut(piece.handle) {
                    let last = soft.num_particles() - 1;
                    soft.set_particle_kinematic_target(i * last, vector(point));
                }
            }
            let limit = self.limit;
            let limit = limit.and_then(|handle| simulation.impulse_joints.get_mut(handle, true));
            if let Some(limit) = limit {
                // The ground is always the first of the two.
                limit.data.set_local_anchor1(vector(point));
            }
        }
    }

    /// What it was tied to is gone.
    fn untie(&mut self, end: usize, simulation: &mut rapier::PhysicsWorld) {
        self.release(simulation);
        self.ends[end] = End::Loose;
        for piece in self.pieces.iter().filter(|piece| piece.has_end[end]) {
            if let Some(soft) = simulation.soft_bodies.get_mut(piece.handle) {
                let last = soft.num_particles() - 1;
                soft.detach_particle(end * last);
                soft.wake_up();
            }
        }
    }

    /// Lets go of what hangs on it.
    fn release(&mut self, simulation: &mut rapier::PhysicsWorld) {
        if let Some(limit) = self.limit.take() {
            simulation.remove_impulse_joint(limit);
        }
    }

    fn add(&mut self, shape: Shape, simulation: &mut rapier::PhysicsWorld, ties: &mut Ties) {
        let radius = self.rope.radius;
        let area = std::f32::consts::PI * radius * radius;
        // In a straight line first, because the distances become the lengths at rest.
        let mut along = 0.0;
        let mut straight = vec![rapier::Vector::ZERO];
        for length in &shape.lengths {
            along += length;
            straight.push(rapier::Vector::new(along, 0.0, 0.0));
        }
        let count = straight.len() as u32;
        let segments: Vec<_> = (1..count).map(|i| [i - 1, i]).collect();
        let bends = (2..count).map(|i| [i - 2, i]).collect();
        let material = rapier::SoftBodyMaterial {
            edge_softness: rapier::SpringCoefficients::new(STIFFNESS, 1.0),
            bend_softness: rapier::SpringCoefficients::new(1.5, 1.0),
            // It comes to rest sooner.
            deformation_damping: 0.6,
            ..Default::default()
        };
        // The simulation sets the shape.
        let collider = rapier::ColliderBuilder::ball(radius)
            .friction(0.7)
            .user_data(MARK)
            .active_hooks(
                rapier::ActiveHooks::FILTER_CONTACT_PAIRS
                    | rapier::ActiveHooks::MODIFY_SOLVER_CONTACTS,
            );
        let soft = rapier::SoftBodyBuilder::new(straight)
            .edges(segments.clone())
            .bend_edges(bends)
            .wire(segments)
            .material(material)
            .mass((along * area * self.rope.density).max(0.01))
            .particle_radius(radius)
            .surface_collider(collider)
            .linear_damping(0.25);
        let handle = simulation.insert_soft_body(soft);

        let bodies = &simulation.bodies;
        let Some(soft) = simulation.soft_bodies.get_mut(handle) else {
            return;
        };
        for (i, point) in shape.points.iter().enumerate() {
            soft.set_particle_position(i, vector(*point));
            soft.set_particle_velocity(i, vector(shape.velocities[i]));
        }
        let last = shape.points.len() - 1;
        let mut tied = [None; 2];
        for (i, end) in self.ends.iter().enumerate() {
            if !shape.has_end[i] {
                continue;
            }
            match end {
                End::Loose => {}
                End::Point(_) => {
                    soft.set_particle_pinned(i * last, true);
                    tied[i] = Some(Tie::Knot((i * (last - 1)) as u32));
                }
                End::Body { handle, .. } => {
                    soft.attach_particle(i * last, *handle, bodies);
                    tied[i] = Some(Tie::Body(*handle));
                }
            }
        }
        ties.extend(soft.meshes().map(|mesh| (mesh.collider(), tied)));
        self.pieces.push(Piece {
            handle,
            previous: shape.points.clone(),
            points: shape.points,
            has_end: shape.has_end,
            asleep: false,
        });
    }

    /// Splits a piece within one of its segments.
    fn cut(
        &mut self,
        piece: usize,
        segment: usize,
        amount: f32,
        simulation: &mut rapier::PhysicsWorld,
        ties: &mut Ties,
    ) {
        /// Shorter remains would be hard to simulate, and nobody can see them.
        const SHORTEST: f32 = 0.02;

        self.release(simulation);
        let piece = self.pieces.remove(piece);
        let Some(soft) = simulation.soft_bodies.get(piece.handle) else {
            return;
        };
        let points = &piece.points;
        let segment = segment.min(points.len() - 2);
        let velocities: Vec<_> = soft.particle_velocities().map(from_vector).collect();
        let lengths = points.windows(2);
        let lengths: Vec<_> = lengths
            .map(|p| p[0].distance(p[1]).min(self.segment))
            .collect();
        let middle = points[segment].lerp(points[segment + 1], amount);
        let velocity = velocities[segment].lerp(velocities[segment + 1], amount);

        let mut first = Shape {
            points: points[..=segment].to_vec(),
            velocities: velocities[..=segment].to_vec(),
            lengths: lengths[..segment].to_vec(),
            has_end: [piece.has_end[0], false],
        };
        let rest = lengths[segment] * amount;
        if rest > SHORTEST || first.points.len() == 1 {
            first.points.push(middle);
            first.velocities.push(velocity);
            first.lengths.push(rest);
        }
        let mut second = Shape {
            points: points[segment + 1..].to_vec(),
            velocities: velocities[segment + 1..].to_vec(),
            lengths: lengths[segment + 1..].to_vec(),
            has_end: [false, piece.has_end[1]],
        };
        let rest = lengths[segment] * (1.0 - amount);
        if rest > SHORTEST || second.points.len() == 1 {
            second.points.insert(0, middle);
            second.velocities.insert(0, velocity);
            second.lengths.insert(0, rest);
        }
        piece.remove(simulation, ties);
        for shape in [first, second] {
            if shape.lengths.iter().sum::<f32>() > SHORTEST {
                self.add(shape, simulation, ties);
            }
        }
    }
}

impl Piece {
    fn read(&mut self, simulation: &rapier::PhysicsWorld) {
        let Some(soft) = simulation.soft_bodies.get(self.handle) else {
            return;
        };
        let was_asleep = std::mem::replace(&mut self.asleep, soft.is_sleeping());
        if was_asleep && self.asleep {
            return;
        }
        std::mem::swap(&mut self.previous, &mut self.points);
        self.points.clear();
        self.points
            .extend(soft.particle_positions().map(from_vector));
    }

    fn remove(&self, simulation: &mut rapier::PhysicsWorld, ties: &mut Ties) {
        if let Some(soft) = simulation.soft_bodies.get(self.handle) {
            for mesh in soft.meshes() {
                ties.remove(&mesh.collider());
            }
        }
        simulation.remove_soft_body(self.handle);
    }
}

fn find_ends(
    entity: Entity,
    rope: &Rope,
    world: &World,
    bodies: &Bodies,
    known: Option<&Line>,
) -> Result<[End; 2], &'static str> {
    let on = |entity: Entity, at: Vec3| -> Result<End, &'static str> {
        let body = bodies.get(&entity).ok_or("what it is tied to is gone")?;
        Ok(End::Body {
            entity,
            handle: body.handle,
            at: body.transform.scale * at,
        })
    };
    let first = if bodies.contains_key(&entity) {
        on(entity, rope.at)?
    } else {
        let place = world_transform(world, entity).ok_or("its entity is not in the world")?;
        End::Point((place * Transform::from_translation(rope.at)).translation)
    };
    let known = known.filter(|line| line.rope.to == rope.to);
    let to = known.and_then(|line| line.before_cut.as_ref());
    let last = match to.unwrap_or(&rope.to) {
        RopeEnd::Loose => End::Loose,
        RopeEnd::Point(point) => {
            let origin = origin(world, entity).unwrap_or_default();
            End::Point((origin * Transform::from_translation(*point)).translation)
        }
        RopeEnd::Body { to, at } => {
            // Names are only looked up once.
            match known.map(|line| line.ends[1]) {
                Some(End::Body { entity, .. }) if bodies.contains_key(&entity) => on(entity, *at)?,
                Some(_) => End::Loose,
                None => {
                    let other = find_anchor(world, bodies, entity, to)?;
                    on(other.ok_or("its parents have no body")?, *at)?
                }
            }
        }
    };
    Ok([first, last])
}

/// Keeps both ends of a rope within its length, which works for any weight.
fn limit(
    ends: [End; 2],
    length: f32,
    simulation: &mut rapier::PhysicsWorld,
    ground: rapier::RigidBodyHandle,
) -> Option<rapier::ImpulseJointHandle> {
    let moves = |end: &End| {
        let body = end.body().and_then(|body| simulation.bodies.get(body));
        body.is_some_and(|body| body.is_dynamic())
    };
    let side = |end: End| match end {
        End::Loose => None,
        End::Point(point) => Some((ground, point)),
        End::Body { handle, at, .. } => Some((handle, at)),
    };
    if !ends.iter().any(moves) {
        return None;
    }
    let (mut first, mut last) = (side(ends[0])?, side(ends[1])?);
    if last.0 == ground {
        (first, last) = (last, first);
    }
    let joint = rapier::RopeJointBuilder::new(length)
        .local_anchor1(vector(first.1))
        .local_anchor2(vector(last.1));
    Some(simulation.insert_impulse_joint(first.0, last.0, joint))
}

/// How many points a rope consists of. More of them bend more smoothly.
fn count(length: f32, radius: f32) -> usize {
    const SEGMENT: f32 = 0.12;
    const MOST: usize = 48;
    let segment = SEGMENT.max(3.0 * radius);
    ((length / segment).round() as usize + 1).clamp(4, MOST)
}

/// The shape in which a rope hangs between two places, roughly. If it is too short, it is
/// stretched.
fn hang(first: Vec3, last: Option<Vec3>, length: f32, count: usize, down: Vec3) -> Vec<Vec3> {
    let amount = |i: usize| i as f32 / (count - 1) as f32;
    let Some(last) = last else {
        let points = (0..count).map(|i| first + down * length * amount(i));
        return points.collect();
    };
    let segment = length / (count - 1) as f32;
    let distance = first.distance(last);
    let sag = (0.375 * distance * (length - distance).max(0.0)).sqrt();
    let sag = sag.max((length - distance).max(0.0) / 2.0);
    let mut points: Vec<_> = (0..count)
        .map(|i| {
            let t = amount(i);
            first.lerp(last, t) + down * sag * 4.0 * t * (1.0 - t)
        })
        .collect();
    // Move them until all distances are right.
    for _ in 0..200 {
        for i in 1..count {
            let (a, b) = (points[i - 1], points[i]);
            let away = (b - a).normalize_or(down);
            let error = away * (a.distance(b) - segment) / 2.0;
            points[i - 1] += error;
            points[i] -= error;
        }
        points[0] = first;
        points[count - 1] = last;
    }
    points
}

/// Where a ray and a segment are closest: how far along the ray, and which share of the
/// segment.
fn closest(from: Vec3, direction: Vec3, reach: f32, a: Vec3, b: Vec3) -> (f32, f32) {
    let segment = b - a;
    let offset = from - a;
    let length = segment.length_squared().max(1e-12);
    let slant = direction.dot(segment);
    let ahead = direction.dot(offset);
    let beside = segment.dot(offset);
    let cross = length - slant * slant;
    let along = if cross > 1e-9 {
        (slant * beside - length * ahead) / cross
    } else {
        0.0
    };
    let amount = ((beside + along.clamp(0.0, reach) * slant) / length).clamp(0.0, 1.0);
    // The nearest place on the ray to what is left of the segment.
    let along = direction.dot(a + segment * amount - from).clamp(0.0, reach);
    (along, amount)
}

/// The bones that take [`tube`] to where a rope is, one for each of its rings.
pub(crate) fn bones(points: &[Vec3], radius: f32) -> Vec<glam::Mat4> {
    let count = points.len();
    let point = |i: isize| points[i.clamp(0, count as isize - 1) as usize];
    let mut side = Vec3::ZERO;
    let rings = (0..rings(count)).map(|ring| {
        let i = (ring / 2) as isize;
        let (place, along) = if ring % 2 == 0 {
            (point(i), point(i + 1) - point(i - 1))
        } else {
            // A smooth curve through four of the points (Catmull-Rom).
            let [a, b, c, d] = [-1, 0, 1, 2].map(|j| point(i + j));
            let middle = (9.0 * (b + c) - a - d) / 16.0;
            (middle, 11.0 * (c - b) - (d - a))
        };
        let along = along.normalize_or(Vec3::X);
        // Turns as little as possible from one ring to the next, so that it is not twisted.
        side = (side - along * side.dot(along)).normalize_or(along.any_orthonormal_vector());
        let rotation = Quat::from_mat3(&glam::Mat3::from_cols(along, side, along.cross(side)));
        let scale = Vec3::splat(radius);
        glam::Mat4::from_scale_rotation_translation(scale, rotation, place)
            * glam::Mat4::from_translation(-ring_place(ring))
    });
    rings.collect()
}

fn rings(points: usize) -> usize {
    2 * points - 1
}

/// Where a ring is in the mesh. The path has corners, because simpler versions of a straight
/// tube would have fewer rings and could not bend.
fn ring_place(ring: usize) -> Vec3 {
    let corner = [Vec3::ZERO, Vec3::Y, Vec3::Y + Vec3::Z, Vec3::Z][ring % 4];
    Vec3::X * ring as f32 * 2.0 + corner * 4.0
}

/// A tube with a radius of 1 for ropes with this many points.
pub(crate) fn tube(points: usize) -> l2_render::MeshData {
    const SIDES: usize = 8;
    let mut mesh = l2_render::MeshData::default();
    let rings = rings(points);
    let mut add = |ring: usize, offset: Vec3, normal: Vec3, uv: glam::Vec2| {
        mesh.vertices.push(l2_render::Vertex {
            position: ring_place(ring) + offset,
            normal,
            uv,
        });
        mesh.skin.push(l2_render::VertexSkin {
            bones: [ring as u16, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        });
    };
    for ring in 0..rings {
        for side in 0..=SIDES {
            let around = side as f32 / SIDES as f32;
            let (sin, cos) = (around * std::f32::consts::TAU).sin_cos();
            let normal = Vec3::new(0.0, cos, sin);
            add(ring, normal, normal, glam::Vec2::new(around, ring as f32));
        }
    }
    // Round enough, since nobody looks at the ends for long.
    for (ring, along) in [(0, Vec3::NEG_X), (rings - 1, Vec3::X)] {
        add(ring, along * 0.5, along, glam::Vec2::ZERO);
    }
    let row = SIDES as u32 + 1;
    let start = |ring: usize| ring as u32 * row;
    for ring in 0..rings - 1 {
        for side in 0..SIDES as u32 {
            let (a, b) = (start(ring) + side, start(ring + 1) + side);
            mesh.indices.extend([a, a + 1, b, b, a + 1, b + 1]);
        }
    }
    let ends = start(rings);
    for side in 0..SIDES as u32 {
        let last = start(rings - 1) + side;
        mesh.indices.extend([ends, side + 1, side]);
        mesh.indices.extend([ends + 1, last, last + 1]);
    }
    mesh
}
