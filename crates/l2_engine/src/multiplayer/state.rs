//! What others need to know about an entity all the time, in as few bytes as possible.

use glam::{Quat, Vec3};
use l2_animation::{BonePose, Pose};
use l2_ecs::{Entity, World};
use l2_net::wire::{Error, Reader, Writer};

use crate::{
    Transform,
    animation::CurrentPose,
    character::Motion,
    ragdoll::{Ragdoll, RagdollState},
};

/// Fractions of a meter.
const PRECISION: f32 = 1024.0;

const HAS_PLACE: u8 = 1;
const HAS_SCALE: u8 = 2;
const HAS_POSE: u8 = 4;
/// The bits above contain a [`RagdollState`].
const RAGDOLL_SHIFT: u8 = 3;

const RAGDOLL_STATES: [RagdollState; 6] = [
    RagdollState::Animated,
    RagdollState::Balancing,
    RagdollState::Falling,
    RagdollState::Down,
    RagdollState::GettingUp,
    RagdollState::Returning,
];

/// How an entity is at a certain moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub place: Option<Transform>,
    pub ragdoll: RagdollState,
    pub pose: Option<PartialPose>,
}

/// The bones of a model. What is `None` is the way it usually is.
#[derive(Clone, Debug, PartialEq)]
pub struct PartialPose(pub Vec<PartialBone>);

#[derive(Clone, Debug, PartialEq)]
pub struct PartialBone {
    rotation: Option<Quat>,
    translation: Option<Vec3>,
    scale: Option<Vec3>,
}

/// Bones that do not differ from the usual pose by more than this do not move, in meters.
const STILL: f32 = 5e-4;

/// The state of an entity as bytes.
pub fn write(world: &World, entity: Entity) -> Vec<u8> {
    let mut writer = Writer::default();
    let place = world.get::<Transform>(entity);
    let pose = world.get::<CurrentPose>(entity);
    let ragdoll = world.get::<Ragdoll>(entity);
    let ragdoll = ragdoll.map_or(RagdollState::Animated, |ragdoll| ragdoll.state());
    let ragdoll = RAGDOLL_STATES.iter().position(|state| *state == ragdoll);

    let has_scale = place.as_ref().is_some_and(|place| place.scale != Vec3::ONE);
    let mut flags = (ragdoll.unwrap_or(0) as u8) << RAGDOLL_SHIFT;
    flags |= if place.is_some() { HAS_PLACE } else { 0 };
    flags |= if has_scale { HAS_SCALE } else { 0 };
    flags |= if pose.is_some() { HAS_POSE } else { 0 };
    writer.u8(flags);
    if let Some(place) = place {
        write_point(&mut writer, place.translation);
        write_rotation(&mut writer, place.rotation, 15);
        if has_scale {
            write_vector(&mut writer, place.scale);
        }
    }
    if let Some(pose) = pose {
        let rest = pose.rig().skeleton.rest_pose();
        let bones = &pose.current().0;
        writer.number(bones.len() as u64);
        for (bone, rest) in bones.iter().zip(&rest.0) {
            write_bone(&mut writer, bone, rest);
        }
    }
    writer.into_bytes()
}

fn write_bone(writer: &mut Writer, bone: &BonePose, rest: &BonePose) {
    let turned = bone.rotation.dot(rest.rotation).abs() < 0.999_999;
    let moved = !bone.translation.abs_diff_eq(rest.translation, STILL);
    let scaled = !bone.scale.abs_diff_eq(rest.scale, STILL);
    writer.u8(u8::from(turned) | u8::from(moved) << 1 | u8::from(scaled) << 2);
    if turned {
        write_rotation(writer, bone.rotation, 10);
    }
    if moved {
        write_point(writer, bone.translation);
    }
    if scaled {
        write_vector(writer, bone.scale);
    }
}

impl State {
    pub fn read(reader: &mut Reader) -> Result<Self, Error> {
        let flags = reader.u8()?;
        let ragdoll = RAGDOLL_STATES.get(usize::from(flags >> RAGDOLL_SHIFT));
        let mut state = Self {
            ragdoll: *ragdoll.ok_or(Error::Invalid)?,
            ..Self::default()
        };
        if flags & HAS_PLACE != 0 {
            state.place = Some(Transform {
                translation: read_point(reader)?,
                rotation: read_rotation(reader, 15)?,
                scale: match flags & HAS_SCALE != 0 {
                    true => read_vector(reader)?,
                    false => Vec3::ONE,
                },
            });
        }
        if flags & HAS_POSE != 0 {
            let count = reader.number()?;
            // Collecting stops at the end of the data, however many this claims to be.
            let bones = (0..count).map(|_| read_bone(reader));
            state.pose = Some(PartialPose(bones.collect::<Result<_, _>>()?));
        }
        Ok(state)
    }

    /// Blends from `self` (at 0) to `other` (at 1).
    pub fn blend(&self, other: &Self, amount: f32) -> Self {
        let nearest = if amount < 0.5 { self } else { other };
        let place = match (&self.place, &other.place) {
            // Those who are far away have not walked there.
            (Some(a), Some(b)) if a.translation.distance(b.translation) < 3.0 => {
                Some(a.interpolate(b, amount))
            }
            _ => nearest.place,
        };
        let pose = match (&self.pose, &other.pose) {
            (Some(a), Some(b)) if a.0.len() == b.0.len() => {
                let bones = a.0.iter().zip(&b.0);
                let bones = bones.map(|(a, b)| a.blend(b, amount));
                Some(PartialPose(bones.collect()))
            }
            _ => nearest.pose.clone(),
        };
        Self {
            place,
            pose,
            ragdoll: nearest.ragdoll,
        }
    }
}

