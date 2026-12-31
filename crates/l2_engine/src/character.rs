//! Characters that walk: the player, or anyone else who does not just follow a path.
//!
//! A [`CharacterController`] moves its entity through the world. It climbs steps and
//! slopes, slides along walls, falls, jumps, crouches, rides on platforms and pushes what
//! is in its way. All it needs to know is where to go:
//!
//! ```no_run
//! use l2_engine::{Engine, KeyCode, Transform, math::Vec3};
//! use l2_engine::character::CharacterController;
//!
//! fn spawn_player(engine: &mut Engine) {
//!     engine.world.spawn((Transform::default(), CharacterController::default()));
//! }
//!
//! // In `Game::update`.
//! fn control_player(engine: &mut Engine) {
//!     for player in engine.world.query::<&mut CharacterController>().iter() {
//!         let input = &engine.input;
//!         player.movement = Vec3::X * input.axis(KeyCode::KeyA, KeyCode::KeyD) * 3.0;
//!         if input.key_just_pressed(KeyCode::Space) {
//!             player.jump();
//!         }
//!     }
//! }
//! ```
//!
//! The entity's [`Transform`] is where the feet are. The game can turn it as it likes, and
//! teleport it by changing the position. To the [physics](crate::physics), the character
//! is an upright capsule; a [`Collider`](crate::physics::Collider) is not needed, and
//! ignored if there is one.
//!
//! A character can be a [`Ragdoll`] at the same time. Then the controller only moves it
//! while the animation is in control. Characters with a [`Parent`] are not supported, and
//! stay where they are.

use std::collections::{BTreeMap, HashMap};

use glam::Vec3;
use l2_ecs::{Commands, Component, Entity, Without, World};
use rapier3d::{
    parry::query::{ShapeCastOptions, contact},
    prelude as rapier,
};
use serde::{Deserialize, Serialize};

use crate::{
    PreviousTransform, Transform,
    hierarchy::Parent,
    physics::{from_vector, is_rope, vector},
    ragdoll::{Ragdoll, lies_on_ground},
};

/// Moves an entity like someone who walks. See the [module](self).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CharacterController {
    /// In meters, like all lengths here.
    pub radius: f32,
    pub height: f32,
    pub crouched_height: f32,
    /// The highest step that is climbed without jumping.
    pub step_height: f32,
    /// The steepest ground that can be climbed, in degrees.
    pub max_slope: f32,
    pub jump_height: f32,
    /// How quickly the speed changes on the ground, in m/s².
    pub acceleration: f32,
    /// How much of that is left in the air, from 0 to 1.
    pub air_control: f32,
    /// In kilograms. Decides how well it pushes other things.
    pub mass: f32,

    /// Where to go, in m/s. The height is ignored. This stays the same until it is changed.
    #[serde(skip)]
    pub movement: Vec3,
    /// Whether to crouch. The character stands up again as soon as there is room.
    #[serde(skip)]
    pub crouch: bool,

    #[serde(skip)]
    state: State,
    /// Whether [`jump`](Self::jump) was called since the last step.
    #[serde(skip)]
    wants_jump: bool,
    #[serde(skip)]
    pub(crate) control: Control,
    /// How far it is drawn from where it really is, now and one step earlier.
    #[serde(skip)]
    offsets: [Vec3; 2],
}

/// Who decides where a character goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Control {
    /// The game, once per step.
    #[default]
    Own,
    /// Like `Own`. But first, it goes back to an earlier moment, and repeats what it has done
    /// since then.
    Corrected(Motion, Vec<Command>),
    /// Someone else, who sends commands. Each is one step. Without any, only its entity can
    /// be moved.
    Remote(Vec<Command>),
}

/// What a character does in one step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Command {
    pub movement: Vec3,
    pub jump: bool,
    pub crouch: bool,
}

/// Everything that decides where a character is after the next step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Motion {
    pub feet: Vec3,
    pub velocity: Vec3,
    pub grounded: bool,
    pub crouched: bool,
    pub jump: f32,
    pub airborne: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct State {
    velocity: Vec3,
    grounded: bool,
    crouched: bool,
    /// Seconds for which a jump is still wanted.
    jump: f32,
    /// Seconds since it stood on the ground.
    airborne: f32,
    /// How fast it hit the ground in the latest step, in m/s.
    landing: f32,
    /// The height that is shown, which changes gradually.
    height: Option<f32>,
    /// How far the view is behind the feet, after a step up or down.
    lag: f32,
    /// Both one step earlier.
    previous_eyes: Option<f32>,
}

