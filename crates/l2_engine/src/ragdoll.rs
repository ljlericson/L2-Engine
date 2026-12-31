//! Characters with a body of flesh and blood: they stagger, fall and get up again.
//!
//! Give a character with a [`ModelRenderer`] and an
//! [`Animator`](crate::animation::Animator) a [`Ragdoll`], and things that hit it have an
//! effect:
//!
//! ```no_run
//! use l2_engine::{Engine, Model, ModelRenderer, Transform, math::Vec3};
//! use l2_engine::{animation::Animator, ragdoll::Ragdoll};
//!
//! fn meet_someone(engine: &mut Engine, model: Model) {
//!     let person = engine.world.spawn((
//!         Transform::default(),
//!         ModelRenderer(model),
//!         Animator::new("idle"),
//!         Ragdoll::default(),
//!     ));
//!     // Not very polite.
//!     engine.physics.apply_impulse(person, Vec3::X * 150.0);
//! }
//! ```
//!
//! Usually, the body follows the animation exactly. When something is about to hit it, or
//! when it is [pushed](crate::physics::Physics::apply_impulse), the physics take over, and
//! nothing that happens from then on was animated by anyone. Muscles pull the body toward
//! the pose of the animation, but they only have a certain strength. The person tries to
//! stay on their feet by taking steps, rowing with the arms and leaning on walls, and holds
//! on to where it hurts. Those who fall catch themselves with their hands, and get up after
//! a while. In the end, the animation takes over again.
//!
//! While the physics are [in control](Ragdoll::in_control), they also move the entity. The
//! game should not do that then, except to teleport it.
//!
//! The body is solid, so the entity does not need a [`Collider`](crate::physics::Collider),
//! and one that it has is ignored. Other than that, it is an entity like any other for
//! [`Physics`](crate::physics::Physics): it is found by raycasts, and takes part in
//! collisions.
//!
//! This works for all models of people that stand upright while they are not animated, as
//! long as the bones have common names. Otherwise, name them in [`Ragdoll::bones`].

mod anatomy;
mod body;
mod feet;
mod figure;
mod mind;
mod rise;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use glam::{Quat, Vec3};
use l2_animation::{Pose, Rig};
use l2_ecs::{Commands, Component, Entity, World};
use l2_render::Solid;
use rapier3d::prelude as rapier;
use serde::{Deserialize, Serialize};

pub use anatomy::BodyPart;
use anatomy::{Anatomy, CHEST, PARTS, PELVIS};
use body::{Body, Motion, Threat};
pub(crate) use body::{Hooks, is_body_part, lies_on_ground};
pub(crate) use feet::Feet;
pub use feet::FootPlacement;
use figure::{Figure, flat, heading, rotation_vector, smooth};
use mind::{Decision, Mind, Phase, Situation};
use rise::Rise;

use crate::{
    ModelRenderer, PreviousTransform, Transform,
    animation::CurrentPose,
    hierarchy::{origin, world_transform},
};

/// Lets the physics move a character's body. See the [module](self).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ragdoll {
    /// Of the muscles and the sense of balance. 1 is a healthy adult, 0.3 someone who can
    /// barely stand, and 0 cannot move at all.
    pub strength: f32,
    /// In kilograms.
    pub mass: f32,
    /// The names of the model's bones for some parts of the body. The others are guessed.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bones: BTreeMap<BodyPart, String>,
    /// Never loses the balance, whatever happens: the body only follows the animation. It is
    /// still solid, and can be hit. This suits characters that are controlled by a player.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub steady: bool,
    #[serde(skip)]
    state: RagdollState,
    /// Seconds.
    #[serde(skip_serializing_if = "is_conscious")]
    unconscious: f32,
    /// How the body lies there, so that it still does after loading a saved game.
    #[serde(skip_serializing_if = "Option::is_none")]
    posture: Option<Posture>,
    /// What the body does on another computer, which this one only shows.
    #[serde(skip)]
    puppet: Option<RagdollState>,
}

fn is_conscious(unconscious: &f32) -> bool {
    *unconscious <= 0.0
}

/// A body that the physics are in control of. In the world.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Posture {
    state: RagdollState,
    root: Vec3,
    turns: [Quat; PARTS],
}

impl Component for Ragdoll {}

