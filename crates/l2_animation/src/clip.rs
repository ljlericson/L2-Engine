use std::ops::{Add, Mul};

use glam::{Quat, Vec3};

use crate::Pose;

/// A recorded movement, such as a step or a jump.
#[derive(Clone, Debug, Default)]
pub struct Clip {
    name: String,
    duration: f32,
    tracks: Vec<Track>,
}

/// One kind of movement of one bone.
#[derive(Clone, Debug)]
pub struct Track {
    /// An index into the skeleton.
    pub bone: usize,
    pub motion: Motion,
}

#[derive(Clone, Debug)]
pub enum Motion {
    Translation(Keys<Vec3>),
    Rotation(Keys<Quat>),
    Scale(Keys<Vec3>),
}

impl Clip {
    /// The clip lasts until the last key.
    pub fn new(name: impl Into<String>, tracks: Vec<Track>) -> Self {
        let ends = tracks.iter().map(|track| match &track.motion {
            Motion::Translation(keys) | Motion::Scale(keys) => keys.end(),
            Motion::Rotation(keys) => keys.end(),
        });
        Self {
            name: name.into(),
            duration: ends.fold(0.0, f32::max),
            tracks,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// In seconds.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Changes `pose` to what it is `time` seconds after the start. Whatever the clip
    /// does not move stays as it is.
    pub fn sample(&self, time: f32, pose: &mut Pose) {
        for track in &self.tracks {
            let Some(bone) = pose.0.get_mut(track.bone) else {
                continue;
            };
            match &track.motion {
                Motion::Translation(keys) => bone.translation = keys.sample(time),
                Motion::Rotation(keys) => bone.rotation = keys.sample(time),
                Motion::Scale(keys) => bone.scale = keys.sample(time),
            }
        }
    }
}

/// What happens between two keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    /// Nothing, until it jumps to the next key.
    Step,
    Linear,
    /// A smooth curve. Each key has three values: the slope before it, the value
    /// itself, and the slope after it.
    Cubic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeysError {
    #[error("there are no keys")]
    Empty,
    #[error("the times of the keys are not in order")]
    Unordered,
    #[error("the number of values does not match the number of keys")]
    WrongCount,
}

/// Values at certain times.
#[derive(Clone, Debug)]
pub struct Keys<T> {
    times: Vec<f32>,
    values: Vec<T>,
    interpolation: Interpolation,
}

/// Something that [`Keys`] can move.
pub trait KeyValue: Copy + Add<Output = Self> + Mul<f32, Output = Self> {
    fn blend(self, other: Self, amount: f32) -> Self;

    /// Makes the result of a calculation valid again.
    fn normalized(self) -> Self;
}

impl KeyValue for Vec3 {
    fn blend(self, other: Self, amount: f32) -> Self {
        self.lerp(other, amount)
    }

    fn normalized(self) -> Self {
        self
    }
}

impl KeyValue for Quat {
    fn blend(self, other: Self, amount: f32) -> Self {
        self.slerp(other, amount)
    }

    fn normalized(self) -> Self {
        let length = self.length();
        if length > 1e-6 && length.is_finite() {
            self / length
        } else {
            Self::IDENTITY
        }
    }
}

impl<T: KeyValue> Keys<T> {
    pub fn new(
        times: Vec<f32>,
        mut values: Vec<T>,
        interpolation: Interpolation,
    ) -> Result<Self, KeysError> {
        if times.is_empty() {
            return Err(KeysError::Empty);
        }
        if !times.is_sorted() || times.iter().any(|time| !time.is_finite()) {
            return Err(KeysError::Unordered);
        }
        let cubic = interpolation == Interpolation::Cubic;
        if values.len() != times.len() * if cubic { 3 } else { 1 } {
            return Err(KeysError::WrongCount);
        }
        // The slopes of cubic keys must stay as they are.
        let (first, step) = if cubic { (1, 3) } else { (0, 1) };
        for value in values.iter_mut().skip(first).step_by(step) {
            *value = value.normalized();
        }
        Ok(Self {
            times,
            values,
            interpolation,
        })
    }

    fn end(&self) -> f32 {
        self.times[self.times.len() - 1]
    }

    /// Before the first key and after the last one, the value stays the same.
    pub fn sample(&self, time: f32) -> T {
        let cubic = self.interpolation == Interpolation::Cubic;
        let value = |i: usize| self.values[if cubic { i * 3 + 1 } else { i }];
        let next = self.times.partition_point(|key| *key <= time);
        if next == 0 {
            return value(0);
        }
        let last = next - 1;
        if next == self.times.len() {
            return value(last);
        }

        let span = self.times[next] - self.times[last];
        let t = (time - self.times[last]) / span;
        match self.interpolation {
            Interpolation::Step => value(last),
            Interpolation::Linear => value(last).blend(value(next), t),
            Interpolation::Cubic => {
                let slope_after = self.values[last * 3 + 2] * span;
                let slope_before = self.values[next * 3] * span;
                let (t2, t3) = (t * t, t * t * t);
                let sum = value(last) * (2.0 * t3 - 3.0 * t2 + 1.0)
                    + slope_after * (t3 - 2.0 * t2 + t)
                    + value(next) * (3.0 * t2 - 2.0 * t3)
                    + slope_before * (t3 - t2);
                sum.normalized()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BonePose;

    fn keys(interpolation: Interpolation, values: &[f32]) -> Keys<Vec3> {
        let values = values.iter().map(|x| Vec3::X * *x).collect();
        Keys::new(vec![1.0, 2.0, 4.0], values, interpolation).unwrap()
    }

    #[test]
    fn values_follow_the_keys() {
        let step = keys(Interpolation::Step, &[1.0, 3.0, 7.0]);
        let linear = keys(Interpolation::Linear, &[1.0, 3.0, 7.0]);
        let cases = [
            (0.0, 1.0, 1.0),
            (1.0, 1.0, 1.0),
            (1.5, 1.0, 2.0),
            (2.0, 3.0, 3.0),
            (3.0, 3.0, 5.0),
            (4.0, 7.0, 7.0),
            (9.0, 7.0, 7.0),
        ];
        for (time, stepped, between) in cases {
            assert_eq!(step.sample(time).x, stepped, "at {time}");
            assert_eq!(linear.sample(time).x, between, "at {time}");
        }
    }

    #[test]
    fn cubic_keys_follow_their_slopes() {
        // f(t) = t², whose slope is 2t.
        let square = |t: f32| [2.0 * t, t * t, 2.0 * t];
        let values: Vec<_> = [1.0, 2.0, 4.0].into_iter().flat_map(square).collect();
        let keys = keys(Interpolation::Cubic, &values);
        for time in [1.0, 1.25, 1.9, 2.0, 3.0, 3.5, 4.0] {
            let difference = keys.sample(time).x - time * time;
            assert!(difference.abs() < 1e-5, "at {time}");
        }
    }

    #[test]
    fn unusable_keys_are_refused() {
        let new = |times: &[f32], count| {
            let values = vec![Vec3::ZERO; count];
            Keys::new(times.to_vec(), values, Interpolation::Linear).map(|_| ())
        };
        assert_eq!(new(&[], 0), Err(KeysError::Empty));
        assert_eq!(new(&[1.0, 0.5], 2), Err(KeysError::Unordered));
        assert_eq!(new(&[0.0, f32::NAN], 2), Err(KeysError::Unordered));
        assert_eq!(new(&[0.0, 1.0], 3), Err(KeysError::WrongCount));
        assert_eq!(new(&[0.0, 1.0, 1.0], 3), Ok(()));
    }

    #[test]
    fn clips_only_change_what_they_move() {
        let rotation = Quat::from_rotation_x(1.0);
        let turn = Keys::new(vec![0.0], vec![rotation * 5.0], Interpolation::Step).unwrap();
        let track = |bone, motion| Track { bone, motion };
        let clip = Clip::new(
            "nod",
            vec![
                track(1, Motion::Rotation(turn)),
                track(
                    1,
                    Motion::Scale(keys(Interpolation::Linear, &[1.0, 2.0, 3.0])),
                ),
                // There is no such bone.
                track(9, Motion::Scale(keys(Interpolation::Linear, &[0.0; 3]))),
            ],
        );
        assert_eq!(clip.duration(), 4.0);
        let start = BonePose {
            translation: Vec3::ONE,
            ..Default::default()
        };
        let mut pose = Pose(vec![start; 2]);
        clip.sample(2.0, &mut pose);
        assert_eq!(pose.0[0], start);
        assert_eq!(pose.0[1].translation, Vec3::ONE);
        assert!(pose.0[1].rotation.abs_diff_eq(rotation, 1e-6));
        assert_eq!(pose.0[1].scale.x, 2.0);
    }
}
