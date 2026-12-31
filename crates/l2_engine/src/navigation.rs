//! Lets characters find their way.
//!
//! Give a character with a [`CharacterController`] a [`Navigator`], and tell it where to
//! go:
//!
//! ```no_run
//! use l2_engine::{Engine, Transform, math::Vec3};
//! use l2_engine::{character::CharacterController, navigation::Navigator};
//!
//! fn send_someone(engine: &mut Engine) {
//!     let mut navigator = Navigator::new(1.4);
//!     navigator.go_to(Vec3::new(8.0, 0.0, -3.0));
//!     engine.world.spawn((
//!         Transform::default(),
//!         CharacterController::default(),
//!         navigator,
//!     ));
//! }
//! ```
//!
//! The character walks around walls, up stairs, past other people, and around things that
//! were put in the way. The game decides in which direction it looks, and plays the
//! [animations](crate::animation).
//!
//! [`Navigation`], found in [`Engine::navigation`](crate::Engine::navigation), knows where
//! people can walk. It finds that out by itself, from everything with a
//! [`Collider`](crate::physics::Collider), and only near those who need it. Things that move
//! are not in the way until they rest somewhere. Everyone has to fit through the same gaps,
//! see [`NavigationSettings`].

#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeSet, HashMap},
    mem,
    ops::ControlFlow,
};

use glam::{Vec3, Vec3Swizzles};
use l2_ecs::{Component, Entity, Without, World};
pub use l2_navigation::Path;
use l2_navigation::{Disc, Grid, GridSettings, Space, TileBuilder, TileId};
use rapier3d::{
    parry::query::{Ray, intersection_test},
    prelude as rapier,
};
use serde::{Deserialize, Serialize};

use crate::{
    Transform,
    character::CharacterController,
    hierarchy::Parent,
    physics::{Physics, from_vector, is_person, is_rope, vector},
    ragdoll::{Ragdoll, RagdollState},
};

/// What everyone who uses the [`Navigation`] has in common.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavigationSettings {
    /// Of a person, in meters.
    pub radius: f32,
    pub height: f32,
    /// The highest step that is not in the way.
    pub step_height: f32,
    /// The steepest ground to walk on, in degrees.
    pub max_slope: f32,
    /// How exact everything is, in meters. Half as much is four times the work.
    pub cell_size: f32,
    /// How far from each [`Navigator`] the surroundings are known, in meters.
    pub range: f32,
}

impl Default for NavigationSettings {
    /// Fits the default [`CharacterController`].
    fn default() -> Self {
        Self {
            radius: 0.3,
            height: 1.8,
            step_height: 0.35,
            max_slope: 45.0,
            cell_size: 0.2,
            range: 24.0,
        }
    }
}

/// Knows where people can walk. See the [module](self).
pub struct Navigation {
    settings: NavigationSettings,
    grid: Grid,
    /// Everything that can be in the way.
    obstacles: HashMap<rapier::ColliderHandle, Obstacle>,
    /// Tiles in which something has changed.
    outdated: BTreeSet<TileId>,
    /// Points and distances that should be known before anything else happens.
    wanted: Vec<(Vec3, f32)>,
    /// The same, from one step earlier. By now, the physics know what was just loaded.
    ready: Vec<(Vec3, f32)>,
    /// The tile that is being built, and what is in the way there.
    building: Option<(TileBuilder, Vec<rapier::ColliderHandle>)>,
    steps: u64,
}

/// What is known about a collider.
struct Obstacle {
    min: Vec3,
    max: Vec3,
    /// The address of the shape. Another shape has another one.
    shape: usize,
    /// Whether it is at rest, and so in the way.
    counts: bool,
    seen: u64,
}

impl Default for Navigation {
    fn default() -> Self {
        Self::new(NavigationSettings::default())
    }
}

impl Navigation {
    /// The physics are looked at this often, in steps.
    const LOOK: u64 = 10;
    /// So many columns are built in each step. This is a number rather than a time, so that
    /// the same game gives the same result on every computer.
    const COLUMNS: usize = 192;
    /// The most paths that are searched in one step.
    const SEARCHES: usize = 2;
    /// Loose things that are smaller than this are pushed aside by those who walk.
    const SMALL: f32 = 0.3;

