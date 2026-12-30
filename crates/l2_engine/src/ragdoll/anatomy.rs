//! Finds a human body in the bones of a model: which bone is which part, how large the
//! parts are, how much they weigh, and how far the joints turn.

use std::{array, collections::BTreeMap};

use glam::{Affine3A, EulerRot, Mat3, Quat, Vec3};
use l2_animation::{Rig, Skeleton};
use l2_render::SolidShape;
use serde::{Deserialize, Serialize};

/// The parts of the body that a [`Ragdoll`](super::Ragdoll) simulates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum BodyPart {
    Pelvis,
    /// The lower back.
    Spine,
    /// What the arms and the neck are attached to.
    Chest,
    /// The head together with the neck. Its bone is the lowest one of the neck.
    Head,
    LeftUpperArm,
    RightUpperArm,
    LeftLowerArm,
    RightLowerArm,
    LeftHand,
    RightHand,
    LeftThigh,
    RightThigh,
    LeftShin,
    RightShin,
    LeftFoot,
    RightFoot,
}

impl BodyPart {
    /// Parents come before their children, and left before right.
    pub const ALL: [Self; PARTS] = [
        Self::Pelvis,
        Self::Spine,
        Self::Chest,
        Self::Head,
        Self::LeftUpperArm,
        Self::RightUpperArm,
        Self::LeftLowerArm,
        Self::RightLowerArm,
        Self::LeftHand,
        Self::RightHand,
        Self::LeftThigh,
        Self::RightThigh,
        Self::LeftShin,
        Self::RightShin,
        Self::LeftFoot,
        Self::RightFoot,
    ];
}

pub(super) const PARTS: usize = 16;

// Indices of the parts. For the limbs, this is the left one, followed by the right one.
pub(super) const PELVIS: usize = 0;
pub(super) const SPINE: usize = 1;
pub(super) const CHEST: usize = 2;
pub(super) const HEAD: usize = 3;
pub(super) const UPPER_ARM: usize = 4;
pub(super) const LOWER_ARM: usize = 6;
pub(super) const HAND: usize = 8;
pub(super) const THIGH: usize = 10;
pub(super) const SHIN: usize = 12;
pub(super) const FOOT: usize = 14;

/// What each part is attached to. The pelvis is attached to nothing.
pub(super) const PARENT: [usize; PARTS] = [0, 0, 1, 2, 2, 2, 4, 5, 6, 7, 0, 0, 10, 11, 12, 13];

/// How much of the body's mass is in each part.
const MASS: [f32; PARTS] = [
    0.14, 0.14, 0.186, 0.08, 0.027, 0.027, 0.016, 0.016, 0.008, 0.008, 0.11, 0.11, 0.045, 0.045,
    0.018, 0.018,
];

/// 1 for the left side, where X points, and -1 for the right side.
pub(super) fn side(limb: usize) -> f32 {
    if limb.is_multiple_of(2) { 1.0 } else { -1.0 }
}

/// How a part can turn relative to its parent, and how strongly.
#[derive(Clone, Copy)]
pub(super) struct Joint {
    /// The middle of the range.
    pub center: Quat,
    /// How far it turns from there around each axis of `center`, in radians.
    pub range: Vec3,
    /// The greatest torque of the muscles in N·m, for a person of 75 kg.
    pub torque: f32,
}

/// Turning around X bends the back forward, the knees backward, and moves legs and arms
/// backward. Turning around Y is a twist, and around Z a movement to the side.
pub(super) fn joint(part: usize) -> Joint {
    let (center, range, torque) = match part {
        SPINE => (Vec3::new(10.0, 0.0, 0.0), [35.0, 30.0, 25.0], 220.0),
        CHEST => (Vec3::new(5.0, 0.0, 0.0), [30.0, 30.0, 20.0], 200.0),
        HEAD => (Vec3::ZERO, [45.0, 65.0, 35.0], 40.0),
        // Forward and to the outside.
        4 | 5 => (Vec3::new(-55.0, 0.0, 35.0), [110.0, 90.0, 110.0], 70.0),
        6 | 7 => (Vec3::new(-72.0, 0.0, 0.0), [78.0, 75.0, 12.0], 45.0),
        8 | 9 => (Vec3::ZERO, [55.0, 35.0, 40.0], 10.0),
        10 | 11 => (Vec3::new(-45.0, 0.0, 5.0), [75.0, 45.0, 45.0], 240.0),
        12 | 13 => (Vec3::new(71.0, 0.0, 0.0), [74.0, 12.0, 8.0], 200.0),
        14 | 15 => (Vec3::new(12.0, 0.0, 0.0), [42.0, 25.0, 25.0], 120.0),
        _ => (Vec3::ZERO, [0.0; 3], 0.0),
    };
    let mirror = if part > HEAD { side(part) } else { 1.0 };
    let radians = |degrees: f32| degrees.to_radians();
    Joint {
        center: Quat::from_euler(
            EulerRot::ZXY,
            radians(center.z * mirror),
            radians(center.x),
            radians(center.y * mirror),
        ),
        range: Vec3::from_array(range.map(radians)),
        torque,
    }
}

