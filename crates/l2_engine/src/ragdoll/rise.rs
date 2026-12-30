//! Getting up from the ground. This is an animation that is made up on the spot, from
//! wherever the body lies.

use std::array;

use glam::{Quat, Vec3};

use super::{anatomy::*, figure::*};
use crate::Transform;

pub(super) struct Rise {
    /// How the body was lying.
    start: Figure,
    keys: Vec<(f32, Key)>,
    time: f32,
    /// The height that no joint may sink below.
    floor: f32,
}

/// A posture, described by where hands and feet are.
#[derive(Clone, Copy)]
struct Key {
    root: Vec3,
    /// Pelvis, spine, chest and head.
    trunk: [Quat; 4],
    ankles: [Vec3; 2],
    feet: [Quat; 2],
    wrists: [Vec3; 2],
    /// Where knees and elbows point.
    knees: [Vec3; 2],
    elbows: [Vec3; 2],
}

impl Rise {
    /// How long it takes to go from the last key to the animation, in seconds.
    const STAND: f32 = 0.75;
    /// How long it takes to forget the start.
    const FORGET: f32 = 0.45;

    /// Also returns where the body will stand, facing along Z. `ground` finds the height of
    /// the ground at a point.
    pub fn new(
        start: &Figure,
        ankle: f32,
        ground: impl Fn(Vec3) -> Option<f32>,
    ) -> (Self, Transform) {
        let joints = start.joints();
        let leg = start.anchors[SHIN].length() + start.anchors[FOOT].length();
        let on_back = (start.turns[CHEST] * Vec3::Z).y > -0.1;
        let along = flat(joints[HEAD] - joints[PELVIS]);
        let along = along.try_normalize().unwrap_or(Vec3::Z);
        let facing = heading(if on_back { -along } else { along });

        let origin = flat(start.root);
        let height = ground(start.root).unwrap_or(start.root.y);
        // Coordinates are relative to where the pelvis lies, and to the length of the legs.
        let place = |x: f32, y: f32, z: f32| {
            let point = origin + facing * Vec3::new(x, 0.0, z) * leg;
            let probe = point + Vec3::Y * start.root.y;
            let height = ground(probe)
                .unwrap_or(height)
                .clamp(height - 0.4, height + 0.4);
            point + Vec3::Y * (height + y * leg)
        };
        let pitch = |degrees: f32| facing * Quat::from_rotation_x(degrees.to_radians());
        let both = |f: &dyn Fn(f32) -> Vec3| [f(1.0), f(-1.0)];
        let sole = ankle / leg;
        let knees = both(&|side| facing * Vec3::new(side * 0.25, 0.3, 1.0));
        let elbows = both(&|side| facing * Vec3::new(side * 0.7, -0.2, -1.0));

        let (keys, end) = if on_back {
            let ankles = both(&|side| place(side * 0.13, sole, 0.5));
            let sit = Key {
                root: place(0.0, 0.14, 0.0),
                trunk: [-8.0, 8.0, 28.0, 20.0].map(pitch),
                ankles,
                feet: [facing; 2],
                wrists: both(&|side| place(side * 0.32, 0.07, -0.2)),
                knees,
                elbows,
            };
            let crouch = Key {
                root: place(0.0, 0.4, 0.33),
                trunk: [38.0, 52.0, 58.0, 25.0].map(pitch),
                wrists: both(&|side| place(side * 0.2, 0.32, 0.75)),
                ..sit
            };
            (vec![(0.95, sit), (1.6, crouch)], 0.5)
        } else {
            let back = Quat::from_rotation_x(1.25);
            let fours = Key {
                root: place(0.0, 0.56, -0.05),
                trunk: [72.0, 80.0, 84.0, 40.0].map(pitch),
                ankles: both(&|side| place(side * 0.12, 0.13, -0.5)),
                feet: [facing * back; 2],
                wrists: both(&|side| place(side * 0.22, 0.07, 0.6)),
                knees: both(&|side| facing * Vec3::new(side * 0.1, -0.4, 1.0)),
                elbows,
            };
            let kneel = Key {
                root: place(0.0, 0.56, 0.08),
                trunk: [22.0, 34.0, 40.0, 12.0].map(pitch),
                ankles: [place(0.13, sole, 0.45), place(-0.12, 0.13, -0.42)],
                feet: [facing, facing * back],
                wrists: [place(0.14, 0.62, 0.45), place(-0.25, 0.45, 0.35)],
                knees: [knees[0], fours.knees[1]],
                elbows,
            };
            (vec![(0.85, fours), (1.6, kneel)], 0.45)
        };
        let place = Transform {
            translation: place(0.0, 0.0, end),
            rotation: facing,
            ..Default::default()
        };
        let rise = Self {
            start: *start,
            keys,
            time: 0.0,
            floor: lowest(start).min(height + 0.05 * leg),
        };
        (rise, place)
    }