impl PartialPose {
    pub fn complete(&self, rest: &Pose) -> Option<Pose> {
        let bones = self.0.iter().zip(&rest.0).map(|(bone, rest)| BonePose {
            rotation: bone.rotation.unwrap_or(rest.rotation),
            translation: bone.translation.unwrap_or(rest.translation),
            scale: bone.scale.unwrap_or(rest.scale),
        });
        (self.0.len() == rest.0.len()).then(|| Pose(bones.collect()))
    }
}

impl PartialBone {
    fn blend(&self, other: &Self, amount: f32) -> Self {
        fn blend<T: Copy>(a: Option<T>, b: Option<T>, blend: impl Fn(T, T) -> T) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(blend(a, b)),
                // The usual one is hardly different, or this would not have changed.
                _ => a.or(b),
            }
        }
        let vector = |a: Vec3, b: Vec3| a.lerp(b, amount);
        Self {
            rotation: blend(self.rotation, other.rotation, |a, b| a.slerp(b, amount)),
            translation: blend(self.translation, other.translation, vector),
            scale: blend(self.scale, other.scale, vector),
        }
    }
}

fn read_bone(reader: &mut Reader) -> Result<PartialBone, Error> {
    let flags = reader.u8()?;
    let rotation = (flags & 1 != 0).then(|| read_rotation(reader, 10));
    let rotation = rotation.transpose()?;
    let translation = (flags & 2 != 0).then(|| read_point(reader)).transpose()?;
    let scale = (flags & 4 != 0).then(|| read_vector(reader)).transpose()?;
    Ok(PartialBone {
        rotation,
        translation,
        scale,
    })
}

fn write_point(writer: &mut Writer, point: Vec3) {
    for value in point.to_array() {
        writer.signed((value * PRECISION).round() as i64);
    }
}

fn read_point(reader: &mut Reader) -> Result<Vec3, Error> {
    let mut read = || Ok(reader.signed()? as f32 / PRECISION);
    Ok(Vec3::new(read()?, read()?, read()?))
}

fn write_vector(writer: &mut Writer, vector: Vec3) {
    for value in vector.to_array() {
        writer.f32(value);
    }
}

fn read_vector(reader: &mut Reader) -> Result<Vec3, Error> {
    let vector = Vec3::new(reader.f32()?, reader.f32()?, reader.f32()?);
    vector.is_finite().then_some(vector).ok_or(Error::Invalid)
}

fn rotation_bytes(bits: u32) -> usize {
    (3 * bits + 2).div_ceil(8) as usize
}

/// The largest of the four numbers follows from the others, which are never larger than
/// `sqrt(0.5)`.
fn write_rotation(writer: &mut Writer, rotation: Quat, bits: u32) {
    let values = rotation.normalize().to_array();
    let largest = (0..4).max_by(|a, b| values[*a].abs().total_cmp(&values[*b].abs()));
    let largest = largest.unwrap_or(3);
    // The opposite is the same rotation.
    let sign = if values[largest] < 0.0 { -1.0 } else { 1.0 };
    let most = ((1_u64 << bits) - 1) as f32;
    let mut packed = largest as u64;
    for (_, value) in values.iter().enumerate().filter(|(i, _)| *i != largest) {
        let share = value * sign * std::f32::consts::FRAC_1_SQRT_2 + 0.5;
        packed = packed << bits | (share * most).round().clamp(0.0, most) as u64;
    }
    writer.bytes(&packed.to_le_bytes()[..rotation_bytes(bits)]);
}

fn read_rotation(reader: &mut Reader, bits: u32) -> Result<Quat, Error> {
    let mut bytes = [0; 8];
    let count = rotation_bytes(bits);
    bytes[..count].copy_from_slice(reader.bytes(count)?);
    let mut packed = u64::from_le_bytes(bytes);
    let most = (1_u64 << bits) - 1;
    let largest = (packed >> (3 * bits)) as usize & 3;
    let mut values = [0.0_f32; 4];
    for i in (0..4).rev().filter(|i| *i != largest) {
        let share = (packed & most) as f32 / most as f32;
        values[i] = (share - 0.5) * std::f32::consts::SQRT_2;
        packed >>= bits;
    }
    let rest: f32 = values.iter().map(|value| value * value).sum();
    values[largest] = (1.0 - rest).max(0.0).sqrt();
    Ok(Quat::from_array(values).normalize())
}

/// Exactly, since both sides continue with this.
pub fn write_motion(writer: &mut Writer, motion: &Motion) {
    write_vector(writer, motion.feet);
    write_vector(writer, motion.velocity);
    writer.u8(u8::from(motion.grounded) | u8::from(motion.crouched) << 1);
    writer.f32(motion.jump);
    writer.f32(motion.airborne);
}

pub fn read_motion(reader: &mut Reader) -> Result<Motion, Error> {
    let (feet, velocity) = (read_vector(reader)?, read_vector(reader)?);
    let flags = reader.u8()?;
    Ok(Motion {
        feet,
        velocity,
        grounded: flags & 1 != 0,
        crouched: flags & 2 != 0,
        jump: reader.f32()?,
        airborne: reader.f32()?,
    })
}