    /// To use other settings, replace [`Engine::navigation`](crate::Engine::navigation).
    pub fn new(settings: NavigationSettings) -> Self {
        let grid = Grid::new(GridSettings {
            cell_size: settings.cell_size,
            step_height: settings.step_height,
        });
        Self {
            settings,
            grid,
            obstacles: HashMap::new(),
            outdated: BTreeSet::new(),
            wanted: Vec::new(),
            ready: Vec::new(),
            building: None,
            steps: 0,
        }
    }

    pub fn settings(&self) -> NavigationSettings {
        self.settings
    }

    /// Finds out in the next two steps where people can walk around a point, however long
    /// that takes. This is meant for loading; otherwise it happens bit by bit.
    pub fn prepare(&mut self, center: Vec3, radius: f32) {
        self.wanted.push((center, radius));
    }

    /// Whether the surroundings of a point are known.
    pub fn knows(&self, point: Vec3) -> bool {
        self.grid.contains(self.grid.settings().tile_at(point))
    }

    /// The shortest way for someone who stands at `from`. If they cannot get there, it leads
    /// as close as possible. `None` if there is no floor at `from`.
    pub fn find_path(&self, from: Vec3, to: Vec3) -> Option<Path> {
        self.grid.find_path(from, to, &[])
    }

    /// The closest place where someone can stand, if there is one within a distance.
    pub fn nearest(&self, point: Vec3, max_distance: f32) -> Option<Vec3> {
        self.grid.nearest(point, max_distance)
    }

    /// Whether someone could walk there in a straight line.
    pub fn can_walk(&self, from: Vec3, to: Vec3) -> bool {
        self.grid.can_walk(from, to)
    }

    /// Visits all places that someone can reach, the nearest first, with the distance that
    /// they have to walk. Ends after `max_distance`, or when `visit` breaks.
    ///
    /// This is good for finding the best place for something. The places are only
    /// [`cell_size`](NavigationSettings::cell_size) apart, so it is usually enough to look
    /// closely at some of them.
    pub fn explore(
        &self,
        from: Vec3,
        max_distance: f32,
        visit: impl FnMut(Vec3, f32) -> ControlFlow<()>,
    ) {
        self.grid.explore(from, max_distance, visit);
    }

    /// All places around a point where someone can stand, for showing them.
    pub fn places(&self, center: Vec3, radius: f32) -> impl Iterator<Item = Vec3> {
        self.grid.places(center, radius)
    }

    /// Moves everyone who has a [`Navigator`]. The engine does this after every fixed update
    /// of the game, before the physics. It is only public for tests that run without a window.
    pub fn step(&mut self, world: &World, physics: &Physics, dt: f32) {
        let simulation = physics.simulation();
        if simulation.colliders.is_empty() {
            // Nothing is known yet.
            return;
        }
        let ready = mem::replace(&mut self.ready, mem::take(&mut self.wanted));
        if self.steps.is_multiple_of(Self::LOOK) || !ready.is_empty() {
            self.look_around(simulation);
        }
        self.steps += 1;
        for (center, radius) in ready {
            for id in self.tiles_around(center, radius) {
                if !self.grid.contains(id) || self.outdated.contains(&id) {
                    self.start(id);
                    while self.building.is_some() {
                        self.build(simulation, usize::MAX);
                    }
                }
            }
        }

        let mut query = world.query_filtered::<(
            Entity,
            &mut Navigator,
            &mut CharacterController,
            &Transform,
            Option<&Ragdoll>,
        ), Without<Parent>>();
        let mut walkers: Vec<_> = query.iter().collect();
        if walkers.is_empty() {
            return;
        }
        // So that the same game gives the same result on every run.
        walkers.sort_by_key(|(entity, ..)| *entity);
        let points: Vec<_> = walkers
            .iter()
            .flat_map(|(_, navigator, _, place, _)| {
                [Some(place.translation), navigator.destination()]
            })
            .collect();
        self.choose_tile(&points);
        self.build(simulation, Self::COLUMNS);

        let people = people(world, &walkers_as_people(&walkers));
        self.search(&mut walkers, &people);
        for (entity, navigator, controller, place, ragdoll) in &mut walkers {
            if ragdoll.is_some_and(Ragdoll::in_control) {
                // Busy with something else, and somewhere else after that.
                navigator.search_again();
                navigator.moving = false;
                continue;
            }
            let was_moving = navigator.moving;
            let person = Person {
                entity: *entity,
                place: place.translation,
                velocity: controller.velocity(),
            };
            let movement = self.walk(navigator, &person, &people, dt);
            navigator.moving = movement.is_some();
            if was_moving || navigator.moving {
                controller.movement = movement.unwrap_or(Vec3::ZERO);
            }
        }
    }