    /// Advances by `dt` seconds. `goal` is the animation at the final place. Returns `None`
    /// once that is reached.
    pub fn advance(&mut self, dt: f32, goal: &Figure) -> Option<Figure> {
        self.time += dt;
        let time = self.time;
        let last = self.keys.last()?.0;
        let end = last + Self::STAND;
        if time >= end {
            return None;
        }

        let mut before = (0.0, Key::of(&self.start));
        let after = [(end, Key::of(goal))];
        let mut after = self.keys.iter().chain(&after);
        let after = after.find(|(at, _)| {
            time < *at || {
                before = *self
                    .keys
                    .iter()
                    .find(|(key, _)| key == at)
                    .unwrap_or(&before);
                false
            }
        })?;
        let t = (time - before.0) / (after.0 - before.0);
        let key = before.1.blend(&after.1, t);

        let progress = smooth(time, 0.0, end);
        let mut figure = self.start.blend(goal, progress);
        key.apply(&mut figure, self.floor);
        let figure = self.start.blend(&figure, smooth(time, 0.0, Self::FORGET));
        // The key only describes the animation roughly.
        let mut figure = figure.blend(goal, smooth(time, last + 0.25, end));
        figure.root.y += (self.floor - lowest(&figure)).max(0.0);
        Some(figure)
    }
}

impl Key {
    fn of(figure: &Figure) -> Self {
        let joints = figure.joints();
        let middle = |start: usize, joint: usize, end: usize| {
            let straight = (joints[end] - joints[start]).normalize_or_zero();
            (joints[joint] - joints[start]).reject_from(straight.normalize_or(Vec3::Y))
        };
        // Almost straight limbs do not point anywhere.
        let point = |bend: Vec3, usual: Vec3| (bend * 8.0 + usual).normalize_or(usual);
        Self {
            root: figure.root,
            trunk: array::from_fn(|part| figure.turns[part]),
            ankles: array::from_fn(|i| joints[FOOT + i]),
            feet: array::from_fn(|i| figure.turns[FOOT + i]),
            wrists: array::from_fn(|i| joints[HAND + i]),
            knees: array::from_fn(|i| {
                let usual = figure.turns[THIGH + i] * Vec3::Z;
                point(middle(THIGH + i, SHIN + i, FOOT + i), usual)
            }),
            elbows: array::from_fn(|i| {
                let usual = figure.turns[UPPER_ARM + i] * Vec3::NEG_Z;
                point(middle(UPPER_ARM + i, LOWER_ARM + i, HAND + i), usual)
            }),
        }
    }

    fn blend(&self, other: &Self, t: f32) -> Self {
        // Slow down at the keys, but do not stop.
        let t = (t + smooth(t, 0.0, 1.0)) / 2.0;
        let points = |a: &[Vec3; 2], b: &[Vec3; 2]| array::from_fn(|i| a[i].lerp(b[i], t));
        let mut ankles: [Vec3; 2] = points(&self.ankles, &other.ankles);
        for (i, ankle) in ankles.iter_mut().enumerate() {
            let distance = flat(self.ankles[i]).distance(flat(other.ankles[i]));
            let lift = (0.3 * distance).min(0.1);
            ankle.y += lift * (t * std::f32::consts::PI).sin();
        }
        Self {
            root: self.root.lerp(other.root, t),
            trunk: array::from_fn(|i| self.trunk[i].slerp(other.trunk[i], t)),
            ankles,
            feet: array::from_fn(|i| self.feet[i].slerp(other.feet[i], t)),
            wrists: points(&self.wrists, &other.wrists),
            knees: points(&self.knees, &other.knees),
            elbows: points(&self.elbows, &other.elbows),
        }
    }

    /// Knees and elbows stay above `floor` if possible.
    fn apply(&self, figure: &mut Figure, floor: f32) {
        figure.root = self.root;
        figure.turns[..4].copy_from_slice(&self.trunk);
        for i in 0..2 {
            for up in 0..8 {
                let up = Vec3::Y * up as f32 * 0.3;
                figure.place_hand(i, self.wrists[i], self.elbows[i] + up);
                if figure.joints()[LOWER_ARM + i].y > floor {
                    break;
                }
            }
            for up in 0..8 {
                let up = Vec3::Y * up as f32 * 0.3;
                figure.place_foot(i, self.ankles[i], self.feet[i], self.knees[i] + up);
                if figure.joints()[SHIN + i].y > floor {
                    break;
                }
            }
        }
    }
}

fn lowest(figure: &Figure) -> f32 {
    let heights = figure.joints().map(|joint| joint.y);
    heights.into_iter().fold(f32::INFINITY, f32::min)
}
