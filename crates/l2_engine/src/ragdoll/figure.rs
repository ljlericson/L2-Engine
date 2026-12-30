//! Where all parts of a body are, and how to reach for something.

use std::array;

use glam::{Affine3A, Mat3, Quat, Vec3};
use l2_animation::{Pose, Rig};

use super::anatomy::*;
use crate::Transform;

/// The posture of a body in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Figure {
    /// Where the pelvis is.
    pub root: Vec3,
    /// How the parts are turned. See [`Anatomy`] for their axes.
    pub turns: [Quat; PARTS],
    /// Where each part is attached to its parent, in the parent's axes.
    pub anchors: [Vec3; PARTS],
}

impl Figure {
    /// `bones` are relative to the model, which is at `place`.
    pub fn from_bones(anatomy: &Anatomy, bones: &[Affine3A], place: &Transform) -> Self {
        let turn = turns(bones);
        let turns: [Quat; PARTS] = array::from_fn(|part| {
            (place.rotation * turn(anatomy.bones[part]) * anatomy.axes[part]).normalize()
        });
        let origin = |part: usize| {
            let origin = Vec3::from(bones[anatomy.bones[part]].translation);
            place.translation + place.rotation * (place.scale * origin)
        };
        Self {
            root: origin(PELVIS),
            turns,
            anchors: array::from_fn(|part| {
                let parent = PARENT[part];
                turns[parent].inverse() * (origin(part) - origin(parent))
            }),
        }
    }

    /// Where the parts begin.
    pub fn joints(&self) -> [Vec3; PARTS] {
        let mut joints = [self.root; PARTS];
        for part in 1..PARTS {
            let parent = PARENT[part];
            joints[part] = joints[parent] + self.turns[parent] * self.anchors[part];
        }
        joints
    }

    /// How a part is turned relative to its parent.
    pub fn bend(&self, part: usize) -> Quat {
        self.turns[PARENT[part]].inverse() * self.turns[part]
    }

    pub fn blend(&self, other: &Self, amount: f32) -> Self {
        let mut blended = *self;
        blended.root = self.root.lerp(other.root, amount);
        blended.turns[PELVIS] = self.turns[PELVIS].slerp(other.turns[PELVIS], amount);
        for part in 1..PARTS {
            let bend = self.bend(part).slerp(other.bend(part), amount);
            blended.turns[part] = (blended.turns[PARENT[part]] * bend).normalize();
            blended.anchors[part] = self.anchors[part].lerp(other.anchors[part], amount);
        }
        blended
    }

    /// Moves everything along with a place in the world.
    pub fn moved(&self, from: &Transform, to: &Transform) -> Self {
        let turn = (to.rotation * from.rotation.inverse()).normalize();
        Self {
            root: to.translation + turn * (self.root - from.translation),
            turns: self.turns.map(|part| (turn * part).normalize()),
            anchors: self.anchors,
        }
    }

    /// The pose of the model at `place` that looks like this. Bones that belong to no part
    /// are taken from `rest`.
    pub fn to_pose(&self, anatomy: &Anatomy, rig: &Rig, rest: &Pose, place: &Transform) -> Pose {
        let joints = self.joints();
        let back = place.rotation.inverse();
        let mut pose = rest.clone();
        let mut placed: Vec<Affine3A> = Vec::with_capacity(pose.0.len());
        for (i, bone) in rig.skeleton.bones().iter().enumerate() {
            let parent = bone.parent.map_or(rig.root, |parent| placed[parent]);
            if let Some(part) = anatomy.bones.iter().position(|bone| *bone == i) {
                let (_, parent_turn, _) = parent.to_scale_rotation_translation();
                let turn = back * self.turns[part] * anatomy.axes[part].inverse();
                let origin = back * (joints[part] - place.translation) / place.scale;
                pose.0[i].rotation = (parent_turn.inverse() * turn).normalize();
                pose.0[i].translation = parent.inverse().transform_point3(origin);
            }
            placed.push(parent * pose.0[i].matrix());
        }
        pose
    }

    /// Bends a leg, so that the ankle is at `ankle` and the knee points along `knee`.
    pub fn place_foot(&mut self, i: usize, ankle: Vec3, foot: Quat, knee: Vec3) {
        let hip = self.joints()[THIGH + i];
        let lengths = [SHIN + i, FOOT + i].map(|part| self.anchors[part].length());
        let turns = reach(hip, ankle, lengths, knee, Bend::Knee);
        self.turns[THIGH + i] = turns[0];
        self.turns[SHIN + i] = turns[1];
        self.turns[FOOT + i] = foot;
    }

