//! Characters that move: plays the animations of glTF models.
//!
//! Add an [`Animator`] to an entity with a [`ModelRenderer`] to play one of the model's
//! clips. Starting another blends into it:
//!
//! ```
//! use l2_engine::animation::Animator;
//!
//! let mut animator = Animator::new("walk");
//! // Within a fifth of a second.
//! animator.play("run", 0.2);
//! animator.play_once("jump", 0.1);
//! assert_eq!(animator.clip(), "jump");
//! ```
//!
//! Animations advance with every fixed update, right after
//! [`Game::fixed_update`](crate::Game::fixed_update), and are drawn smoothly in between.
//!
//! An entity with a [`Parent`] can be attached to one of the parent's bones with a
//! [`BoneAttachment`], such as a sword to a hand.

use std::{
    collections::{BTreeSet, HashMap},
    mem,
    sync::Arc,
};

use glam::{Affine3A, Quat};
pub use l2_animation::*;
use l2_ecs::{Commands, Component, Entity, With, Without, World};

use crate::{
    ModelRenderer, Transform,
    hierarchy::{Parent, world_transform},
};

/// Plays the animations of the entity's [`ModelRenderer`]. See the [module](self).
///
/// Clips are found by name. As long as the model has no such clip, nothing moves.
#[derive(Clone, Debug)]
pub struct Animator {
    /// 1 is the usual speed. Negative values play backwards.
    pub speed: f32,
    /// Each covers the ones before it more and more.
    layers: Vec<Layer>,
    turns: Vec<(String, Quat)>,
}

impl Component for Animator {}

#[derive(Clone, Debug)]
struct Layer {
    clip: String,
    /// Seconds from the start of the clip.
    time: f32,
    looping: bool,
    /// Seconds since this began to cover the previous layers.
    age: f32,
    /// How long that takes.
    fade: f32,
    ended: bool,
}

impl Default for Animator {
    /// Plays nothing yet.
    fn default() -> Self {
        Self {
            speed: 1.0,
            layers: Vec::new(),
            turns: Vec::new(),
        }
    }
}

impl Animator {
    /// If something else is started this often, the oldest is cut off.
    const MAX_LAYERS: usize = 8;

    /// Repeats a clip.
    pub fn new(clip: impl Into<String>) -> Self {
        let mut animator = Self::default();
        animator.play(clip, 0.0);
        animator
    }

    /// Repeats a clip from now on, after blending into it for `fade` seconds. Does
    /// nothing if that is what it already does, so it can be called all the time.
    pub fn play(&mut self, clip: impl Into<String>, fade: f32) {
        let clip = clip.into();
        if !self.looping() || self.clip() != clip {
            self.start(clip, fade, true);
        }
    }

    /// Plays a clip from the start, after which the character stays in its last pose.
    pub fn play_once(&mut self, clip: impl Into<String>, fade: f32) {
        self.start(clip.into(), fade, false);
    }

    fn start(&mut self, clip: String, fade: f32, looping: bool) {
        if self.layers.len() == Self::MAX_LAYERS {
            self.layers.remove(0);
        }
        self.layers.push(Layer {
            clip,
            time: 0.0,
            looping,
            age: 0.0,
            // There is nothing to blend with at first.
            fade: if self.layers.is_empty() { 0.0 } else { fade },
            ended: false,
        });
    }

    /// The name of the clip that was started last, or nothing.
    pub fn clip(&self) -> &str {
        self.layers.last().map_or("", |layer| &layer.clip)
    }

    /// Whether the clip repeats.
    pub fn looping(&self) -> bool {
        self.layers.last().is_some_and(|layer| layer.looping)
    }

    /// Whether a clip that [plays once](Self::play_once) has reached its end.
    pub fn finished(&self) -> bool {
        self.layers.last().is_some_and(|layer| layer.ended)
    }

    /// Seconds from the start of the clip.
    pub fn time(&self) -> f32 {
        self.layers.last().map_or(0.0, |layer| layer.time)
    }

    /// Jumps to another part of the clip.
    pub fn set_time(&mut self, time: f32) {
        if let Some(layer) = self.layers.last_mut() {
            layer.time = time;
            layer.ended = false;
        }
    }

    /// Turns a bone and everything attached to it, in addition to what the clips do. This
    /// lets a character look or aim at something. It stays that way until this is called
    /// again; [`Quat::IDENTITY`] ends it.
    ///
    /// The axes are those of the entity: around X, the character bends up and down, and
    /// around Y to the sides.
    pub fn turn_bone(&mut self, bone: &str, rotation: Quat) {
        match self.turns.iter_mut().find(|(name, _)| name == bone) {
            Some((_, turn)) => *turn = rotation,
            None => self.turns.push((bone.to_owned(), rotation)),
        }
    }