    /// Finds out what has changed.
    fn look_around(&mut self, simulation: &rapier::PhysicsWorld) {
        let mut changes = Vec::new();
        for (handle, collider) in simulation.colliders.iter() {
            if collider.is_sensor() || !collider.is_enabled() {
                continue;
            }
            if is_person(collider) || is_rope(collider) {
                continue;
            }
            let bounds = collider.compute_aabb();
            let (min, max) = (from_vector(bounds.mins), from_vector(bounds.maxs));
            let body = collider.parent().map(|body| &simulation.bodies[body]);
            let is_loose = body.is_some_and(|body| body.is_dynamic());
            if is_loose && (max - min).max_element() < Self::SMALL {
                continue;
            }
            // Doors can be pushed open.
            if is_loose
                && collider
                    .parent()
                    .is_some_and(|body| can_swing(simulation, body))
            {
                continue;
            }
            let shape = collider.shape() as *const dyn rapier::Shape as *const () as usize;
            let obstacle = self.obstacles.entry(handle).or_insert_with(|| {
                let speed = body.map_or(0.0, |body| body.linvel().length());
                let counts = speed < 0.1;
                if counts {
                    changes.push((min, max));
                }
                Obstacle {
                    min,
                    max,
                    shape,
                    counts,
                    seen: 0,
                }
            });
            obstacle.seen = self.steps;
            let is_same = obstacle.shape == shape
                && obstacle.min.abs_diff_eq(min, 0.02)
                && obstacle.max.abs_diff_eq(max, 0.02);
            if is_same != obstacle.counts {
                // It either came to rest, or left.
                changes.push((obstacle.min, obstacle.max));
                obstacle.counts = is_same;
            }
            if !is_same {
                (obstacle.min, obstacle.max, obstacle.shape) = (min, max, shape);
            }
        }
        self.obstacles.retain(|_, obstacle| {
            let keep = obstacle.seen == self.steps;
            if !keep && obstacle.counts {
                changes.push((obstacle.min, obstacle.max));
            }
            keep
        });

        for (min, max) in changes {
            let building = self.building.as_ref().map(|(tile, _)| tile.id());
            for id in self.grid.tiles().chain(building) {
                if self.touches(id, min, max) {
                    self.outdated.insert(id);
                    if building == Some(id) {
                        self.building = None;
                    }
                }
            }
        }
    }

    /// Whether something in a box matters for a tile.
    fn touches(&self, id: TileId, min: Vec3, max: Vec3) -> bool {
        let (start, end) = self.grid.settings().tile_bounds(id);
        let radius = Vec3::splat(self.settings.radius);
        let (start, end) = (start - radius, end + radius);
        min.x <= end.x && max.x >= start.x && min.z <= end.z && max.z >= start.z
    }

    fn tiles_around(&self, center: Vec3, radius: f32) -> impl Iterator<Item = TileId> + use<> {
        let around = Vec3::new(radius, 0.0, radius);
        let settings = self.grid.settings();
        let ids = settings.tiles_between(center - around, center + around);
        ids.filter(move |id| tile_distance(&settings, *id, center) <= radius)
    }

    /// Decides what to build next, if nothing is being built: the closest to someone who
    /// needs it. `points` are the places and destinations of all navigators.
    fn choose_tile(&mut self, points: &[Option<Vec3>]) {
        if self.building.is_some() {
            return;
        }
        let settings = self.grid.settings();
        let mut best: Option<(f32, TileId)> = None;
        let mut consider = |id, distance| {
            if best.is_none_or(|(known, _)| distance < known) {
                best = Some((distance, id));
            }
        };
        for (i, point) in points.iter().enumerate() {
            let Some(point) = point else {
                continue;
            };
            // The surroundings of a destination only matter a little.
            let is_destination = i % 2 == 1;
            let range = match is_destination {
                true => settings.tile_size() / 2.0,
                false => self.settings.range,
            };
            for id in self.tiles_around(*point, range) {
                if !self.grid.contains(id) {
                    consider(id, tile_distance(&settings, id, *point));
                }
            }
            for id in &self.outdated {
                consider(*id, tile_distance(&settings, *id, *point));
            }
        }
        if let Some((_, id)) = best {
            self.start(id);
        }
    }