/// What the body of a [`Ragdoll`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RagdollState {
    /// It follows the animation.
    #[default]
    Animated,
    /// It was hit, and tries to stay on its feet.
    Balancing,
    Falling,
    /// It lies on the ground.
    Down,
    GettingUp,
    /// It goes back to the animation.
    Returning,
}

impl Default for Ragdoll {
    fn default() -> Self {
        Self {
            strength: 1.0,
            mass: 75.0,
            bones: BTreeMap::new(),
            steady: false,
            state: RagdollState::Animated,
            unconscious: 0.0,
            posture: None,
            puppet: None,
        }
    }
}

impl Ragdoll {
    pub fn state(&self) -> RagdollState {
        self.state
    }

    /// Whether the physics move the entity, rather than the game and its animations.
    pub fn in_control(&self) -> bool {
        self.state != RagdollState::Animated
    }

    /// Makes the person lose consciousness, and collapse. [`f32::INFINITY`] is forever.
    pub fn knock_out(&mut self, seconds: f32) {
        self.unconscious = self.unconscious.max(seconds);
    }

    /// Ends the effect of [`knock_out`](Self::knock_out).
    pub fn wake_up(&mut self) {
        self.unconscious = 0.0;
    }

    pub fn is_conscious(&self) -> bool {
        self.unconscious <= 0.0
    }

    /// Only shows what a body does on another computer.
    pub(crate) fn imitate(&mut self, state: RagdollState) {
        self.puppet = Some(state);
        self.posture = None;
        self.state = state;
    }

    fn only_follows(&self) -> bool {
        self.steady || self.puppet.is_some()
    }
}

/// The bodies of all characters.
#[derive(Default)]
pub(crate) struct Ragdolls {
    /// Ordered, so that the same game gives the same result on every run.
    dolls: BTreeMap<Entity, Doll>,
    /// Characters without a usable body, and what they were made from.
    unusable: BTreeMap<Entity, Origin>,
    pushes: Vec<(Entity, Vec3, Option<Vec3>)>,
    created: u64,
    /// Each problem is only reported once.
    reported: BTreeSet<String>,
}

/// A character's body. Everything is in the world.
pub(crate) struct Doll {
    origin: Origin,
    anatomy: Anatomy,
    body: Body,
    state: State,
    /// Of the entity.
    place: Transform,
    /// What the animation looks like there.
    animated: Figure,
    animated_pose: Pose,
    /// What the body looks like, and looked like one step earlier.
    figure: Figure,
    previous: Figure,
    /// The poses of the bones that do not belong to any part, while the physics are in
    /// control.
    held: Pose,
    /// What was shown last.
    shown: Pose,
}

/// What a body was made from. If this changes, a new one is needed.
#[derive(Clone)]
struct Origin {
    rig: Arc<Rig>,
    scale: f32,
    mass: f32,
    bones: BTreeMap<BodyPart, String>,
}

impl PartialEq for Origin {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.rig, &other.rig)
            && self.scale == other.scale
            && self.mass == other.mass
            && self.bones == other.bones
    }
}

enum State {
    Animated,
    Physical(Mind),
    Rising(Rise),
    /// Since some seconds.
    Returning(f32),
}

impl State {
    fn describe(&self) -> RagdollState {
        match self {
            Self::Animated => RagdollState::Animated,
            Self::Physical(mind) => match mind.phase {
                Phase::Balancing => RagdollState::Balancing,
                Phase::Falling => RagdollState::Falling,
                Phase::Down => RagdollState::Down,
            },
            Self::Rising(_) => RagdollState::GettingUp,
            Self::Returning(_) => RagdollState::Returning,
        }
    }
}

impl Ragdolls {
    #[cfg(test)]
    pub fn doll(&self, entity: Entity) -> &Doll {
        &self.dolls[&entity]
    }

    /// The bodies of everyone, each with the colliders of its parts.
    pub fn colliders(&self) -> impl Iterator<Item = (Entity, [rapier::ColliderHandle; PARTS])> {
        let dolls = self.dolls.iter();
        dolls.map(|(entity, doll)| (*entity, doll.body.colliders()))
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.dolls.contains_key(&entity)
    }

    pub fn mass(&self, entity: Entity) -> Option<f32> {
        Some(self.dolls.get(&entity)?.origin.mass)
    }