/// What a part looks like to the physics, relative to where it is attached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Flesh {
    Capsule {
        ends: [Vec3; 2],
        radius: f32,
    },
    /// With slightly rounded edges.
    Block {
        center: Vec3,
        size: Vec3,
    },
}

impl Flesh {
    /// The shape for effects, its center, and how it is turned.
    pub fn solid(&self, scale: f32) -> (SolidShape, Vec3, Quat) {
        match *self {
            Self::Capsule {
                ends: [a, b],
                radius,
            } => {
                let shape = SolidShape::Capsule {
                    radius: radius * scale,
                    length: a.distance(b) * scale,
                };
                let along = (b - a).try_normalize().unwrap_or(Vec3::Y);
                let turn = Quat::from_rotation_arc(Vec3::Y, along);
                (shape, (a + b) / 2.0 * scale, turn)
            }
            Self::Block { center, size } => {
                let size = size * scale;
                (SolidShape::Cuboid { size }, center * scale, Quat::IDENTITY)
            }
        }
    }
}

/// The body in a model that stands still. Every part has its own axes. In someone who
/// stands upright with hanging arms, they all are: X to the left, Y up and Z forward. So
/// arms and legs extend along -Y, and the back along Y.
#[derive(Clone, Debug)]
pub(super) struct Anatomy {
    pub bones: [usize; PARTS],
    /// Turns the axes of the bones into those of the parts.
    pub axes: [Quat; PARTS],
    pub flesh: [Flesh; PARTS],
    /// Where each part is attached to its parent, in the parent's axes. For the pelvis,
    /// where it is in the model.
    pub anchors: [Vec3; PARTS],
    /// Turns the axes of a part into those of the model, which can face anywhere.
    pub facing: Quat,
    /// How far the ankles are above the ground.
    pub ankle: f32,
}

impl Anatomy {
    /// `points` are some points on the surface around each bone, in the model at rest. If
    /// there are none, the sizes are guessed. The names of `chosen` bones are not.
    pub fn new(
        rig: &Rig,
        points: &[Vec<Vec3>],
        chosen: &BTreeMap<BodyPart, String>,
    ) -> Result<Self, String> {
        let bones = find_bones(&rig.skeleton, chosen)?;
        let rest = rig.place(&rig.skeleton.rest_pose());
        let origins: [Vec3; PARTS] =
            array::from_fn(|part| Vec3::from(rest[bones[part]].translation));

        let left = origins[THIGH] - origins[THIGH + 1];
        let left = (left - Vec3::Y * left.y).normalize_or_zero();
        let above = origins[CHEST].y > origins[PELVIS].y && origins[PELVIS].y > origins[FOOT].y;
        if left == Vec3::ZERO || !above {
            return Err("it does not stand upright".into());
        }
        let facing = Quat::from_mat3(&Mat3::from_cols(left, Vec3::Y, left.cross(Vec3::Y)));

        // Limbs do not have to hang down in the model.
        let mut turns = [facing; PARTS];
        for part in UPPER_ARM..PARTS {
            turns[part] = match part {
                HAND.. if part < THIGH => turns[PARENT[part]],
                FOOT.. => facing,
                _ => {
                    let end = origins[part + 2] - origins[part];
                    let direction = end.try_normalize().ok_or("a limb has no length")?;
                    Quat::from_rotation_arc(Vec3::NEG_Y, direction) * facing
                }
            };
        }
        let axes = array::from_fn(|part| {
            let (_, bone, _) = rest[bones[part]].to_scale_rotation_translation();
            (bone.inverse() * turns[part]).normalize()
        });
        let anchors: [Vec3; PARTS] = array::from_fn(|part| {
            if part == PELVIS {
                return origins[PELVIS];
            }
            let parent = PARENT[part];
            turns[parent].inverse() * (origins[part] - origins[parent])
        });

        let ground = Vec3::from(rig.root.translation).y;
        let ankle = (origins[FOOT].y + origins[FOOT + 1].y) / 2.0 - ground;
        let mut anatomy = Self {
            bones,
            axes,
            flesh: [Flesh::Block {
                center: Vec3::ZERO,
                size: Vec3::ONE,
            }; PARTS],
            anchors,
            facing,
            ankle,
        };
        let surface = anatomy.surface(&rig.skeleton, points, &origins, &turns);
        for (part, points) in surface.into_iter().enumerate() {
            anatomy.flesh[part] = anatomy.shape(part, points);
        }
        if let Flesh::Block { center, size } = anatomy.flesh[FOOT] {
            anatomy.ankle = size.y / 2.0 - center.y;
        }
        Ok(anatomy)
    }