    fn start(&mut self, id: TileId) {
        self.outdated.remove(&id);
        let obstacles = self.obstacles.iter().filter(|(_, obstacle)| {
            obstacle.counts && self.touches(id, obstacle.min, obstacle.max)
        });
        let obstacles = obstacles.map(|(handle, _)| *handle).collect();
        let builder = TileBuilder::new(id, self.grid.settings());
        self.building = Some((builder, obstacles));
    }

    fn build(&mut self, simulation: &rapier::PhysicsWorld, columns: usize) {
        let Some((builder, handles)) = &mut self.building else {
            return;
        };
        let colliders = handles.iter().filter_map(|handle| {
            let collider = simulation.colliders.get(*handle)?;
            Some((collider, &self.obstacles[handle]))
        });
        let mut surroundings = Surroundings {
            settings: self.settings,
            obstacles: colliders.collect(),
            surfaces: Vec::new(),
        };
        if let Some(tile) = builder.advance(columns, &mut surroundings) {
            self.grid.insert(tile);
            self.building = None;
        }
    }

    /// Finds paths for those who have waited longest.
    fn search(&self, walkers: &mut [Walker], people: &[Person]) {
        /// Steps until someone starts to walk even though not everything is known.
        const PATIENCE: u32 = 120;
        for (_, navigator, ..) in walkers.iter_mut() {
            navigator.waiting += u32::from(navigator.needs_path);
        }
        for _ in 0..Self::SEARCHES {
            let ready = walkers
                .iter_mut()
                .filter(|(_, navigator, _, place, ragdoll)| {
                    let Some(goal) = navigator.goal.filter(|_| navigator.needs_path) else {
                        return false;
                    };
                    let known = self.knows(place.translation) && self.knows(goal);
                    !ragdoll.is_some_and(Ragdoll::in_control)
                        && (known || navigator.waiting > PATIENCE)
                });
            // Among equals, this is the last one.
            let next = ready.max_by_key(|(_, navigator, ..)| navigator.waiting);
            let Some((entity, navigator, _, place, _)) = next else {
                return;
            };
            let Some(goal) = navigator.goal else {
                return;
            };
            let place = place.translation;
            // Those who walk will be somewhere else soon.
            let in_the_way = people.iter().filter(|other| {
                other.entity != *entity
                    && other.velocity.length() < 0.2
                    && other.place.distance(place) < 10.0
                    && other.place.distance(goal) > Person::SPACE
            });
            let discs = in_the_way.map(|other| Disc {
                center: other.place,
                radius: Person::SPACE,
            });
            let discs: Vec<_> = discs.collect();
            let mut path = self.grid.find_path(place, goal, &discs);
            if !path.as_ref().is_some_and(|path| path.complete) && !discs.is_empty() {
                // Perhaps they make room.
                path = self.grid.find_path(place, goal, &[]);
            }
            navigator.follow(path, place);
        }
    }