    /// Which part of a body a collider is.
    pub fn part(&self, collider: &rapier::Collider) -> Option<BodyPart> {
        body::part(collider).map(|part| BodyPart::ALL[part])
    }

    /// The name of the bone that moves a part of a body.
    pub fn bone(&self, entity: Entity, part: BodyPart) -> Option<&str> {
        let doll = self.dolls.get(&entity)?;
        let bone = doll.anatomy.bones[part as usize];
        Some(&doll.origin.rig.skeleton.bones()[bone].name)
    }

    /// Adds all parts of the bodies at the time that is drawn. `id` makes a number from an
    /// entity and one of its parts.
    pub fn add_solids(
        &self,
        alpha: f32,
        dt: f32,
        id: impl Fn(Entity, usize) -> u64,
        solids: &mut Vec<Solid>,
    ) {
        for (entity, doll) in &self.dolls {
            let figure = doll.previous.blend(&doll.figure, alpha);
            let joints = figure.joints();
            let (before, after) = (doll.previous.joints(), doll.figure.joints());
            for part in 0..PARTS {
                let (shape, center, turn) = doll.anatomy.flesh[part].solid(doll.origin.scale);
                let rotation = figure.turns[part];
                let turns = [doll.previous.turns[part], doll.figure.turns[part]];
                let way = after[part] + turns[1] * center - before[part] - turns[0] * center;
                solids.push(Solid {
                    id: id(*entity, part + 1),
                    shape,
                    position: joints[part] + rotation * center,
                    rotation: (rotation * turn).normalize(),
                    // Those who are put somewhere else do not fly there.
                    velocity: (way / dt).clamp_length_max(20.0),
                    spin: rotation_vector(turns[1] * turns[0].inverse()) / dt,
                });
            }
        }
    }

    /// Changes the speed of a body in the next step.
    pub fn push(&mut self, entity: Entity, impulse: Vec3, point: Option<Vec3>) {
        self.pushes.push((entity, impulse, point));
    }

    /// Runs at the beginning of a step. Creates and removes bodies, and finds out what the
    /// animations look like. Everything else in the step sees the bodies as they are.
    pub fn read(
        &mut self,
        world: &mut World,
        simulation: &mut rapier::PhysicsWorld,
        entities: &mut HashMap<rapier::ColliderHandle, Entity>,
    ) {
        let mut commands = Commands::new();
        let mut query = world.query::<(Entity, &Ragdoll)>();
        let mut found: Vec<_> = query.iter().map(|(entity, _)| entity).collect();
        drop(query);
        found.sort();
        for entity in &found {
            self.read_one(*entity, world, simulation, entities, &mut commands);
        }
        commands.apply(world);
        self.dolls.retain(|entity, doll| {
            let keep = found.binary_search(entity).is_ok();
            if !keep {
                doll.body.remove(simulation);
            }
            keep
        });
        self.unusable
            .retain(|entity, _| found.binary_search(entity).is_ok());
    }