    fn advance(&mut self, dt: f32, rig: &Rig) {
        for layer in &mut self.layers {
            layer.age += dt;
            layer.time += dt * self.speed;
            // Without the clip, nobody should wait for its end.
            let duration = rig.clip(&layer.clip).map_or(0.0, Clip::duration);
            if !layer.looping {
                let end = if self.speed < 0.0 { 0.0 } else { duration };
                layer.ended = (layer.time - end) * self.speed.signum() >= 0.0;
                layer.time = layer.time.clamp(0.0, duration);
            } else if duration > 0.0 {
                layer.time = layer.time.rem_euclid(duration);
            } else {
                layer.time = 0.0;
            }
        }
        // What is completely covered does not matter anymore.
        if let Some(top) = self.layers.iter().rposition(|layer| layer.weight() == 1.0) {
            self.layers.drain(..top);
        }
    }

    fn pose(&self, rig: &Rig) -> Pose {
        let rest = rig.skeleton.rest_pose();
        let sample = |layer: &Layer| {
            let mut pose = rest.clone();
            if let Some(clip) = rig.clip(&layer.clip) {
                clip.sample(layer.time, &mut pose);
            }
            pose
        };
        let mut layers = self.layers.iter();
        let Some(first) = layers.next() else {
            return rest;
        };
        let mut pose = layers.fold(sample(first), |pose, layer| {
            pose.blend(&sample(layer), layer.weight())
        });
        for (bone, turn) in &self.turns {
            let Some(bone) = rig.skeleton.find(bone) else {
                continue;
            };
            if *turn == Quat::IDENTITY {
                continue;
            }
            // The rotation of a bone is relative to its parent.
            let parent = match rig.skeleton.bones()[bone].parent {
                Some(parent) => rig.place(&pose)[parent],
                None => rig.root,
            };
            let parent = to_transform(&parent).rotation;
            let rotation = &mut pose.0[bone].rotation;
            *rotation = (parent.inverse() * *turn * parent * *rotation).normalize();
        }
        pose
    }
}

impl Layer {
    /// How much of the previous layers it covers, starting and ending gently.
    fn weight(&self) -> f32 {
        if self.age >= self.fade {
            return 1.0;
        }
        let t = self.age / self.fade;
        t * t * (3.0 - 2.0 * t)
    }
}

/// Attaches an entity to the bone with this name of its [`Parent`]'s model. Its
/// [`Transform`] is relative to the bone.
///
/// Without such a bone, it is attached to the parent itself.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct BoneAttachment(pub String);

impl Component for BoneAttachment {}

/// Where a bone is in the world. `None` if the entity does not have a model with such a
/// bone, or is not in the world.
pub fn bone_transform(world: &World, entity: Entity, bone: &str) -> Option<Transform> {
    Some(world_transform(world, entity)? * bone_in_model(world, entity, bone)?)
}

/// Where a bone of the entity's model is, relative to the entity.
pub(crate) fn bone_in_model(world: &World, entity: Entity, bone: &str) -> Option<Transform> {
    if let Some(current) = world.get::<CurrentPose>(entity) {
        let index = current.rig.skeleton.find(bone)?;
        return Some(to_transform(&current.bones[index]));
    }
    let model = world.get::<ModelRenderer>(entity)?.0.contents();
    let index = model.rig.skeleton.find(bone)?;
    Some(to_transform(&model.rest[index]))
}

/// What the entity's own [`Transform`] is relative to, if that is a bone: the place of the
/// bone relative to the entity it belongs to.
pub(crate) fn attached_bone(world: &World, entity: Entity) -> Option<Transform> {
    let bone = world.get::<BoneAttachment>(entity)?;
    bone_in_model(world, world.get::<Parent>(entity)?.0, &bone.0)
}

fn to_transform(place: &Affine3A) -> Transform {
    let (scale, rotation, translation) = place.to_scale_rotation_translation();
    Transform {
        translation,
        // Something without a size does not have a direction.
        rotation: if rotation.is_finite() {
            rotation.normalize()
        } else {
            Quat::IDENTITY
        },
        scale,
    }
}

/// What an [`Animator`] has made of its model in the latest two fixed updates.
pub(crate) struct CurrentPose {
    rig: Arc<Rig>,
    previous: Pose,
    current: Pose,
    /// Where the bones of `current` are in the model.
    bones: Vec<Affine3A>,
}

impl Component for CurrentPose {}

impl CurrentPose {
    pub fn rig(&self) -> &Arc<Rig> {
        &self.rig
    }

    pub fn current(&self) -> &Pose {
        &self.current
    }

    pub fn bones(&self) -> &[Affine3A] {
        &self.bones
    }