    /// Returns how to move, if it does.
    fn walk(
        &self,
        navigator: &mut Navigator,
        person: &Person,
        people: &[Person],
        dt: f32,
    ) -> Option<Vec3> {
        /// How close it has to get to a corner.
        const CLOSE: f32 = 0.2;
        /// Seconds without progress after which it looks for another way.
        const STUCK: f32 = 0.7;

        if !navigator.is_walking() || navigator.speed <= 0.0 {
            return None;
        }
        let place = person.place;
        while let Some(corner) = navigator.path.first() {
            let is_last = navigator.path.len() == 1;
            let close = if is_last { CLOSE / 2.0 } else { CLOSE };
            if (*corner - place).xz().length() > close || (corner.y - place.y).abs() > 1.0 {
                break;
            }
            navigator.path.remove(0);
            if is_last && !navigator.needs_path {
                self.arrive(navigator, place);
            }
        }
        let next = *navigator.path.first()?;

        navigator.age += 1;
        if navigator.age.is_multiple_of(15) {
            // Something could have been put in the way.
            navigator.doubts = match self.is_free(place, &navigator.path) {
                true => 0,
                false => navigator.doubts + 1,
            };
            if navigator.doubts >= 2 {
                navigator.search_again();
            }
        }
        if person.velocity.length() < 0.25 * navigator.speed {
            navigator.stuck += dt;
            if navigator.stuck > STUCK {
                navigator.stuck = 0.0;
                navigator.attempts += 1;
                navigator.search_again();
                if navigator.attempts >= 5 {
                    navigator.end(NavigatorState::Blocked);
                    return None;
                }
            }
        } else {
            navigator.stuck = 0.0;
            if navigator.age > 120 {
                navigator.attempts = 0;
            }
        }

        let way = flat(next - place);
        let direction = way.normalize_or_zero();
        let mut speed = navigator.speed;
        if navigator.path.len() == 1 {
            // Does not run past the end.
            speed *= (way.length() / 0.4).clamp(0.3, 1.0);
        }
        let steered = avoid(person, direction * speed, people);
        let direction = match self.can_walk(place, place + steered * 0.5) {
            true => steered,
            false => direction,
        };
        Some(direction * speed)
    }

    /// At the end of a path.
    fn arrive(&self, navigator: &mut Navigator, place: Vec3) {
        if navigator.complete {
            navigator.end(NavigatorState::Arrived);
            return;
        }
        // There could be more to see from here.
        let got_closer = navigator.start.distance(place) > 1.0;
        match got_closer {
            true => navigator.search_again(),
            false => navigator.end(NavigatorState::Blocked),
        }
    }

    /// Whether the beginning of a path can still be used.
    fn is_free(&self, place: Vec3, path: &[Vec3]) -> bool {
        let mut from = place;
        let mut length = 0.0;
        for corner in path {
            if !self.can_walk(from, *corner) {
                return false;
            }
            length += from.distance(*corner);
            if length > 8.0 {
                break;
            }
            from = *corner;
        }
        true
    }
}

type Walker<'a> = (
    Entity,
    &'a mut Navigator,
    &'a mut CharacterController,
    &'a Transform,
    Option<&'a Ragdoll>,
);

/// The horizontal distance to the closest point of a tile.
fn tile_distance(settings: &GridSettings, id: TileId, point: Vec3) -> f32 {
    let (min, max) = settings.tile_bounds(id);
    let closest = flat(point).clamp(min, max);
    closest.distance(flat(point))
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// Someone who could be in the way.
#[derive(Clone, Copy)]
struct Person {
    entity: Entity,
    place: Vec3,
    velocity: Vec3,
}

impl Person {
    /// How far apart the centers of two people should be.
    const SPACE: f32 = 0.7;
}

/// Those who navigate are borrowed already, so the world does not show them.
fn walkers_as_people(walkers: &[Walker]) -> Vec<Person> {
    let person = |walker: &Walker| Person {
        entity: walker.0,
        place: walker.3.translation,
        velocity: walker.2.velocity(),
    };
    let upright = walkers.iter().filter(|walker| is_upright(walker.4));
    upright.map(person).collect()
}

fn is_upright(ragdoll: Option<&Ragdoll>) -> bool {
    !ragdoll.is_some_and(|ragdoll| ragdoll.state() == RagdollState::Down)
}

/// Everyone who is not lying on the ground.
fn people(world: &World, walkers: &[Person]) -> Vec<Person> {
    let mut people = walkers.to_vec();
    let mut query = world.query_filtered::<(
        Entity,
        &Transform,
        Option<&CharacterController>,
        Option<&Ragdoll>,
    ), (Without<Parent>, Without<Navigator>)>();
    for (entity, place, controller, ragdoll) in query.iter() {
        if (controller.is_some() || ragdoll.is_some()) && is_upright(ragdoll) {
            people.push(Person {
                entity,
                place: place.translation,
                velocity: controller.map_or(Vec3::ZERO, CharacterController::velocity),
            });
        }
    }
    people.sort_by_key(|person| person.entity);
    people
}

/// Turns the direction of someone who would bump into others.
fn avoid(person: &Person, movement: Vec3, people: &[Person]) -> Vec3 {
    /// Seconds that it looks ahead.
    const AHEAD: f32 = 1.2;

    let direction = movement.normalize_or_zero();
    let right = direction.cross(Vec3::Y);
    let mut steering = Vec3::ZERO;
    for other in people {
        let offset = other.place - person.place;
        if other.entity == person.entity || offset.length() > 4.0 || offset.y.abs() > 1.0 {
            continue;
        }
        let offset = flat(offset);
        let approach = movement - flat(other.velocity);
        let time = offset.dot(approach) / approach.length_squared().max(1e-4);
        if time <= 0.0 || time > AHEAD {
            continue;
        }
        let closest = offset - approach * time;
        let gap = closest.length();
        if gap >= Person::SPACE {
            continue;
        }
        // Everyone passes on the right if there is no better side, so that two people do
        // not dodge in the same direction.
        let side = match closest.dot(right) > 0.05 {
            true => -right,
            false => right,
        };
        let urgency = (1.0 - gap / Person::SPACE) * (1.0 - time / AHEAD);
        steering += side * urgency * 2.5;
    }
    (direction + steering).normalize_or(direction)
}

/// Where people can stand, according to the physics.
struct Surroundings<'a> {
    settings: NavigationSettings,
    obstacles: Vec<(&'a rapier::Collider, &'a Obstacle)>,
    /// The heights of everything in a column, and whether it can be walked on.
    surfaces: Vec<(f32, bool)>,
}