impl Component for CharacterController {}

impl Default for CharacterController {
    /// An adult.
    fn default() -> Self {
        Self {
            radius: 0.3,
            height: 1.8,
            crouched_height: 1.15,
            step_height: 0.35,
            max_slope: 50.0,
            jump_height: 0.6,
            acceleration: 30.0,
            air_control: 0.25,
            mass: 75.0,
            movement: Vec3::ZERO,
            crouch: false,
            state: State::default(),
            wants_jump: false,
            control: Control::Own,
            offsets: [Vec3::ZERO; 2],
        }
    }
}

impl CharacterController {
    /// The eyes are this far below the top.
    const FOREHEAD: f32 = 0.12;

    /// Jumps in the next step, or a moment later if it is about to land.
    pub fn jump(&mut self) {
        self.state.jump = 0.12;
        self.wants_jump = true;
    }

    /// What it was told to do in the next step.
    pub(crate) fn command(&self) -> Command {
        Command {
            movement: self.movement,
            jump: self.wants_jump,
            crouch: self.crouch,
        }
    }

    fn obey(&mut self, command: &Command) {
        self.movement = command.movement;
        self.crouch = command.crouch;
        if command.jump {
            self.jump();
        }
    }

    pub(crate) fn motion(&self, feet: Vec3) -> Motion {
        let state = &self.state;
        Motion {
            feet,
            velocity: state.velocity,
            grounded: state.grounded,
            crouched: state.crouched,
            jump: state.jump,
            airborne: state.airborne,
        }
    }

    pub(crate) fn resume(&mut self, motion: &Motion) {
        let state = &mut self.state;
        state.velocity = motion.velocity;
        state.grounded = motion.grounded;
        state.crouched = motion.crouched;
        state.jump = motion.jump;
        state.airborne = motion.airborne;
    }

    /// How far from its entity it should be drawn. In [multiplayer](crate::multiplayer), it can
    /// turn out that a character is somewhere else, and this hides how it gets there. Add it to
    /// the position of the camera. `alpha` is [`Time::alpha`](crate::Time::alpha).
    pub fn offset(&self, alpha: f32) -> Vec3 {
        self.offsets[1].lerp(self.offsets[0], alpha)
    }

    /// How it really moves, in m/s.
    pub fn velocity(&self) -> Vec3 {
        self.state.velocity
    }

    /// Throws it somewhere.
    pub fn set_velocity(&mut self, velocity: Vec3) {
        self.state.velocity = velocity;
        self.state.grounded &= velocity.y <= 0.0;
    }

    /// Whether it stands on something.
    pub fn is_grounded(&self) -> bool {
        self.state.grounded
    }

    /// Whether it crouches, perhaps only because there is no room to stand.
    pub fn is_crouched(&self) -> bool {
        self.state.crouched
    }

    /// How fast it hit the ground in m/s, in the step in which it landed. 0 in all others.
    pub fn landing_speed(&self) -> f32 {
        self.state.landing
    }

    /// How high the eyes are above the feet. This glides over steps, and is smooth if
    /// `alpha` is [`Time::alpha`](crate::Time::alpha).
    pub fn eye_height(&self, alpha: f32) -> f32 {
        let current = self.eyes();
        let previous = self.state.previous_eyes.unwrap_or(current);
        previous + (current - previous) * alpha
    }

    fn eyes(&self) -> f32 {
        let height = self.state.height.unwrap_or(self.height);
        height - Self::FOREHEAD + self.state.lag
    }

    fn current_height(&self) -> f32 {
        match self.state.crouched {
            true => self.crouched_height.min(self.height),
            false => self.height,
        }
    }

    fn is_sensible(&self) -> bool {
        let lengths = [self.radius, self.height, self.crouched_height, self.mass];
        lengths.iter().all(|l| l.is_finite() && *l > 0.0) && self.movement.is_finite()
    }
}

/// Marks the capsules in the physics. Bodies of ragdolls have a number of their own there,
/// which starts at 1 and is never this large.
const MARK: u128 = u128::MAX;

/// Whether a collider is the capsule of a character.
pub(crate) fn is_character(collider: &rapier::Collider) -> bool {
    collider.user_data == MARK
}

