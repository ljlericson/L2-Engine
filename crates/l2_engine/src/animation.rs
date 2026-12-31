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
//! # Walking and running
//!
//! With [`Animator::blend`], a character can move at any speed between those that its clips
//! were made for, without sliding feet.
//!
//! # Several things at once
//!
//! [`Animator::play_over`] lets a part of the body do something else than the rest, such as
//! reloading while walking, and [`Animator::turn_bone`] lets it aim or look somewhere. With
//! [`FootPlacement`], the feet stand on whatever is below them.
//!
//! # Events
//!
//! [`AnimationEvents`] name moments in clips, for example when a foot touches the ground, and
//! [`Animator::events`] tells the game when they happen.
//!
//! # Timing
//!
//! Animations advance with every fixed update, right after
//! [`Game::fixed_update`](crate::Game::fixed_update), and are drawn smoothly in between.
//!
//! An entity with a [`Parent`] can be attached to one of the parent's bones with a
//! [`BoneAttachment`], such as a sword to a hand.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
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

pub use crate::ragdoll::FootPlacement;

/// Plays the animations of the entity's [`ModelRenderer`]. See the [module](self).
///
/// Clips are found by name. As long as the model has no such clip, nothing moves.
#[derive(Clone, Debug)]
pub struct Animator {
    /// 1 is the usual speed. Negative values play backwards. This has no effect on what is
    /// played [over](Self::play_over) it.
    pub speed: f32,
    /// Each covers the ones before it more and more.
    layers: Vec<Layer>,
    overlays: Vec<Overlay>,
    turns: Vec<(String, Quat)>,
    /// What has happened in the latest step.
    events: Vec<String>,
}

impl Component for Animator {}

#[derive(Clone, Debug)]
struct Layer {
    movement: Movement,
    /// Seconds from the start of the clip. For a blend, how much of the cycle is over, from
    /// 0 to 1.
    time: f32,
    /// Where the time was before the latest step, and where it went from there, even if that
    /// is beyond the end.
    passed: [f32; 2],
    looping: bool,
    /// Seconds since this began to cover the previous layers.
    age: f32,
    /// How long that takes.
    fade: f32,
    ended: bool,
}

#[derive(Clone, Debug)]
enum Movement {
    Clip(String),
    Blend(Blend),
}

/// Several clips that become one, depending on a value.
#[derive(Clone, Debug)]
struct Blend {
    /// Each with its value, from the lowest to the highest.
    clips: Vec<(String, f32)>,
    value: f32,
    /// The value moves there.
    goal: f32,
    /// Seconds, for clips that stand still.
    still: f32,
}

/// Something that a part of the body does.
#[derive(Clone, Debug)]
struct Overlay {
    bone: String,
    layers: Vec<Layer>,
    /// How far it is on the way from nothing (0) to covering the rest (1).
    progress: f32,
    /// How long that takes.
    fade: f32,
    ending: bool,
}