impl Space for Surroundings<'_> {
    fn floors(&mut self, x: f32, z: f32, floors: &mut Vec<f32>) {
        let mut surfaces = mem::take(&mut self.surfaces);
        surfaces.clear();
        self.find_surfaces(x, z, &mut surfaces);
        surfaces.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut above = f32::INFINITY;
        for (height, walkable) in &surfaces {
            // What has a surface is solid below it.
            let is_free = above - height > self.settings.height;
            if *walkable && is_free && self.has_room(Vec3::new(x, *height, z)) {
                floors.push(*height);
            }
            if above - height > 0.02 {
                above = *height;
            }
        }
        self.surfaces = surfaces;
    }
}

impl Surroundings<'_> {
    /// Everything that a ray from the sky enters.
    fn find_surfaces(&self, x: f32, z: f32, surfaces: &mut Vec<(f32, bool)>) {
        // Levels are full of round numbers. A ray along the side of a box would hit that side
        // rather than the top.
        let (x, z) = (x + 0.0013, z + 0.0017);
        let steepest = self.settings.max_slope.to_radians().cos();
        for (collider, Obstacle { min, max, .. }) in &self.obstacles {
            if x < min.x || x > max.x || z < min.z || z > max.z {
                continue;
            }
            // Some shapes are endless.
            let mut top = max.y.min(1000.0) + 0.1;
            let bottom = min.y.max(-1000.0) - 0.1;
            let shape = collider.shape();
            let mesh = shape.as_trimesh();
            // Only meshes can have several floors.
            for _ in 0..if mesh.is_some() { 32 } else { 1 } {
                let ray = Ray::new(vector(Vec3::new(x, top, z)), vector(Vec3::NEG_Y));
                let place = collider.position();
                let hit = shape.cast_ray_and_get_normal(place, &ray, top - bottom, false);
                let Some(hit) = hit else {
                    break;
                };
                top -= hit.time_of_impact;
                if !mesh.is_some_and(|mesh| mesh.is_backface(hit.feature)) {
                    surfaces.push((top, hit.normal.y >= steepest));
                }
                top -= 0.005;
            }
        }
    }

    /// Whether someone could stand there without touching anything.
    fn has_room(&self, feet: Vec3) -> bool {
        /// A path does not lead exactly through the centers of the columns.
        const MARGIN: f32 = 0.04;

        let NavigationSettings {
            radius,
            height,
            step_height,
            ..
        } = self.settings;
        let radius = radius + MARGIN;
        // Whatever is lower than a step is not in the way.
        let low = feet.y + step_height;
        let high = feet.y + height;
        let half = ((high - low) / 2.0 - radius).max(0.0);
        let capsule = rapier::Capsule::new_y(half, radius);
        let middle = Vec3::new(feet.x, (low + high) / 2.0, feet.z);
        let place = rapier::Pose::from_translation(vector(middle));
        !self
            .obstacles
            .iter()
            .any(|(collider, Obstacle { min, max, .. })| {
                let is_near = min.x <= feet.x + radius
                    && max.x >= feet.x - radius
                    && min.z <= feet.z + radius
                    && max.z >= feet.z - radius
                    && min.y <= high
                    && max.y >= low;
                is_near
                    && intersection_test(&place, &capsule, collider.position(), collider.shape())
                        .is_ok_and(|found| found.intersecting)
            })
    }
}