    /// Shows something else than the animation.
    pub fn replace(&mut self, previous: Pose, current: Pose) {
        self.bones = self.rig.place(&current);
        self.previous = previous;
        self.current = current;
    }
}

/// Moves all characters.
#[derive(Default)]
pub(crate) struct Animations {
    /// Each problem is only reported once.
    reported: BTreeSet<String>,
}

impl Animations {
    /// Runs after every fixed update of the game, before the physics.
    pub fn step(&mut self, world: &mut World, dt: f32) {
        self.update(world, Some(dt));
    }

    /// Runs before drawing. Characters that are new, or whose model was replaced, do not
    /// have a pose yet.
    pub fn prepare(&mut self, world: &mut World) {
        self.update(world, None);
        let mut query = world.query::<(&BoneAttachment, &Parent)>();
        for (bone, parent) in query.iter() {
            if let Some(model) = world.get::<ModelRenderer>(parent.0) {
                let model = model.0.contents();
                let bones = model.rig.skeleton.bones();
                if model.rig.skeleton.find(&bone.0).is_none() {
                    let names = bones.iter().map(|bone| &*bone.name);
                    self.report("bone", &bone.0, names);
                }
            }
        }
    }

    fn update(&mut self, world: &mut World, dt: Option<f32>) {
        let mut commands = Commands::new();
        let mut query = world.query::<(
            Entity,
            &ModelRenderer,
            &mut Animator,
            Option<&mut CurrentPose>,
        )>();
        for (entity, model, animator, known) in query.iter() {
            let rig = &model.0.contents().rig;
            let known = known.filter(|known| Arc::ptr_eq(&known.rig, rig));
            if dt.is_none() && known.is_some() {
                continue;
            }
            for layer in &animator.layers {
                if rig.clip(&layer.clip).is_none() {
                    self.report("animation", &layer.clip, rig.clips.iter().map(Clip::name));
                }
            }
            for (bone, _) in &animator.turns {
                if rig.skeleton.find(bone).is_none() {
                    let names = rig.skeleton.bones().iter().map(|bone| &*bone.name);
                    self.report("bone", bone, names);
                }
            }
            animator.advance(dt.unwrap_or(0.0), rig);
            let pose = animator.pose(rig);
            let bones = rig.place(&pose);
            match known {
                Some(known) => {
                    known.previous = mem::replace(&mut known.current, pose);
                    known.bones = bones;
                }
                None => commands.insert(
                    entity,
                    CurrentPose {
                        rig: rig.clone(),
                        previous: pose.clone(),
                        current: pose,
                        bones,
                    },
                ),
            }
        }
        drop(query);

        let mut remove = |entity| commands.remove::<CurrentPose>(entity);
        type Still = (With<CurrentPose>, Without<Animator>);
        world
            .query_filtered::<Entity, Still>()
            .iter()
            .for_each(&mut remove);
        type Invisible = (With<CurrentPose>, Without<ModelRenderer>);
        world
            .query_filtered::<Entity, Invisible>()
            .iter()
            .for_each(&mut remove);
        commands.apply(world);
    }

    fn report<'a>(&mut self, what: &str, name: &str, known: impl Iterator<Item = &'a str>) {
        let known = known.filter(|name| !name.is_empty());
        let known = known.collect::<Vec<_>>().join(", ");
        let message = format!("a model has no {what} `{name}`; there are: {known}");
        if !self.reported.contains(&message) {
            log::warn!("{message}");
            self.reported.insert(message);
        }
    }
}

/// Where the bones of all animated models are drawn, relative to their entities. `alpha`
/// goes from the previous fixed update (0) to the latest one (1).
pub(crate) fn drawn_bones(world: &World, alpha: f32) -> HashMap<Entity, Vec<Affine3A>> {
    let mut query = world.query::<(Entity, &CurrentPose)>();
    let bones = query.iter().map(|(entity, pose)| {
        let between = pose.previous.blend(&pose.current, alpha);
        (entity, pose.rig.place(&between))
    });
    bones.collect()
}

/// Like [`attached_bone`], but at the time that is drawn.
pub(crate) fn drawn_bone(
    world: &World,
    drawn: &HashMap<Entity, Vec<Affine3A>>,
    entity: Entity,
) -> Option<Transform> {
    let bone = world.get::<BoneAttachment>(entity)?;
    let parent = world.get::<Parent>(entity)?.0;
    let Some(bones) = drawn.get(&parent) else {
        return bone_in_model(world, parent, &bone.0);
    };
    let rig = &world.get::<CurrentPose>(parent)?.rig;
    Some(to_transform(&bones[rig.skeleton.find(&bone.0)?]))
}

#[cfg(test)]
mod tests;