impl Default for Animator {
    /// Plays nothing yet.
    fn default() -> Self {
        Self {
            speed: 1.0,
            layers: Vec::new(),
            overlays: Vec::new(),
            turns: Vec::new(),
            events: Vec::new(),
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
        repeat(&mut self.layers, clip.into(), fade);
    }

    /// Plays a clip from the start, after which the character stays in its last pose.
    pub fn play_once(&mut self, clip: impl Into<String>, fade: f32) {
        start(&mut self.layers, Movement::Clip(clip.into()), fade, false);
    }

    /// Repeats a mixture of the two clips whose values are closest to `value`, after
    /// blending into it for `fade` seconds. Usually, the values are the speeds in m/s that
    /// the clips were made for:
    ///
    /// ```
    /// # use l2_engine::animation::Animator;
    /// # let (mut animator, speed) = (Animator::default(), 2.0);
    /// // Run this in every fixed update.
    /// animator.blend(&[("idle", 0.0), ("walk", 1.4), ("run", 4.0)], speed, 0.2);
    /// ```
    ///
    /// A clip with a negative value is played backwards. The clips are played as fast as
    /// needed for the value, and at the same point of their cycle. So in all of them, the
    /// same foot should touch the ground at the start. One with the value 0 has its own time.
    ///
    /// If this is what it already does, only the value changes. Getting from one clip to the
    /// next takes at least `fade` seconds.
    pub fn blend(&mut self, clips: &[(&str, f32)], value: f32, fade: f32) {
        if let Some(Layer {
            movement: Movement::Blend(blend),
            fade: known,
            ..
        }) = self.layers.last_mut()
            && blend.clips.len() == clips.len()
            && blend
                .clips
                .iter()
                .zip(clips)
                .all(|(a, b)| a.0 == b.0 && a.1 == b.1)
        {
            blend.goal = value;
            *known = fade;
            return;
        }
        debug_assert!(clips.is_sorted_by_key(|(_, value)| *value), "not sorted");
        let blend = Blend {
            clips: clips
                .iter()
                .map(|(clip, value)| ((*clip).to_owned(), *value))
                .collect(),
            value,
            goal: value,
            still: 0.0,
        };
        start(&mut self.layers, Movement::Blend(blend), fade, true);
    }

    /// The name of the clip that was started last, or nothing. Of a
    /// [mixture](Self::blend), it is the clip with the greatest share.
    pub fn clip(&self) -> &str {
        self.layers.last().map_or("", Layer::clip)
    }

    /// Whether the clip repeats.
    pub fn looping(&self) -> bool {
        self.layers.last().is_some_and(|layer| layer.looping)
    }

    /// Whether a clip that [plays once](Self::play_once) has reached its end.
    pub fn finished(&self) -> bool {
        self.layers.last().is_some_and(|layer| layer.ended)
    }

    /// Seconds from the start of the clip. For a [mixture](Self::blend), how much of the
    /// cycle is over, from 0 to 1.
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

    pub(crate) fn is_blend(&self) -> bool {
        let last = self.layers.last();
        last.is_some_and(|layer| matches!(layer.movement, Movement::Blend(_)))
    }

    /// Repeats a clip with only a part of the body: this bone, and everything attached to
    /// it. The rest goes on with whatever else is played. It takes `fade` seconds to begin.
    ///
    /// Does nothing if that is what it already does. Every bone can do something else.
    /// Where they overlap, the one that was started last wins.
    pub fn play_over(&mut self, bone: &str, clip: impl Into<String>, fade: f32) {
        let overlay = self.overlay(bone, fade);
        repeat(&mut overlay.layers, clip.into(), fade);
    }

    /// Like [`play_over`](Self::play_over), but plays the clip once, from the start. When it
    /// is over, the part of the body joins the rest again, within `fade` seconds.
    pub fn play_once_over(&mut self, bone: &str, clip: impl Into<String>, fade: f32) {
        let overlay = self.overlay(bone, fade);
        start(
            &mut overlay.layers,
            Movement::Clip(clip.into()),
            fade,
            false,
        );
    }

    /// Jumps to another part of the clip that is [played over](Self::play_over) the rest with
    /// this bone.
    pub fn set_time_over(&mut self, bone: &str, time: f32) {
        let overlay = self.overlays.iter_mut().find(|known| known.bone == bone);
        if let Some(layer) = overlay.and_then(|overlay| overlay.layers.last_mut()) {
            layer.time = time;
            layer.ended = false;
        }
    }

    fn overlay(&mut self, bone: &str, fade: f32) -> &mut Overlay {
        let known = self.overlays.iter().position(|known| known.bone == bone);
        let index = known.unwrap_or_else(|| {
            self.overlays.push(Overlay {
                bone: bone.to_owned(),
                layers: Vec::new(),
                progress: 0.0,
                fade,
                ending: false,
            });
            self.overlays.len() - 1
        });
        let overlay = &mut self.overlays[index];
        overlay.fade = fade;
        overlay.ending = false;
        overlay
    }

    /// Lets a part of the body join the rest again, within `fade` seconds.
    pub fn stop_over(&mut self, bone: &str, fade: f32) {
        if let Some(overlay) = self.overlays.iter_mut().find(|known| known.bone == bone)
            && !overlay.ending
        {
            overlay.ending = true;
            overlay.fade = fade;
        }
    }

    /// The clip that is [played over](Self::play_over) the rest with this bone, until it is
    /// stopped or has reached its end.
    pub fn clip_over(&self, bone: &str) -> Option<&str> {
        let overlay = self.overlays.iter().find(|known| known.bone == bone)?;
        let clip = overlay.layers.last().map(Layer::clip);
        clip.filter(|_| !overlay.ending)
    }

    /// The names of the [`AnimationEvents`] that happened in the latest step.
    ///
    /// While one clip blends into another, only those of the one with the greatest share
    /// happen.
    pub fn events(&self) -> impl Iterator<Item = &str> {
        self.events.iter().map(String::as_str)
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
        advance(&mut self.layers, dt, self.speed, rig);
        for overlay in &mut self.overlays {
            advance(&mut overlay.layers, dt, 1.0, rig);
            if overlay.layers.last().is_none_or(|layer| layer.ended) {
                overlay.ending = true;
            }
            let way = dt / overlay.fade.max(1e-6);
            let way = if overlay.ending { -way } else { way };
            overlay.progress = (overlay.progress + way).clamp(0.0, 1.0);
        }
        self.overlays
            .retain(|overlay| !overlay.ending || overlay.progress > 0.0);
    }

    /// Finds out what has happened in the latest step.
    fn find_events(&mut self, events: Option<&AnimationEvents>, rig: &Rig) {
        self.events.clear();
        let Some(events) = events else {
            return;
        };
        let overlays = self.overlays.iter().filter(|o| o.progress >= 0.5);
        let stacks = overlays.map(|overlay| &overlay.layers);
        for layers in std::iter::once(&self.layers).chain(stacks) {
            // Each layer covers a part of what the ones before it have left.
            let mut visible = 1.0;
            let mut best: Option<(f32, &Layer)> = None;
            for layer in layers.iter().rev() {
                let share = visible * layer.weight();
                visible -= share;
                if best.is_none_or(|(most, _)| share > most) {
                    best = Some((share, layer));
                }
            }
            if let Some((_, layer)) = best {
                layer.find_events(events, rig, &mut self.events);
            }
        }
    }

    fn pose(&self, rig: &Rig) -> Pose {
        let rest = rig.skeleton.rest_pose();
        let mut pose = stacked(&self.layers, &rest, rig);
        for overlay in &self.overlays {
            overlay.cover(&mut pose, &rest, rig);
        }
        for (bone, turn) in &self.turns {
            let Some(bone) = rig.skeleton.find(bone) else {
                continue;
            };
            if *turn == Quat::IDENTITY {
                continue;
            }
            // The rotation of a bone is relative to its parent.
            let parent = parent_rotation(rig, &pose, bone);
            let rotation = &mut pose.0[bone].rotation;
            *rotation = (parent.inverse() * *turn * parent * *rotation).normalize();
        }
        pose
    }

    /// The names of all clips that it plays.
    fn clips(&self) -> impl Iterator<Item = &str> {
        let overlays = self.overlays.iter().flat_map(|overlay| &overlay.layers);
        let layers = self.layers.iter().chain(overlays);
        layers.flat_map(|layer| {
            let (one, several) = match &layer.movement {
                Movement::Clip(clip) => (Some(&**clip), None),
                Movement::Blend(blend) => (None, Some(&blend.clips)),
            };
            let several = several.into_iter().flatten().map(|(clip, _)| &**clip);
            one.into_iter().chain(several)
        })
    }

    /// The names of all bones that it needs.
    fn bones(&self) -> impl Iterator<Item = &str> {
        let turns = self.turns.iter().map(|(bone, _)| &**bone);
        turns.chain(self.overlays.iter().map(|overlay| &*overlay.bone))
    }
}

/// How a bone's parent is turned in the model.
fn parent_rotation(rig: &Rig, pose: &Pose, bone: usize) -> Quat {
    let parent = match rig.skeleton.bones()[bone].parent {
        Some(parent) => rig.place(pose)[parent],
        None => rig.root,
    };
    to_transform(&parent).rotation
}

fn repeat(layers: &mut Vec<Layer>, clip: String, fade: f32) {
    let known = layers.last().is_some_and(|layer| {
        layer.looping && matches!(&layer.movement, Movement::Clip(known) if *known == clip)
    });
    if !known {
        start(layers, Movement::Clip(clip), fade, true);
    }
}

fn start(layers: &mut Vec<Layer>, movement: Movement, fade: f32, looping: bool) {
    if layers.len() == Animator::MAX_LAYERS {
        layers.remove(0);
    }
    layers.push(Layer {
        movement,
        time: 0.0,
        passed: [0.0; 2],
        looping,
        age: 0.0,
        // There is nothing to blend with at first.
        fade: if layers.is_empty() { 0.0 } else { fade },
        ended: false,
    });
}

fn advance(layers: &mut Vec<Layer>, dt: f32, speed: f32, rig: &Rig) {
    for layer in &mut *layers {
        layer.advance(dt, speed, rig);
    }
    // What is completely covered does not matter anymore.
    if let Some(top) = layers.iter().rposition(|layer| layer.weight() == 1.0) {
        layers.drain(..top);
    }
}

fn stacked(layers: &[Layer], rest: &Pose, rig: &Rig) -> Pose {
    let mut layers = layers.iter();
    let Some(first) = layers.next() else {
        return rest.clone();
    };
    layers.fold(first.sample(rest, rig), |pose, layer| {
        pose.blend(&layer.sample(rest, rig), layer.weight())
    })
}

impl Overlay {
    /// Moves its part of the body.
    fn cover(&self, pose: &mut Pose, rest: &Pose, rig: &Rig) {
        let Some(top) = rig.skeleton.find(&self.bone) else {
            return;
        };
        let weight = smooth(self.progress);
        let own = stacked(&self.layers, rest, rig);
        // The hips may be turned differently. What the arms do must not depend on that,
        // or nobody could aim while walking.
        let below = parent_rotation(rig, pose, top);
        let own_below = parent_rotation(rig, &own, top);
        let before = below * pose.0[top].rotation;
        let turned = before.slerp(own_below * own.0[top].rotation, weight);

        let mut covered = vec![false; pose.0.len()];
        for (i, bone) in rig.skeleton.bones().iter().enumerate() {
            covered[i] = i == top || bone.parent.is_some_and(|parent| covered[parent]);
            if covered[i] {
                pose.0[i] = pose.0[i].blend(&own.0[i], weight);
            }
        }
        pose.0[top].rotation = (below.inverse() * turned).normalize();
    }
}

impl Layer {
    /// How much of the previous layers it covers, starting and ending gently.
    fn weight(&self) -> f32 {
        if self.age >= self.fade {
            return 1.0;
        }
        smooth(self.age / self.fade)
    }