/// Makes a character with a [`CharacterController`] walk somewhere. See the
/// [module](self).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Navigator {
    /// In m/s.
    pub speed: f32,
    #[serde(skip)]
    goal: Option<Vec3>,
    #[serde(skip)]
    state: NavigatorState,
    /// The corners that are still ahead.
    #[serde(skip)]
    path: Vec<Vec3>,
    /// Whether the path leads to the goal.
    #[serde(skip)]
    complete: bool,
    /// Where the path began.
    #[serde(skip)]
    start: Vec3,
    /// The path is missing or outdated.
    #[serde(skip)]
    needs_path: bool,
    /// Steps since then.
    #[serde(skip)]
    waiting: u32,
    /// Steps on this path.
    #[serde(skip)]
    age: u32,
    /// How often in a row something was in the way.
    #[serde(skip)]
    doubts: u32,
    /// Seconds without progress.
    #[serde(skip)]
    stuck: f32,
    /// How often that has happened.
    #[serde(skip)]
    attempts: u32,
    /// Whether it controls the character.
    #[serde(skip)]
    moving: bool,
}

impl Component for Navigator {}

/// What a [`Navigator`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NavigatorState {
    /// It has nothing to do, and the game can move the character itself.
    #[default]
    Idle,
    /// It looks for a way, and may still walk along the previous one.
    Searching,
    Walking,
    Arrived,
    /// It is as close as it could get, or gave up.
    Blocked,
}

impl Navigator {
    pub fn new(speed: f32) -> Self {
        Self {
            speed,
            ..Default::default()
        }
    }

    /// Starts to walk to a point on the ground, or right next to it if nobody can stand there.
    /// Does nothing if that is where it already
    /// goes, or went last, so it can be called all the time.
    pub fn go_to(&mut self, goal: Vec3) {
        let is_same = self.goal.is_some_and(|known| known.distance(goal) < 0.1);
        if is_same || !goal.is_finite() {
            return;
        }
        self.goal = Some(goal);
        self.attempts = 0;
        self.stuck = 0.0;
        self.search_again();
    }

    /// Stays here, and forgets the destination.
    pub fn stop(&mut self) {
        self.goal = None;
        self.end(NavigatorState::Idle);
    }

    pub fn state(&self) -> NavigatorState {
        self.state
    }

    /// Where it is going, or went last.
    pub fn destination(&self) -> Option<Vec3> {
        self.goal
    }

    /// Whether it is still on its way.
    pub fn is_walking(&self) -> bool {
        matches!(
            self.state,
            NavigatorState::Searching | NavigatorState::Walking
        )
    }

    /// The corners that are still ahead.
    pub fn path(&self) -> &[Vec3] {
        &self.path
    }

    fn end(&mut self, state: NavigatorState) {
        self.state = state;
        self.path.clear();
        self.needs_path = false;
        self.waiting = 0;
    }

    fn search_again(&mut self) {
        if self.goal.is_some() && !self.needs_path {
            self.needs_path = true;
            self.waiting = 0;
            self.state = NavigatorState::Searching;
        }
    }

    fn follow(&mut self, path: Option<Path>, place: Vec3) {
        self.needs_path = false;
        self.waiting = 0;
        self.age = 0;
        self.doubts = 0;
        self.start = place;
        match path {
            Some(path) => {
                self.complete = path.complete;
                self.path = path.points;
                self.state = NavigatorState::Walking;
            }
            None => self.end(NavigatorState::Blocked),
        }
    }
}

/// Whether a body hangs on something that lets it move, like a door.
fn can_swing(simulation: &rapier::PhysicsWorld, body: rapier::RigidBodyHandle) -> bool {
    let mut joints = simulation.impulse_joints.attached_joints(body);
    // What hangs is always the second of the two.
    joints.any(|(_, second, _, joint)| {
        second == body && joint.data.locked_axes != rapier::JointAxesMask::LOCKED_FIXED_AXES
    })
}