    /// The points around each part, in its own axes.
    fn surface(
        &self,
        skeleton: &Skeleton,
        points: &[Vec<Vec3>],
        origins: &[Vec3; PARTS],
        turns: &[Quat; PARTS],
    ) -> [Vec<Vec3>; PARTS] {
        let mut surface: [Vec<Vec3>; PARTS] = array::from_fn(|_| Vec::new());
        // Bones that are not simulated, such as fingers, belong to the part before them.
        let mut owners: Vec<Option<usize>> = Vec::new();
        for (i, bone) in skeleton.bones().iter().enumerate() {
            let own = self.bones.iter().position(|bone| *bone == i);
            let owner = own.or_else(|| owners[bone.parent?]);
            owners.push(owner);
            if let (Some(part), Some(points)) = (owner, points.get(i)) {
                let back = turns[part].inverse();
                surface[part].extend(points.iter().map(|point| back * (*point - origins[part])));
            }
        }
        surface
    }

    /// How long an arm or leg bone is.
    pub fn length(&self, part: usize) -> f32 {
        self.anchors[part + 2].length()
    }

    /// The height of the whole body, roughly.
    fn height(&self) -> f32 {
        let leg = self.length(THIGH) + self.length(SHIN);
        leg * 2.1
    }

    fn shape(&self, part: usize, points: Vec<Vec3>) -> Flesh {
        let height = self.height();
        // Without the few points that stick out the most.
        let bounds = (points.len() >= 8).then(|| {
            let range = |axis: usize| {
                let mut values: Vec<_> = points.iter().map(|point| point[axis]).collect();
                values.sort_by(f32::total_cmp);
                let cut = values.len() / 25;
                [values[cut], values[values.len() - 1 - cut]]
            };
            let [x, y, z] = [0, 1, 2].map(range);
            [Vec3::new(x[0], y[0], z[0]), Vec3::new(x[1], y[1], z[1])]
        });
        let block = |min: Vec3, max: Vec3| {
            let [min, max] = bounds.unwrap_or([min * height, max * height]);
            Flesh::Block {
                center: (min + max) / 2.0,
                size: (max - min).max(Vec3::splat(0.02 * height)),
            }
        };
        match part {
            PELVIS => block(
                Vec3::new(-0.09, -0.05, -0.055),
                Vec3::new(0.09, 0.06, 0.055),
            ),
            SPINE => block(Vec3::new(-0.08, 0.0, -0.05), Vec3::new(0.08, 0.1, 0.05)),
            CHEST => block(Vec3::new(-0.095, 0.0, -0.06), Vec3::new(0.095, 0.15, 0.06)),
            HEAD => {
                let guess = [Vec3::new(-0.045, 0.04, -0.05), Vec3::new(0.045, 0.17, 0.06)];
                let [min, max] = bounds.unwrap_or(guess.map(|v| v * height));
                let size = max - min;
                let radius = (size.x + size.z) / 4.0;
                let middle = (min + max) / 2.0;
                let top = max.y - radius;
                let bottom = (min.y + radius).min(top - 0.01 * height);
                Flesh::Capsule {
                    ends: [bottom, top].map(|y| Vec3::new(middle.x, y, middle.z)),
                    radius,
                }
            }
            8 | 9 => block(
                Vec3::new(-0.015, -0.1, -0.025),
                Vec3::new(0.015, 0.0, 0.025),
            ),
            14 | 15 => {
                let sole = -self.ankle / height;
                block(
                    Vec3::new(-0.028, sole, -0.035),
                    Vec3::new(0.028, 0.01, 0.11),
                )
            }
            _ => {
                let length = self.length(part);
                let thickness = if part < THIGH { 0.14 } else { 0.16 };
                let middle = -0.85 * length..-0.15 * length;
                let middle = points.iter().filter(|point| middle.contains(&point.y));
                let mut radii: Vec<_> = middle.map(|point| point.x.hypot(point.z)).collect();
                radii.sort_by(f32::total_cmp);
                let radius = radii.get(radii.len() / 2).copied();
                let radius = radius.unwrap_or(thickness * length);
                let radius = radius.clamp(0.08 * length, 0.35 * length);
                Flesh::Capsule {
                    ends: [radius * 0.7, length - radius * 0.7].map(|y| Vec3::NEG_Y * y),
                    radius,
                }
            }
        }
    }
}