    fn read_one(
        &mut self,
        entity: Entity,
        world: &World,
        simulation: &mut rapier::PhysicsWorld,
        entities: &mut HashMap<rapier::ColliderHandle, Entity>,
        commands: &mut Commands,
    ) {
        let parts = (
            world.get::<Ragdoll>(entity),
            world_transform(world, entity),
            world.get_mut::<CurrentPose>(entity),
            world.get::<ModelRenderer>(entity),
        );
        let (Some(settings), Some(place), Some(mut pose), Some(model)) = parts else {
            // Not visible, so it does not have a body either.
            if let Some(doll) = self.dolls.remove(&entity) {
                doll.body.remove(simulation);
            }
            if world.get::<crate::animation::Animator>(entity).is_none() {
                self.report("a ragdoll does nothing without an animator".into());
            }
            return;
        };
        let source = Origin {
            rig: pose.rig().clone(),
            scale: place.scale.abs().element_sum() / 3.0,
            mass: settings.mass,
            bones: settings.bones.clone(),
        };
        if self
            .dolls
            .get(&entity)
            .is_some_and(|doll| doll.origin != source)
        {
            let old = self.dolls.remove(&entity);
            old.unwrap().body.remove(simulation);
        }
        if let Some(doll) = self.dolls.get_mut(&entity) {
            doll.read(&place, &mut pose, simulation);
            return;
        }
        if self.unusable.get(&entity) == Some(&source) {
            return;
        }

        let model = model.0.contents();
        let sensible = source.mass > 0.0 && source.scale > 0.0;
        let anatomy = match sensible {
            true => Anatomy::new(&source.rig, &model.surface, &source.bones),
            false => Err("its size or mass makes no sense".into()),
        };
        let anatomy = match anatomy {
            Ok(anatomy) => anatomy,
            Err(problem) => {
                self.report(format!("a model cannot be a ragdoll: {problem}"));
                self.unusable.insert(entity, source);
                return;
            }
        };
        let animated = Figure::from_bones(&anatomy, pose.bones(), &place);
        let figure = match settings.posture {
            Some(Posture { root, turns, .. }) => Figure {
                root,
                turns,
                anchors: animated.anchors,
            },
            None => animated,
        };
        self.created += 1;
        let Origin { scale, mass, .. } = source;
        let body = Body::new(self.created, &anatomy, &figure, scale, mass, simulation);
        entities.extend(body.colliders().map(|collider| (collider, entity)));
        if world.get::<PreviousTransform>(entity).is_none()
            && let Some(transform) = world.get::<Transform>(entity)
        {
            commands.insert(entity, PreviousTransform(*transform));
        }
        let animated_pose = pose.current().clone();
        self.unusable.remove(&entity);
        let mut doll = Doll {
            origin: source,
            anatomy,
            body,
            state: State::Animated,
            place,
            animated,
            figure,
            previous: figure,
            held: animated_pose.clone(),
            shown: animated_pose.clone(),
            animated_pose,
        };
        if let Some(posture) = settings.posture {
            doll.resume(posture.state, simulation);
            pose.replace(doll.shown.clone(), doll.shown.clone());
        }
        self.dolls.insert(entity, doll);
    }

    fn report(&mut self, message: String) {
        if !self.reported.contains(&message) {
            log::warn!("{message}");
            self.reported.insert(message);
        }
    }

    /// Runs right before the simulation.
    pub fn act(&mut self, world: &World, simulation: &mut rapier::PhysicsWorld, dt: f32) {
        let pushes = std::mem::take(&mut self.pushes);
        if self.dolls.is_empty() {
            return;
        }
        let threats = Threat::find_all(dt, simulation);
        for (entity, doll) in &mut self.dolls {
            let Some(mut settings) = world.get_mut::<Ragdoll>(*entity) else {
                continue;
            };
            settings.unconscious = (settings.unconscious - dt).max(0.0);
            let pushes = pushes.iter().filter(|(pushed, ..)| pushed == entity);
            let steady = settings.only_follows() && matches!(doll.state, State::Animated);
            for (_, impulse, point) in pushes.filter(|_| !steady) {
                doll.push(*impulse, *point, dt, simulation);
            }
            doll.act(&settings, &threats, simulation, dt);
            let lying = matches!(
                settings.puppet.unwrap_or(doll.state.describe()),
                RagdollState::Down | RagdollState::GettingUp
            );
            doll.body.set_lying(lying, simulation);
        }
    }

    /// Something has hit a collider that belongs to one of the bodies.
    pub fn feel(
        &mut self,
        entity: Entity,
        collider: rapier::ColliderHandle,
        point: Vec3,
        momentum: Vec3,
        simulation: &rapier::PhysicsWorld,
    ) {
        if let Some(doll) = self.dolls.get_mut(&entity)
            && let State::Physical(mind) = &mut doll.state
            && let Some(part) = doll.body.colliders().iter().position(|c| *c == collider)
        {
            let motion = doll.body.motion(&doll.figure.anchors, simulation);
            let force = momentum.length() / doll.origin.mass;
            mind.feel(part, point, -momentum, force, &motion);
        }
    }