    fn clip(&self) -> &str {
        match &self.movement {
            Movement::Clip(clip) => clip,
            Movement::Blend(blend) => blend.main_clip(),
        }
    }

    fn advance(&mut self, dt: f32, speed: f32, rig: &Rig) {
        self.age += dt;
        let (rate, end) = match &mut self.movement {
            Movement::Clip(clip) => (1.0, rig.clip(clip).map_or(0.0, Clip::duration)),
            Movement::Blend(blend) => {
                blend.still += dt * speed.abs();
                let most = blend.gap() * dt / self.fade.max(1e-6);
                blend.value += (blend.goal - blend.value).clamp(-most, most);
                (blend.rate(rig), 1.0)
            }
        };
        let before = self.time;
        self.time += dt * speed * rate;
        self.passed = [before, self.time];
        if !self.looping {
            // Without the clip, nobody should wait for its end.
            let last = if speed < 0.0 { 0.0 } else { end };
            self.ended = (self.time - last) * speed.signum() >= 0.0;
            self.time = self.time.clamp(0.0, end);
        } else if end > 0.0 {
            self.time = self.time.rem_euclid(end);
        } else {
            self.time = 0.0;
        }
    }

    fn sample(&self, rest: &Pose, rig: &Rig) -> Pose {
        let sample = |clip: &str, time: &dyn Fn(&Clip) -> f32| {
            let mut pose = rest.clone();
            if let Some(clip) = rig.clip(clip) {
                clip.sample(time(clip), &mut pose);
            }
            pose
        };
        let blend = match &self.movement {
            Movement::Clip(clip) => return sample(clip, &|_| self.time),
            Movement::Blend(blend) => blend,
        };
        let sample = |(clip, value): &(String, f32)| {
            sample(clip, &|clip| match *value == 0.0 {
                true if clip.duration() > 0.0 => blend.still.rem_euclid(clip.duration()),
                _ => self.time * clip.duration(),
            })
        };
        match blend.neighbors() {
            Some((a, _, 0.0)) => sample(a),
            Some((_, b, 1.0)) => sample(b),
            Some((a, b, amount)) => sample(a).blend(&sample(b), amount),
            None => rest.clone(),
        }
    }