/// The mass of a part of a body with this mass.
pub(super) fn mass(part: usize, total: f32) -> f32 {
    total * MASS[part] / MASS.iter().sum::<f32>()
}

/// Whether two parts of the same body can touch. Parts that are close to each other
/// anyway cannot, because they would push each other away.
pub(super) fn can_touch(a: usize, b: usize) -> bool {
    let (a, b) = (a.min(b), a.max(b));
    let forearm = |part| (LOWER_ARM..THIGH).contains(&part);
    match (a, b) {
        (PELVIS..=HEAD, b) if forearm(b) => true,
        (a, b) if forearm(a) && b >= THIGH => b < FOOT,
        (a, b) if forearm(a) && forearm(b) => side(a) != side(b),
        _ => false,
    }
}

/// Finds the bone of every part, by its name or by where it is.
fn find_bones(
    skeleton: &Skeleton,
    chosen: &BTreeMap<BodyPart, String>,
) -> Result<[usize; PARTS], String> {
    let names: Vec<_> = skeleton.bones().iter().map(|b| simplify(&b.name)).collect();
    let find = |part: usize, side: Option<bool>, known: &[&str]| {
        let part = BodyPart::ALL[part];
        if let Some(name) = chosen.get(&part) {
            let bone = skeleton.find(name);
            return bone.ok_or_else(|| format!("it has no bone `{name}` for {part:?}"));
        }
        let mut known = known.iter().filter_map(|known| {
            let same = |(name, its_side): &(String, Option<bool>)| {
                name == known && (side.is_none() || *its_side == side)
            };
            names.iter().position(same)
        });
        known
            .next()
            .ok_or_else(|| format!("no bone looks like {part:?}"))
    };

    let mut bones = [0; PARTS];
    bones[PELVIS] = find(PELVIS, None, &["hips", "hip", "pelvis"])?;
    bones[HEAD] = find(HEAD, None, &["neck", "head"])?;
    for i in 0..2 {
        let side = Some(i == 0);
        bones[UPPER_ARM + i] = find(UPPER_ARM + i, side, &["upperarm", "arm", "uparm"])?;
        let lower = ["lowerarm", "forearm", "loarm", "elbow"];
        bones[LOWER_ARM + i] = find(LOWER_ARM + i, side, &lower)?;
        bones[HAND + i] = find(HAND + i, side, &["hand", "wrist", "fist"])?;
        let thigh = ["thigh", "upperleg", "upleg"];
        bones[THIGH + i] = find(THIGH + i, side, &thigh)?;
        let shin = ["shin", "calf", "lowerleg", "loleg", "leg", "knee"];
        bones[SHIN + i] = find(SHIN + i, side, &shin)?;
        bones[FOOT + i] = find(FOOT + i, side, &["foot", "ankle"])?;
    }

    // Everyone names and divides the back differently.
    let ancestors = |bone: usize| {
        std::iter::successors(Some(bone), |bone| skeleton.bones()[*bone].parent).skip(1)
    };
    let is_above = |bone: usize, above: usize| ancestors(bone).any(|bone| bone == above);
    bones[CHEST] = if chosen.contains_key(&BodyPart::Chest) {
        find(CHEST, None, &[])?
    } else {
        let arms = [bones[UPPER_ARM], bones[UPPER_ARM + 1]];
        let mut common = ancestors(bones[HEAD]);
        let common = common.find(|bone| arms.iter().all(|arm| is_above(*arm, *bone)));
        common.ok_or("the arms and the neck are not attached to the same bone")?
    };
    bones[SPINE] = if chosen.contains_key(&BodyPart::Spine) {
        find(SPINE, None, &[])?
    } else {
        let back = ancestors(bones[CHEST]).take_while(|bone| *bone != bones[PELVIS]);
        back.last()
            .ok_or("there is no bone between pelvis and chest")?
    };

    for part in 1..PARTS {
        let parent = PARENT[part];
        if !is_above(bones[part], bones[parent]) {
            let name = |part: usize| &skeleton.bones()[bones[part]].name;
            let (part, parent) = (name(part), name(parent));
            return Err(format!("its bone `{part}` is not attached to `{parent}`"));
        }
    }
    Ok(bones)
}