    /// Runs right after the simulation. Shows what has become of the bodies.
    pub fn write(&mut self, world: &World, simulation: &rapier::PhysicsWorld) {
        for (entity, doll) in &mut self.dolls {
            doll.settle(simulation);
            let state = doll.state.describe();
            if let Some(mut ragdoll) = world.get_mut::<Ragdoll>(*entity) {
                ragdoll.state = ragdoll.puppet.unwrap_or(state);
                ragdoll.posture = doll.posture();
            }
            if state == RagdollState::Animated {
                continue;
            }

            let Doll { place, anatomy, .. } = &*doll;
            let rig = &doll.origin.rig;
            // The entity itself stands still between the two, so that there is only one
            // movement to blend.
            let previous = doll.previous.to_pose(anatomy, rig, &doll.shown, place);
            let rest = match doll.state {
                State::Returning(time) => {
                    let amount = Doll::returned(time);
                    &doll.held.blend(&doll.animated_pose, amount)
                }
                _ => &doll.held,
            };
            let current = doll.figure.to_pose(anatomy, rig, rest, place);
            if let Some(mut pose) = world.get_mut::<CurrentPose>(*entity) {
                pose.replace(previous, current.clone());
            }
            doll.shown = current;

            let local = match origin(world, *entity) {
                Some(origin) => doll.place.relative_to(&origin),
                None => doll.place,
            };
            if let Some(mut transform) = world.get_mut::<Transform>(*entity) {
                transform.translation = local.translation;
                transform.rotation = local.rotation;
                if let Some(mut previous) = world.get_mut::<PreviousTransform>(*entity) {
                    previous.0 = *transform;
                }
            }
            // Rounding makes this a little different. It must not look like the game has
            // moved it.
            if let Some(place) = world_transform(world, *entity) {
                doll.place = place;
            }
        }
    }
}

impl Doll {
    /// How far the body has returned to the animation after some seconds.
    fn returned(time: f32) -> f32 {
        smooth(time, 0.0, 0.4)
    }

    fn read(
        &mut self,
        place: &Transform,
        pose: &mut CurrentPose,
        simulation: &mut rapier::PhysicsWorld,
    ) {
        self.animated = Figure::from_bones(&self.anatomy, pose.bones(), place);
        self.animated_pose = pose.current().clone();
        if matches!(self.state, State::Animated) {
            self.place = *place;
            return;
        }
        if *place != self.place {
            self.figure = self.figure.moved(&self.place, place);
            if self.body.is_physical() {
                self.body.shift(&self.figure, simulation);
            }
            self.place = *place;
        }
        // Until the end of the step, everyone should see the body as it is.
        pose.replace(self.shown.clone(), self.shown.clone());
    }

    /// What is needed to [`resume`](Self::resume) this later.
    fn posture(&self) -> Option<Posture> {
        let state = match self.state.describe() {
            // As good as standing.
            RagdollState::Animated | RagdollState::Returning => return None,
            RagdollState::GettingUp => RagdollState::Down,
            state => state,
        };
        Some(Posture {
            state,
            root: self.figure.root,
            turns: self.figure.turns,
        })
    }

    /// Continues with a body that is already where it should be.
    fn resume(&mut self, state: RagdollState, simulation: &mut rapier::PhysicsWorld) {
        // It does not matter how long a step is if nothing moves.
        self.let_go(self.figure, 1.0, simulation);
        if let State::Physical(mind) = &mut self.state {
            match state {
                RagdollState::Down => mind.enter(Phase::Down),
                RagdollState::Falling => mind.enter(Phase::Falling),
                _ => {}
            }
        }
        let rig = &self.origin.rig;
        self.shown = self
            .figure
            .to_pose(&self.anatomy, rig, &self.held, &self.place);
    }

    /// Lets the physics take over. `goal` is where the body would have been after the step.
    fn let_go(&mut self, goal: Figure, dt: f32, simulation: &mut rapier::PhysicsWorld) -> Motion {
        if matches!(self.state, State::Animated) {
            self.held = self.animated_pose.clone();
        }
        self.body.let_go(&goal, dt, simulation);
        let motion = self.body.motion(&goal.anchors, simulation);
        if !matches!(self.state, State::Physical(_)) {
            self.figure.anchors = goal.anchors;
            self.state =
                State::Physical(Mind::new(&motion, self.anatomy.ankle * self.origin.scale));
        }
        motion
    }

    fn push(
        &mut self,
        impulse: Vec3,
        point: Option<Vec3>,
        dt: f32,
        simulation: &mut rapier::PhysicsWorld,
    ) {
        if !impulse.is_finite() || point.is_some_and(|point| !point.is_finite()) {
            return;
        }
        let goal = match self.state {
            State::Animated => self.animated,
            _ => self.figure,
        };
        let motion = self.let_go(goal, dt, simulation);
        let part = self.body.push(impulse, point, &motion, simulation);
        if let State::Physical(mind) = &mut self.state
            && let (Some(part), Some(point)) = (part, point)
        {
            let force = impulse.length() / self.origin.mass;
            mind.feel(part, point, -impulse, force, &motion);
        }
    }

