//! Puts the feet of characters on whatever is below them.

use std::{array, collections::BTreeMap, sync::Arc};

use glam::{Quat, Vec3};
use l2_animation::Rig;
use l2_ecs::{Component, Entity, Without, World};
use serde::{Deserialize, Serialize};

use super::{
    Ragdoll,
    anatomy::*,
    figure::{Figure, smooth},
};
use crate::{
    ModelRenderer, Transform,
    animation::{CurrentPose, Puppet},
    character::CharacterController,
    hierarchy::world_transform,
    physics::Physics,
};

/// Lets the feet of a character stand on uneven ground, such as stairs and slopes, although
/// the animations were made for a flat floor. Its knees bend as needed.
///
/// This works for the same models as a [`Ragdoll`], and also without one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FootPlacement {
    /// How far a foot moves up or down at most, in meters.
    pub reach: f32,
    #[serde(skip)]
    known: Option<Ground>,
}

impl Component for FootPlacement {}

impl Default for FootPlacement {
    fn default() -> Self {
        Self {
            reach: 0.4,
            known: None,
        }
    }
}

/// What a character stands on. This follows the real ground, but not suddenly.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ground {
    /// Where the character was.
    place: Vec3,
    /// Of the ground below each foot, in the world.
    heights: [f32; 2],
    normals: [Vec3; 2],
    /// How far the body is moved up.
    shift: f32,
}

/// Remembers what the bodies of characters are like.
#[derive(Default)]
pub(crate) struct Feet {
    /// `None` if the model is not a person.
    known: BTreeMap<Entity, (Arc<Rig>, Option<Anatomy>)>,
}

impl Feet {
    /// Runs after the animations, before the physics.
    pub fn step(&mut self, world: &World, physics: &Physics, dt: f32) {
        type Walking<'a> = (
            Entity,
            &'a mut FootPlacement,
            &'a mut CurrentPose,
            &'a ModelRenderer,
            Option<&'a CharacterController>,
        );
        // Those from another computer were placed there.
        let mut query = world.query_filtered::<Walking, Without<Puppet>>();
        let mut seen = Vec::new();
        for (entity, feet, pose, model, character) in query.iter() {
            seen.push(entity);
            let rig = pose.rig().clone();
            let (known, anatomy) = self
                .known
                .entry(entity)
                .or_insert_with(|| (Arc::default(), None));
            if !Arc::ptr_eq(known, &rig) {
                let bones = world.get::<Ragdoll>(entity);
                let bones = bones.map(|ragdoll| ragdoll.bones.clone());
                let surface = &model.0.contents().surface;
                *anatomy = Anatomy::new(&rig, surface, &bones.unwrap_or_default())
                    .inspect_err(|problem| {
                        log::warn!("the feet of a model cannot be placed: {problem}");
                    })
                    .ok();
                *known = rig;
            }
            let (Some(anatomy), Some(place)) = (anatomy, world_transform(world, entity)) else {
                continue;
            };
            let grounded = character.is_none_or(CharacterController::is_grounded);
            // Others are nothing to stand on, and neither is what would roll away.
            let accept = |other| {
                let light = || physics.mass(other).is_some_and(|mass| mass < 5.0);
                other != entity && world.get::<Ragdoll>(other).is_none() && !light()
            };
            let reach = feet.reach;
            let find = |point: Vec3| {
                let above = point.with_y(place.translation.y + reach + 0.02);
                let distance = 2.0 * reach + 0.02;
                let hit = physics.raycast_where(above, Vec3::NEG_Y, distance, accept);
                // Not if it started inside of something.
                let hit = hit.filter(|hit| grounded && hit.distance > 0.0);
                hit.map(|hit| (hit.point.y, hit.normal))
            };
            feet.step(anatomy, pose, &place, find, dt);
        }
        seen.sort();
        self.known
            .retain(|entity, _| seen.binary_search(entity).is_ok());
    }
}

impl FootPlacement {
    /// `find` returns the height and the normal of the ground at a point.
    fn step(
        &mut self,
        anatomy: &Anatomy,
        pose: &mut CurrentPose,
        place: &Transform,
        find: impl Fn(Vec3) -> Option<(f32, Vec3)>,
        dt: f32,
    ) {
        /// How quickly the feet and the body follow, in 1/s.
        const SPEED: f32 = 18.0;
        const BODY_SPEED: f32 = 12.0;

        let mut figure = Figure::from_bones(anatomy, pose.bones(), place);
        let joints = figure.joints();
        let base = place.translation.y;
        let found = [0, 1].map(|i| {
            let ground = find(joints[FOOT + i]);
            ground.unwrap_or((base, Vec3::Y))
        });
        let target = Ground {
            place: place.translation,
            heights: found.map(|(height, _)| height),
            normals: found.map(|(_, normal)| normal),
            shift: 0.0,
        };
        // Someone who was put somewhere else does not slide there.
        let known = self
            .known
            .filter(|known| known.place.distance(place.translation) < 1.0);
        let new = known.is_none();
        let mut ground = known.unwrap_or(target);
        // The entity itself goes up a step at once, but the body does not.
        ground.shift += ground.place.y - base;
        ground.place = place.translation;
        let amount = 1.0 - (-SPEED * dt).exp();
        for i in 0..2 {
            ground.heights[i] += (target.heights[i] - ground.heights[i]) * amount;
            ground.normals[i] = ground.normals[i]
                .lerp(target.normals[i], amount)
                .normalize_or(Vec3::Y);
        }
        let offsets = ground
            .heights
            .map(|height| (height - base).clamp(-self.reach, self.reach));
        // The lower foot has to reach the ground. The other knee bends.
        let shift = offsets[0].min(offsets[1]);
        ground.shift += (shift - ground.shift) * (1.0 - (-BODY_SPEED * dt).exp());
        ground.shift = match new {
            true => shift,
            false => ground.shift.clamp(-self.reach, self.reach),
        };
        self.known = Some(ground);

        let level = |i: usize| offsets[i].abs() < 1e-3 && ground.normals[i].y > 0.9999;
        if ground.shift.abs() < 1e-3 && level(0) && level(1) {
            return;
        }
        let ankle = anatomy.ankle * place.scale.abs().element_sum() / 3.0;
        let knees: [Vec3; 2] = array::from_fn(|i| {
            figure.turns[THIGH + i] * Vec3::Z + figure.turns[SHIN + i] * Vec3::Z
        });
        figure.root.y += ground.shift;
        for i in 0..2 {
            let foot = joints[FOOT + i];
            // Feet in the air keep the direction that they have.
            let lifted = foot.y - base - ankle;
            let planted = 1.0 - smooth(lifted, 0.02, 0.15);
            // Nobody can stand on something steeper.
            let normal = ground.normals[i].y.max(0.7);
            let normal = ground.normals[i].with_y(normal).normalize();
            let tilt = Quat::from_rotation_arc(Vec3::Y, normal);
            let tilt = Quat::IDENTITY.slerp(tilt, planted);
            let turn = (tilt * figure.turns[FOOT + i]).normalize();
            let target = foot + Vec3::Y * offsets[i];
            figure.place_foot(i, target, turn, knees[i]);
        }
        let rig = pose.rig().clone();
        let placed = figure.to_pose(anatomy, &rig, pose.current(), place);
        pose.adjust(placed);
    }
}