/// Reduces the name of a bone to what it says about the body, and whether it is on the left
/// (`true`) or right side. `mixamorig:LeftUpLeg` becomes `upleg`, and so does `up_leg.L`.
fn simplify(name: &str) -> (String, Option<bool>) {
    let mut words: Vec<String> = vec![String::new()];
    let mut previous = ' ';
    for c in name.chars() {
        let new_word = !c.is_alphabetic() || (c.is_uppercase() && previous.is_lowercase());
        if new_word {
            words.push(String::new());
        }
        if c.is_alphabetic() {
            words.last_mut().unwrap().extend(c.to_lowercase());
        }
        previous = c;
    }
    let mut side = None;
    words.retain(|word| match &**word {
        "left" | "l" => {
            side = Some(true);
            false
        }
        "right" | "r" => {
            side = Some(false);
            false
        }
        // Prefixes of various programs.
        "mixamorig" | "def" | "bip" | "j" | "bone" => false,
        _ => true,
    });
    (words.concat(), side)
}

/// The turns of all bones of a model.
pub(super) fn turns(bones: &[Affine3A]) -> impl Fn(usize) -> Quat + '_ {
    |bone| {
        let (_, rotation, _) = bones[bone].to_scale_rotation_translation();
        rotation.normalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bones_are_recognized_by_their_names() {
        let simple = |name| simplify(name);
        for name in [
            "mixamorig:LeftUpLeg",
            "mixamorigLeftUpLeg",
            "up_leg.L",
            "L_UpLeg",
        ] {
            assert_eq!(simple(name), ("upleg".into(), Some(true)), "{name}");
        }
        assert_eq!(simple("Bip01 R Forearm"), ("forearm".into(), Some(false)));
        assert_eq!(simple("DEF-upper_arm.R"), ("upperarm".into(), Some(false)));
        assert_eq!(simple("spine_02"), ("spine".into(), None));
        // Not the hand itself.
        assert_eq!(simple("LeftHandThumb1").0, "handthumb");
    }

    #[test]
    fn joints_are_mirrored() {
        let [left, right] = [UPPER_ARM, UPPER_ARM + 1].map(|part| joint(part).center);
        let [left, right] = [left, right].map(|center| center * Vec3::NEG_Y);
        assert!(left.x > 0.3 && left.z > 0.3, "{left}");
        assert!((left * Vec3::new(-1.0, 1.0, 1.0)).distance(right) < 1e-5);
    }

    #[test]
    fn only_distant_parts_touch() {
        assert!(can_touch(HAND, CHEST) && can_touch(CHEST, HAND));
        assert!(can_touch(HAND, HAND + 1));
        assert!(can_touch(LOWER_ARM, THIGH + 1));
        assert!(!can_touch(LOWER_ARM, HAND));
        assert!(!can_touch(SPINE, CHEST));
        assert!(!can_touch(FOOT, FOOT + 1));
    }
}