/// What the physics know about all characters.
#[derive(Default)]
pub(crate) struct Characters {
    known: BTreeMap<Entity, Known>,
}

struct Known {
    /// None if the character has a ragdoll, which is solid itself.
    capsule: Option<Capsule>,
    ground: Option<rapier::ColliderHandle>,
    /// Where the feet were after the last step.
    place: Vec3,
    seen: bool,
}

struct Capsule {
    body: rapier::RigidBodyHandle,
    collider: rapier::ColliderHandle,
    size: (f32, f32),
}

/// A person who was run into: who, how hard, and where.
pub(crate) type Bump = (Entity, Vec3, Vec3);

/// The gap between the characters and everything else.
const GAP: f32 = 0.01;

impl Characters {
    /// Moves everyone. Runs before the simulation.
    pub fn step(
        &mut self,
        world: &mut World,
        simulation: &mut rapier::PhysicsWorld,
        entities: &mut HashMap<rapier::ColliderHandle, Entity>,
        gravity: f32,
        dt: f32,
    ) -> Vec<Bump> {
        let mut bumps = Vec::new();
        let mut commands = Commands::new();
        for known in self.known.values_mut() {
            known.seen = false;
        }

        type Walking<'a> = (
            Entity,
            &'a mut CharacterController,
            &'a mut Transform,
            Option<&'a Ragdoll>,
            Option<&'a mut PreviousTransform>,
        );
        let mut query = world.query_filtered::<Walking, Without<Parent>>();
        let mut characters: Vec<_> = query.iter().collect();
        // So that the same game gives the same result on every run.
        characters.sort_by_key(|(entity, ..)| *entity);
        for (entity, controller, transform, ragdoll, mut previous) in characters {
            if !controller.is_sensible() {
                continue;
            }
            if previous.is_none() {
                commands.insert(entity, PreviousTransform(*transform));
            }
            let is_new = !self.known.contains_key(&entity);
            let known = self.known.entry(entity).or_insert_with(|| Known {
                capsule: None,
                ground: None,
                place: transform.translation,
                seen: true,
            });
            known.seen = true;
            if ragdoll.is_some() != known.capsule.is_none() || is_new {
                if let Some(capsule) = known.capsule.take() {
                    simulation.remove_body(capsule.body);
                }
                if ragdoll.is_none() {
                    let capsule = Capsule::new(controller, transform.translation, simulation);
                    entities.insert(capsule.collider, entity);
                    known.capsule = Some(capsule);
                }
            }
            if is_new {
                // The simulation has not seen its surroundings yet.
                continue;
            }
            let offset = controller.offsets[0];
            controller.offsets = [offset * (-9.0 * dt).exp(), offset];
            if ragdoll.is_some_and(Ragdoll::in_control) {
                controller.state = State::default();
                controller.offsets = [Vec3::ZERO; 2];
                known.ground = None;
                known.place = transform.translation;
                continue;
            }
            if transform.translation.distance(known.place) > 1.0 {
                // It did not walk there.
                known.ground = None;
                controller.state.lag = 0.0;
            }

            let mut walk = Walk {
                entity,
                controller,
                feet: transform.translation,
                known,
                simulation,
                entities,
                bumps: &mut bumps,
                pushes: true,
                dt,
            };
            match std::mem::take(&mut walk.controller.control) {
                Control::Own => walk.advance(gravity),
                Control::Corrected(motion, commands) => {
                    let moved = walk.repeat(&motion, &commands, gravity);
                    // Those who are far away jump there.
                    if moved.length() < 2.0 {
                        let [now, before] = &mut walk.controller.offsets;
                        *now -= moved;
                        *before -= moved;
                    }
                    if let Some(previous) = &mut previous {
                        previous.0.translation += moved;
                    }
                    walk.advance(gravity);
                }
                Control::Remote(commands) => {
                    for command in &commands {
                        walk.controller.obey(command);
                        walk.advance(gravity);
                    }
                    walk.controller.control = Control::Remote(Vec::new());
                }
            }
            walk.controller.wants_jump = false;
            transform.translation = walk.feet;
            known.place = transform.translation;
            if let Some(capsule) = &mut known.capsule {
                capsule.follow(controller, transform.translation, simulation);
            }
        }
        drop(query);
        commands.apply(world);