    fn find_events(&self, events: &AnimationEvents, rig: &Rig, found: &mut Vec<String>) {
        let name = self.clip();
        let (Some(moments), Some(clip)) = (events.0.get(name), rig.clip(name)) else {
            return;
        };
        let length = clip.duration();
        let [from, to] = match self.movement {
            Movement::Clip(_) => self.passed,
            Movement::Blend(_) => self.passed.map(|part| part * length),
        };
        // What happens exactly at the end of a step does not happen again in the next one.
        let is_first = from == 0.0 && to >= 0.0 && self.age <= to - from;
        let passes = |moment: f32| match from <= to {
            true => (from < moment && moment <= to) || (is_first && moment == 0.0),
            false => to <= moment && moment < from,
        };
        for (moment, event) in moments {
            let again = if self.looping { length } else { 0.0 };
            if passes(*moment) || passes(moment + again) || passes(moment - again) {
                found.push(event.clone());
            }
        }
    }
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

impl Blend {
    /// The clips before and after the value, and how much of the second one is needed.
    #[expect(clippy::type_complexity)]
    fn neighbors(&self) -> Option<(&(String, f32), &(String, f32), f32)> {
        let after = self.clips.iter().position(|(_, value)| *value > self.value);
        let after = after.unwrap_or(self.clips.len().saturating_sub(1));
        let before = after.saturating_sub(1);
        let (a, b) = (self.clips.get(before)?, self.clips.get(after)?);
        let amount = match b.1 > a.1 {
            true => ((self.value - a.1) / (b.1 - a.1)).clamp(0.0, 1.0),
            false => 1.0,
        };
        Some((a, b, amount))
    }