    fn act(
        &mut self,
        settings: &Ragdoll,
        threats: &[Threat],
        simulation: &mut rapier::PhysicsWorld,
        dt: f32,
    ) {
        self.previous = self.figure;
        // Where the body goes without the physics.
        let next = match &mut self.state {
            State::Animated => Some(self.animated),
            State::Physical(_) => None,
            State::Rising(rise) => Some(match rise.advance(dt, &self.animated) {
                Some(figure) => figure,
                None => {
                    self.state = State::Animated;
                    self.animated
                }
            }),
            State::Returning(time) => {
                let before = Self::returned(*time);
                *time += dt;
                // What is left of the way, not of the whole.
                let amount = (Self::returned(*time) - before) / (1.0 - before).max(1e-3);
                let figure = self.figure.blend(&self.animated, amount.min(1.0));
                if Self::returned(*time) >= 1.0 {
                    self.state = State::Animated;
                }
                Some(figure)
            }
        };
        let conscious = settings.is_conscious();
        if let Some(next) = next {
            let falls = !conscious || settings.strength < 0.05;
            let falls = falls || self.body.is_threatened(threats, simulation);
            if !falls || settings.only_follows() {
                self.body.follow(&next, simulation);
                self.figure = next;
                return;
            }
            self.let_go(next, dt, simulation);
        }

        let State::Physical(mind) = &mut self.state else {
            return;
        };
        if self.body.is_asleep(simulation) && !conscious {
            return;
        }
        let motion = self.body.motion(&self.figure.anchors, simulation);
        let situation = Situation {
            dt,
            anatomy: &self.anatomy,
            scale: self.origin.scale,
            animated: &self.animated,
            place: &self.place,
            strength: settings.strength.max(0.0),
            conscious,
        };
        match mind.act(&motion, &situation, &self.body, simulation) {
            Decision::Continue => {}
            Decision::Return => {
                self.state = State::Returning(0.0);
                self.body.follow(&motion.figure, simulation);
            }
            Decision::GetUp => {
                let ankle = self.anatomy.ankle * self.origin.scale;
                let ground = |point: Vec3| self.body.ground(point, 1.0, simulation);
                let (rise, place) = Rise::new(&motion.figure, ankle, ground);
                self.state = State::Rising(rise);
                self.place.translation = place.translation;
                self.place.rotation = self.entity_turn(place.rotation);
                self.body.follow(&motion.figure, simulation);
            }
        }
    }

    /// How the entity is turned if the body faces along the Z axis of `heading`.
    fn entity_turn(&self, heading: Quat) -> Quat {
        (heading * self.anatomy.facing.inverse()).normalize()
    }

    /// Finds out where the body is now.
    fn settle(&mut self, simulation: &rapier::PhysicsWorld) {
        let State::Physical(mind) = &self.state else {
            return;
        };
        let motion = self.body.motion(&self.figure.anchors, simulation);
        if self.body.is_broken(&motion, simulation) {
            log::warn!("a ragdoll fell apart and was put together again");
            assert!(!cfg!(test), "it fell apart");
            self.state = State::Returning(0.0);
            return;
        }
        self.figure = motion.figure;

        // The entity follows the pelvis along the ground.
        let pelvis = motion.joints[PELVIS];
        let standing = self.animated.root.y - self.place.translation.y;
        let ground = self.body.ground(pelvis, 1.2 * standing, simulation);
        let turn = match mind.phase {
            Phase::Balancing => mind.heading(),
            _ => {
                let forward =
                    motion.figure.turns[PELVIS] * Vec3::Z + motion.figure.turns[CHEST] * Vec3::Z;
                match forward.y.abs() < 1.2 {
                    true => heading(forward),
                    false => self.place.rotation * self.anatomy.facing,
                }
            }
        };
        let turn = self.entity_turn(turn);
        let usual = self.place.rotation.inverse() * (self.animated.root - self.place.translation);
        self.place.translation = pelvis - flat(turn * usual);
        self.place.translation.y = ground.unwrap_or(pelvis.y - standing);
        self.place.rotation = turn;
    }
}

const _: () = assert!(PARTS == BodyPart::ALL.len());