        self.known.retain(|_, known| {
            if !known.seen
                && let Some(capsule) = &known.capsule
            {
                simulation.remove_body(capsule.body);
            }
            known.seen
        });
        bumps
    }
}

/// The capsule stands a little above the ground.
fn build_shape(radius: f32, height: f32) -> rapier::Capsule {
    let half = ((height - GAP) / 2.0 - radius).max(0.0);
    rapier::Capsule::new_y(half, radius)
}

fn center(feet: Vec3, shape: &rapier::Capsule) -> Vec3 {
    let half = shape.segment.b.y + shape.radius;
    feet + Vec3::Y * (GAP + half)
}

impl Capsule {
    fn new(
        controller: &CharacterController,
        feet: Vec3,
        simulation: &mut rapier::PhysicsWorld,
    ) -> Self {
        let size = (controller.radius, controller.current_height());
        let shape = build_shape(size.0, size.1);
        let place = vector(center(feet, &shape));
        let body = rapier::RigidBodyBuilder::kinematic_position_based().translation(place);
        let body = simulation.insert_body(body);
        let collider = rapier::ColliderBuilder::new(rapier::SharedShape::new(shape))
            .friction(0.4)
            .user_data(MARK)
            .active_events(rapier::ActiveEvents::COLLISION_EVENTS);
        // Doors and the like should notice it even though they do not move.
        let sensors = rapier::ActiveCollisionTypes::KINEMATIC_FIXED
            | rapier::ActiveCollisionTypes::KINEMATIC_KINEMATIC;
        let collider =
            collider.active_collision_types(rapier::ActiveCollisionTypes::default() | sensors);
        Self {
            body,
            collider: simulation.insert_collider(collider, Some(body)),
            size,
        }
    }

    fn follow(
        &mut self,
        controller: &CharacterController,
        feet: Vec3,
        simulation: &mut rapier::PhysicsWorld,
    ) {
        let size = (controller.radius, controller.current_height());
        let shape = build_shape(size.0, size.1);
        let place = center(feet, &shape);
        let body = &mut simulation.bodies[self.body];
        let jump = from_vector(body.translation()).distance(place) > 1.0;
        if size != self.size || jump {
            // Must not look like a very fast movement.
            body.set_translation(vector(place), true);
        }
        body.set_next_kinematic_translation(vector(place));
        if size != self.size {
            self.size = size;
            let collider = &mut simulation.colliders[self.collider];
            collider.set_shape(rapier::SharedShape::new(shape));
        }
    }
}

type Solid<'a> = dyn Fn(rapier::ColliderHandle, &rapier::Collider) -> bool + 'a;

/// What a character has run into.
#[derive(Clone, Copy, Debug)]
struct Hit {
    collider: rapier::ColliderHandle,
    point: Vec3,
    /// Points toward the character.
    normal: Vec3,
    /// How far it got before that.
    distance: f32,
}

/// One step of one character.
struct Walk<'a> {
    entity: Entity,
    controller: &'a mut CharacterController,
    feet: Vec3,
    known: &'a mut Known,
    simulation: &'a mut rapier::PhysicsWorld,
    entities: &'a HashMap<rapier::ColliderHandle, Entity>,
    bumps: &'a mut Vec<Bump>,
    /// Whether it moves what is in the way.
    pushes: bool,
    dt: f32,
}