    /// Between the values of the two clips on the way to the goal.
    fn gap(&self) -> f32 {
        let up = self.goal > self.value;
        let gaps = self.clips.windows(2).map(|pair| [pair[0].1, pair[1].1]);
        let gaps: Vec<_> = gaps.filter(|[a, b]| a < b).collect();
        let next = gaps.iter().find(|[_, b]| match up {
            true => self.value < *b,
            false => self.value <= *b,
        });
        let next = next.or(gaps.last());
        next.map_or(f32::INFINITY, |[a, b]| b - a)
    }

    fn main_clip(&self) -> &str {
        let clip = self.neighbors();
        clip.map_or("", |(a, b, amount)| if amount < 0.5 { &a.0 } else { &b.0 })
    }

    /// Cycles per second. In a mixture of a walk and a run, the steps are as long as those
    /// of both on average, and this makes them fast enough.
    fn rate(&self, rig: &Rig) -> f32 {
        let Some((a, b, amount)) = self.neighbors() else {
            return 0.0;
        };
        // How far one cycle goes.
        let way = |(clip, value): &(String, f32)| {
            let duration = rig.clip(clip).map_or(0.0, Clip::duration);
            value.abs() * duration
        };
        let way = way(a) + (way(b) - way(a)) * amount;
        if way > 1e-6 { self.value / way } else { 0.0 }
    }
}

/// Moments in the clips of an [`Animator`], such as a foot that touches the ground: the
/// name of a clip, and the seconds from its start at which something happens.
///
/// ```ron
/// animation_events: {"walk": [(0.0, "step"), (0.5, "step")], "reload": [(0.3, "magazine out")]},
/// ```
///
/// See [`Animator::events`].
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct AnimationEvents(pub BTreeMap<String, Vec<(f32, String)>>);

impl Component for AnimationEvents {}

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

    /// Changes the pose a little, on top of the animation.
    pub fn adjust(&mut self, pose: Pose) {
        self.bones = self.rig.place(&pose);
        self.current = pose;
    }

    /// Shows something else than the animation.
    pub fn replace(&mut self, previous: Pose, current: Pose) {
        self.bones = self.rig.place(&current);
        self.previous = previous;
        self.current = current;
    }
}

/// Makes a character take poses that come from another computer, instead of what its
/// [`Animator`] does. Contains the pose for the next step.
#[derive(Default)]
pub(crate) struct Puppet(pub Option<Pose>);

impl Component for Puppet {}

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
            Option<&AnimationEvents>,
            Option<&mut CurrentPose>,
            Option<&mut Puppet>,
        )>();
        for (entity, model, animator, events, mut known, puppet) in query.iter() {
            let rig = &model.0.contents().rig;
            known = known.filter(|known| Arc::ptr_eq(&known.rig, rig));
            if dt.is_none() && known.is_some() {
                continue;
            }
            if let (Some(known), Some(puppet)) = (&mut known, puppet) {
                let previous = known.current.clone();
                let pose = puppet.0.take();
                let pose = pose.filter(|pose| pose.0.len() == previous.0.len());
                known.replace(previous.clone(), pose.unwrap_or(previous));
                animator.events.clear();
                continue;
            }
            for clip in animator.clips() {
                if !clip.is_empty() && rig.clip(clip).is_none() {
                    self.report("animation", clip, rig.clips.iter().map(Clip::name));
                }
            }
            for bone in animator.bones() {
                if rig.skeleton.find(bone).is_none() {
                    let names = rig.skeleton.bones().iter().map(|bone| &*bone.name);
                    self.report("bone", bone, names);
                }
            }
            animator.advance(dt.unwrap_or(0.0), rig);
            if dt.is_some() {
                animator.find_events(events, rig);
            }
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