    /// Bends an arm, so that the wrist is at `wrist` and the elbow points along `elbow`.
    pub fn place_hand(&mut self, i: usize, wrist: Vec3, elbow: Vec3) {
        let shoulder = self.joints()[UPPER_ARM + i];
        let lengths = [LOWER_ARM + i, HAND + i].map(|part| self.anchors[part].length());
        let hand = self.bend(HAND + i);
        let turns = reach(shoulder, wrist, lengths, elbow, Bend::Elbow);
        self.turns[UPPER_ARM + i] = turns[0];
        self.turns[LOWER_ARM + i] = turns[1];
        self.turns[HAND + i] = turns[1] * hand;
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Bend {
    Knee,
    Elbow,
}

/// How to turn the two parts of a limb that starts at `start`, so that its end is at `end`,
/// or as close as possible. The joint in the middle points along `middle`.
pub(super) fn reach(
    start: Vec3,
    end: Vec3,
    lengths: [f32; 2],
    middle: Vec3,
    bend: Bend,
) -> [Quat; 2] {
    let [a, b] = lengths;
    let direction = (end - start).try_normalize().unwrap_or(Vec3::NEG_Y);
    // Never quite straight, because then it would not be clear how to turn it.
    let shortest = (a - b).abs() + 0.05 * (a + b);
    let distance = start.distance(end).clamp(shortest, 0.999 * (a + b));
    let outward = middle.reject_from_normalized(direction).try_normalize();
    let outward = outward.unwrap_or_else(|| direction.any_orthonormal_vector());

    let along = (a * a + distance * distance - b * b) / (2.0 * distance);
    let aside = (a * a - along * along).max(0.0).sqrt();
    let first = (direction * along + outward * aside) / a;
    let second = (direction * distance - first * a).normalize();
    let hinge = match bend {
        Bend::Knee => outward.cross(direction),
        Bend::Elbow => direction.cross(outward),
    };
    [first, second].map(|limb| {
        let y = -limb.normalize();
        Quat::from_mat3(&Mat3::from_cols(hinge, y, hinge.cross(y))).normalize()
    })
}

/// The rotation axis, with the angle as its length, along the shorter way.
pub(super) fn rotation_vector(rotation: Quat) -> Vec3 {
    let short = if rotation.w < 0.0 {
        -rotation
    } else {
        rotation
    };
    short.normalize().to_scaled_axis()
}

/// The turn around Y of something that faces along `forward`. Upright, if it faces up or down.
pub(super) fn heading(forward: Vec3) -> Quat {
    Quat::from_rotation_y(forward.x.atan2(forward.z))
}

pub(super) fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// From 0 at `start` to 1 at `end`, beginning and ending gently.
pub(super) fn smooth(value: f32, start: f32, end: f32) -> f32 {
    let t = ((value - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limbs_reach_their_goal_and_bend_the_right_way() {
        for (bend, middle, sign) in [(Bend::Knee, Vec3::Z, 1.0), (Bend::Elbow, Vec3::NEG_Z, -1.0)] {
            let start = Vec3::new(0.1, 1.0, 0.0);
            let end = Vec3::new(0.2, 0.4, 0.2);
            let [first, second] = reach(start, end, [0.4, 0.5], middle, bend);
            let joint = start + first * Vec3::NEG_Y * 0.4;
            assert!((joint + second * Vec3::NEG_Y * 0.5).distance(end) < 1e-4);
            let angle = rotation_vector(first.inverse() * second);
            assert!(
                angle.x * sign > 0.5 && angle.y.hypot(angle.z) < 1e-3,
                "{angle}"
            );
        }
    }

    #[test]
    fn limbs_point_at_what_is_too_far_away() {
        let [first, second] = reach(Vec3::ZERO, Vec3::X * 9.0, [0.4, 0.5], Vec3::Z, Bend::Knee);
        for turn in [first, second] {
            assert!((turn * Vec3::NEG_Y).distance(Vec3::X) < 0.1);
        }
        // Even if there is no direction at all.
        let turns = reach(Vec3::ZERO, Vec3::ZERO, [0.4, 0.4], Vec3::ZERO, Bend::Knee);
        assert!(turns.iter().all(|turn| turn.is_normalized()));
    }
}