impl Walk<'_> {
    /// Goes back to an earlier moment, and does something else since then. Returns how far that
    /// is from where it was.
    fn repeat(&mut self, motion: &Motion, commands: &[Command], gravity: f32) -> Vec3 {
        let before = self.feet;
        let now = self.controller.command();
        let seen = self.controller.state;
        self.feet = motion.feet;
        self.controller.resume(motion);
        self.pushes = false;
        for command in commands {
            self.controller.obey(command);
            self.advance(gravity);
        }
        self.pushes = true;
        // What only matters for the view goes on as it was.
        let state = &mut self.controller.state;
        state.height = seen.height;
        state.lag = seen.lag;
        state.previous_eyes = seen.previous_eyes;
        self.controller.obey(&now);
        self.feet - before
    }

    fn advance(&mut self, gravity: f32) {
        let dt = self.dt;
        let eyes = self.controller.eyes();
        self.controller.state.previous_eyes = Some(eyes);
        self.crouch_or_stand();

        let controller = &mut *self.controller;
        let state = &mut controller.state;
        let was_grounded = state.grounded;
        let mut velocity = state.velocity;
        let goal = flat(controller.movement);
        let grip = match was_grounded {
            true => controller.acceleration,
            false => controller.acceleration * controller.air_control,
        };
        velocity += (goal - flat(velocity)).clamp_length_max(grip.max(0.0) * dt);
        velocity.y += gravity * dt;
        // Those who are a moment too late have still earned their jump.
        if state.jump > 0.0 && state.airborne < 0.1 && gravity < 0.0 {
            velocity.y = (2.0 * -gravity * controller.jump_height.max(0.0)).sqrt();
            state.jump = 0.0;
            state.airborne = 1.0;
            state.grounded = false;
            self.known.ground = None;
        }
        state.jump = (state.jump - dt).max(0.0);
        let rises = velocity.y > 0.0;

        let platform = self.known.ground.map_or(Vec3::ZERO, |ground| {
            let body = self
                .simulation
                .colliders
                .get(ground)
                .and_then(|c| c.parent());
            let body = body.and_then(|body| self.simulation.bodies.get(body));
            let body = body.filter(|body| body.is_kinematic());
            body.map_or(Vec3::ZERO, |body| {
                from_vector(body.velocity_at_point(vector(self.feet)))
            })
        });
        if was_grounded && !rises {
            // The floor carries it.
            velocity.y = 0.0;
        }
        let shape = build_shape(self.controller.radius, self.controller.current_height());
        let start = self.feet;
        self.feet += self.escape(&shape);
        self.feet += self.sweep(&shape, self.feet, platform * dt).0;
        let before = self.feet;
        let walks = was_grounded && !rises;
        let (mut moved, hits) = self.slide(&shape, velocity * dt, walks);
        if self.pushes {
            self.push(&hits, velocity);
        }
        if walks && let Some(climbed) = self.climb(&shape, flat(velocity) * dt, moved) {
            moved = climbed;
        }
        self.feet += moved;

        // Those who walk stay on the ground, even if it goes down.
        let reach = match walks {
            true => self.controller.step_height.max(0.02),
            false => 0.02,
        };
        let floor = self.find_floor(&shape, reach).filter(|_| !rises);
        if let Some((_, distance)) = floor {
            self.feet.y -= distance;
        }

        let state = &mut self.controller.state;
        let falling = velocity.y;
        // Walls take away speed, but climbing a step does not add any.
        let own = (self.feet - before) / dt;
        velocity = flat(own).clamp_length_max(flat(velocity).length()) + Vec3::Y * velocity.y;
        if moved.y.abs() < 0.5 * (velocity.y * dt).abs() {
            // The head has hit something, or the feet something steep.
            velocity.y = moved.y / dt;
        }
        state.grounded = floor.is_some();
        state.landing = 0.0;
        if state.grounded {
            if !was_grounded {
                state.landing = -falling.min(0.0);
            }
            velocity.y = 0.0;
            state.airborne = 0.0;
        } else {
            state.airborne += dt;
        }
        state.velocity = velocity;

        // The feet jump up a step, but the eyes glide.
        if was_grounded && state.grounded {
            state.lag -= self.feet.y - start.y - platform.y * dt;
        }
        state.lag = state.lag.clamp(-0.4, 0.4) * (-14.0 * dt).exp();
        let goal = self.controller.current_height();
        let height = self.controller.state.height.unwrap_or(goal);
        let amount = 1.0 - (-12.0 * dt).exp();
        self.controller.state.height = Some(height + (goal - height) * amount);

        self.known.ground = floor.map(|(ground, _)| ground);
    }

    fn crouch_or_stand(&mut self) {
        let controller = &mut *self.controller;
        if controller.crouch {
            controller.state.crouched = true;
        } else if controller.state.crouched && self.has_room() {
            self.controller.state.crouched = false;
        }
    }

    /// Whether someone who crouches could stand up.
    fn has_room(&self) -> bool {
        let controller = &*self.controller;
        // Only the part above the shoulders of someone who crouches has to be free.
        let radius = controller.radius * 0.95;
        let low = controller.current_height();
        let extra = controller.height - low;
        let shape = rapier::Capsule::new_y((extra / 2.0).max(0.0), radius);
        let middle = self.feet + Vec3::Y * (low + extra / 2.0 - controller.radius);
        let place = rapier::Pose::from_translation(vector(middle));
        let solid = self.solid();
        let queries = self.queries(&solid);
        queries.intersect_shape(place, &shape).next().is_none()
    }

    /// Everything but the character itself, people on the ground, whom it steps over, and
    /// ropes, which it pushes aside.
    fn solid(&self) -> impl Fn(rapier::ColliderHandle, &rapier::Collider) -> bool + use<'_> {
        let (entity, entities) = (self.entity, self.entities);
        move |handle, collider| {
            let is_own = entities.get(&handle) == Some(&entity);
            !is_own && !lies_on_ground(collider) && !is_rope(collider)
        }
    }

    /// How far it has to move to get out of what it is stuck in.
    fn escape(&self, shape: &rapier::Capsule) -> Vec3 {
        let solid = self.solid();
        let queries = self.queries(&solid);
        let mut moved = Vec3::ZERO;
        for _ in 0..4 {
            let place = rapier::Pose::from_translation(vector(center(self.feet + moved, shape)));
            let around = rapier::Shape::compute_aabb(shape, &place);
            let mut deepest: Option<(f32, Vec3)> = None;
            for (handle, collider) in queries.intersect_aabb_conservative(around) {
                if collider.is_sensor() || !collider.is_enabled() || !solid(handle, collider) {
                    // The filter does not apply here.
                    continue;
                }
                let found = contact(&place, shape, collider.position(), collider.shape(), 0.0);
                let Ok(Some(found)) = found else {
                    continue;
                };
                // Not `found.dist`, which is wrong for half-spaces.
                let toward = from_vector(found.normal1);
                let distance = from_vector(found.point2 - found.point1).dot(toward);
                if distance < deepest.map_or(-1e-4, |(known, _)| known) {
                    deepest = Some((distance, toward));
                }
            }
            let Some((depth, toward)) = deepest else {
                break;
            };
            moved += toward * (depth - GAP);
        }
        // Not so fast that it looks like teleporting.
        moved.clamp_length_max(0.2)
    }

    fn queries<'a>(&'a self, solid: &'a Solid<'a>) -> rapier::QueryPipeline<'a> {
        let filter = rapier::QueryFilter {
            predicate: Some(solid),
            ..rapier::QueryFilter::new().exclude_sensors()
        };
        self.simulation.query_pipeline_with_filter(filter)
    }

    /// Moves in a straight line until something is in the way.
    fn sweep(&self, shape: &rapier::Capsule, feet: Vec3, movement: Vec3) -> (Vec3, Option<Hit>) {
        let distance = movement.length();
        if distance < 1e-6 {
            return (Vec3::ZERO, None);
        }
        let direction = movement / distance;
        // It stands on the floor at a distance of `GAP`. A little less keeps the floor from
        // stopping those who walk on it.
        let gap = if movement.y < 0.0 { GAP } else { 0.7 * GAP };
        let options = ShapeCastOptions {
            target_distance: gap,
            max_time_of_impact: distance,
            stop_at_penetration: false,
            compute_impact_geometry_on_penetration: true,
        };
        let place = rapier::Pose::from_translation(vector(center(feet, shape)));
        let solid = self.solid();
        let queries = self.queries(&solid);
        match queries.cast_shape(&place, vector(direction), shape, options) {
            Some((collider, hit)) => {
                let hit = Hit {
                    collider,
                    point: from_vector(hit.witness1),
                    normal: from_vector(hit.normal1),
                    distance: hit.time_of_impact,
                };
                (direction * hit.distance, Some(hit))
            }
            None => (movement, None),
        }
    }

    /// Moves along whatever is in the way. Returns how far it gets, and what that was.
    fn slide(&self, shape: &rapier::Capsule, wanted: Vec3, walks: bool) -> (Vec3, Vec<Hit>) {
        /// Keeps it from touching the same thing again right away.
        const NUDGE: f32 = 5e-4;

        let mut moved = Vec3::ZERO;
        let mut rest = wanted;
        let mut hits: Vec<Hit> = Vec::new();
        let mut normals: Vec<Vec3> = Vec::new();
        for _ in 0..5 {
            let (step, hit) = self.sweep(shape, self.feet + moved, rest);
            moved += step;
            let Some(hit) = hit else {
                break;
            };
            rest -= step;
            let mut normal = hit.normal;
            hits.push(hit);
            if walks && normal.y < self.steepest() {
                // Nobody walks up a wall.
                normal = flat(normal).normalize_or(normal);
            }
            moved += normal * NUDGE;
            rest -= normal * rest.dot(normal).min(0.0);
            // Not back into what it has just left.
            for other in &normals {
                if rest.dot(*other) < 0.0 {
                    let crease = normal.cross(*other).normalize_or_zero();
                    rest = crease * rest.dot(crease);
                }
            }
            normals.push(normal);
            if rest.dot(wanted) <= 0.0 {
                break;
            }
        }
        (moved, hits)
    }

    /// The least that a normal points upward where it can walk.
    fn steepest(&self) -> f32 {
        let slope = self.controller.max_slope.clamp(0.0, 89.0);
        slope.to_radians().cos()
    }

    /// Tries to get farther than `moved` by going over what is in the way.
    fn climb(&self, shape: &rapier::Capsule, wanted: Vec3, moved: Vec3) -> Option<Vec3> {
        let step = self.controller.step_height;
        let distance = wanted.length();
        let direction = wanted.try_normalize()?;
        let before = moved.dot(direction);
        if step <= 0.0 || before > 0.98 * distance {
            return None;
        }
        let (up, _) = self.sweep(shape, self.feet, Vec3::Y * step);
        let (ahead, _) = self.sweep(shape, self.feet + up, wanted);
        if ahead.dot(direction) < before + 0.1 * distance {
            return None;
        }
        let top = self.feet + up + ahead;
        let (down, hit) = self.sweep(shape, top, -up);
        let hit = hit?;
        // Its round end could roll over higher edges.
        let is_low = hit.point.y - self.feet.y < step + 2.0 * GAP;
        (is_low && self.is_walkable(&hit)).then_some(up + ahead + down)
    }

    /// The round end of the capsule touches the edge of a step at an angle. What counts is
    /// the surface behind the edge.
    fn is_walkable(&self, hit: &Hit) -> bool {
        let steepest = self.steepest();
        if hit.normal.y >= steepest {
            return true;
        }
        const ABOVE: f32 = 0.05;
        let behind = -flat(hit.normal).normalize_or_zero() * 0.01;
        let from = hit.point + behind + Vec3::Y * ABOVE;
        let ray = rapier::Ray::new(vector(from), vector(Vec3::NEG_Y));
        let solid = self.solid();
        let below = self
            .queries(&solid)
            .cast_ray_and_get_normal(&ray, 2.0 * ABOVE, true);
        below.is_some_and(|(_, surface)| {
            surface.time_of_impact > 0.0 && surface.normal.y >= steepest
        })
    }

    /// What it stands on, and how far that is below its feet.
    fn find_floor(
        &self,
        shape: &rapier::Capsule,
        reach: f32,
    ) -> Option<(rapier::ColliderHandle, f32)> {
        let (_, hit) = self.sweep(shape, self.feet, Vec3::NEG_Y * reach);
        let hit = hit.filter(|hit| self.is_walkable(hit))?;
        Some((hit.collider, hit.distance))
    }

    /// Moves what was in the way.
    fn push(&mut self, hits: &[Hit], velocity: Vec3) {
        /// In m/s. People notice if someone runs into them at this speed.
        const RUDE: f32 = 2.2;

        let mut pushed = Vec::new();
        for Hit {
            collider: handle,
            point,
            normal,
            ..
        } in hits
        {
            let entity = self.entities.get(handle).copied();
            let Some(body) = self.simulation.colliders[*handle].parent() else {
                continue;
            };
            let direction = flat(-*normal);
            if pushed.contains(&body) || direction.length() < 0.5 {
                // What it stands on is not in the way.
                continue;
            }
            pushed.push(body);
            let direction = direction.normalize();
            let mass = self.controller.mass;
            let body = &mut self.simulation.bodies[body];
            let theirs = from_vector(body.velocity_at_point(vector(*point)));
            let speed = (velocity - theirs).dot(direction);
            if body.is_dynamic() && speed > 0.0 {
                let heavy = mass / (mass + body.mass());
                let impulse = direction * speed * body.mass() * heavy;
                body.apply_impulse_at_point(vector(impulse), vector(*point), true);
            } else if speed > RUDE
                && let Some(entity) = entity
            {
                self.bumps
                    .push((entity, direction * speed * mass * 0.5, *point));
            }
        }
    }
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

#[cfg(test)]
mod tests;
