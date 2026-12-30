//! Finds out how the surroundings change what the player hears.
//!
//! A few rays per frame feel out the surroundings of the listener. They tell how large the
//! room is, how much of the sound its walls swallow, how open it is, and which walls are
//! far enough away for an echo. For each sound, more rays find out whether something is in
//! its way, and whether it finds a way around.

use std::{collections::HashMap, f32::consts::PI};

use glam::Vec3;
use l2_audio::{Audio, Echo, Room, Voice};
use l2_ecs::World;

use crate::physics::{Collider, Physics};

/// The number of directions, and how many of them are looked at again in each frame.
const PROBES: usize = 64;
const PROBES_PER_FRAME: usize = 8;
/// How far they reach, in meters.
const REACH: f32 = 120.0;
/// Whoever moves farther than this in one frame is somewhere else.
const TELEPORT: f32 = 3.0;
/// The ear does not hear the echo of a closer wall as a sound of its own.
const CLOSEST_ECHO: f32 = 8.0;
/// Half the size of a wall that throws back all of the sound, in meters.
const WALL: f32 = 1.5;
/// Where sound that goes up into the sky may bend down again.
const OVER: f32 = 12.0;
/// How many probes tell whether a sound finds a way around, at first and in each frame.
const FIRST_WAYS: usize = 16;
const WAYS_PER_FRAME: usize = 4;

/// Lets sounds with a [`Place`](l2_audio::Place) be muffled by what is in their way, and
/// lets the surroundings of the listener answer with echoes and reverberation.
///
/// This uses the colliders of the world. People are ignored.
pub struct Acoustics {
    /// Whether to set the [`Room`]. Without this, the game can do it itself, with
    /// [`Audio::set_room`].
    pub rooms: bool,
    /// Whether anything is muffled.
    pub muffling: bool,
    probes: [Probe; PROBES],
    /// The first of the next probes.
    next: usize,
    /// Where the listener was, or `None` before the first update.
    listener: Option<Vec3>,
    /// Those that something is between.
    sounds: HashMap<Voice, Sound>,
    updates: u64,
}

#[derive(Clone, Copy)]
struct Probe {
    direction: Vec3,
    hit: Option<Hit>,
    /// The wall that it hit, if that throws back sound to the listener.
    wall: Option<Wall>,
}

#[derive(Clone, Copy)]
struct Hit {
    point: Vec3,
    distance: f32,
    absorption: f32,
}

#[derive(Clone, Copy)]
struct Wall {
    point: Vec3,
    normal: Vec3,
    strength: f32,
}

/// What is known about something that plays.
struct Sound {
    /// The share of the probes from which it can be heard.
    ways: f32,
    /// What the mixer knows.
    muffling: f32,
    /// The latest update in which it was playing.
    seen: u64,
}

impl Default for Acoustics {
    fn default() -> Self {
        let probes = std::array::from_fn(|i| {
            // Spread evenly over a sphere, along a spiral from top to bottom.
            let height = 1.0 - (2 * i + 1) as f32 / PROBES as f32;
            let angle = i as f32 * PI * (3.0 - 5f32.sqrt());
            let radius = (1.0 - height * height).sqrt();
            Probe {
                direction: Vec3::new(radius * angle.cos(), height, radius * angle.sin()),
                hit: None,
                wall: None,
            }
        });
        Self {
            rooms: true,
            muffling: true,
            probes,
            next: 0,
            listener: None,
            sounds: HashMap::new(),
            updates: 0,
        }
    }
}

impl Acoustics {
    /// Must be called after new sounds were started, and before the update of the audio, so
    /// that they are muffled from their beginning.
    pub(crate) fn update(&mut self, audio: &mut Audio, physics: &Physics, world: &World) {
        self.updates += 1;
        let listener = audio.listener();
        if self.rooms || self.muffling {
            self.probe(listener, physics, world);
        }
        if self.rooms {
            audio.set_room(self.room(listener));
        }
        self.muffle(audio, listener, physics);
    }

    fn probe(&mut self, listener: Vec3, physics: &Physics, world: &World) {
        let last = self.listener.replace(listener);
        let all = last.is_none_or(|last| last.distance(listener) > TELEPORT);
        let count = if all { PROBES } else { PROBES_PER_FRAME };
        for i in 0..count {
            // Those of one frame go in very different directions.
            let i = (self.next + i * (PROBES / PROBES_PER_FRAME)) % PROBES + i / PROBES_PER_FRAME;
            let probe = &mut self.probes[i % PROBES];
            probe.look(listener, physics, world);
        }
        self.next = (self.next + 1) % (PROBES / PROBES_PER_FRAME);
    }

    /// What the probes found.
    fn room(&self, listener: Vec3) -> Room {
        let (mut hits, mut distance, mut absorbed) = (0.0, 0.0, 0.0);
        for probe in &self.probes {
            if let Some(hit) = probe.hit {
                hits += 1.0;
                distance += hit.distance;
                absorbed += hit.absorption;
            }
        }
        if hits == 0.0 {
            return Room::NONE;
        }
        let count = PROBES as f32;
        let size = distance / hits;
        let enclosed = hits / count;
        // Nothing comes back from the sky.
        let absorption = ((absorbed + count - hits) / count).clamp(0.01, 0.99);
        // Eyring's formula, for a room in which the way between two walls has this length.
        let decay = 0.0402 * size / -(1.0 - absorption).ln();
        // The surface of a cube with walls at this distance, in square meters.
        let surface = 13.5 * size * size;
        // How loud the sound of something becomes that is one meter away. In reality, it
        // would be about four times as much. Recordings already have some of it.
        let swallowed = surface * absorption / (1.0 - absorption);
        let level = 0.25 * (16.0 * PI / swallowed).sqrt();
        // In the open, nearly everything is gone after the first wall.
        let level = (level * enclosed * enclosed).min(0.7);
        Room {
            size,
            decay: decay.min(8.0),
            level,
            echoes: self.echoes(listener),
        }
    }

    /// The strongest echoes, each wall only once.
    fn echoes(&self, listener: Vec3) -> [Option<Echo>; Room::ECHOES] {
        let mut echoes: Vec<Echo> = Vec::new();
        for wall in self.probes.iter().filter_map(|probe| probe.wall) {
            let echo = Echo {
                direction: -wall.normal,
                distance: (listener - wall.point).dot(wall.normal),
                strength: wall.strength,
            };
            let same = |other: &Echo| {
                other.direction.dot(echo.direction) > 0.97
                    && (other.distance - echo.distance).abs() < 2.0
            };
            if echo.distance >= CLOSEST_ECHO && !echoes.iter().any(same) {
                echoes.push(echo);
            }
        }
        let loudness = |echo: &Echo| echo.strength / echo.distance;
        echoes.sort_by(|a, b| loudness(b).total_cmp(&loudness(a)));
        std::array::from_fn(|i| echoes.get(i).copied())
    }

    fn muffle(&mut self, audio: &mut Audio, listener: Vec3, physics: &Physics) {
        let places: Vec<_> = audio.places().collect();
        for (voice, place) in places {
            let known = self.sounds.get(&voice);
            // Nobody hears those anyway.
            let far = place.position.distance(listener) > place.range;
            let blocked = if self.muffling && !far {
                blocked(physics.thickness_between(listener, place.position))
            } else {
                0.0
            };
            if blocked == 0.0 && known.is_none() {
                continue;
            }
            let ways = if blocked == 0.0 {
                known.map_or(1.0, |sound| sound.ways)
            } else if let Some(sound) = known {
                // Different ones in each frame.
                let share = self.ways(physics, place.position, WAYS_PER_FRAME, self.updates);
                sound.ways + (share - sound.ways) * 0.1
            } else {
                self.ways(physics, place.position, FIRST_WAYS, 0)
            };
            let wanted = blocked * (1.0 - 0.85 * ways.sqrt());
            let sound = self.sounds.entry(voice).or_insert(Sound {
                ways,
                muffling: 0.0,
                seen: 0,
            });
            sound.ways = ways;
            sound.seen = self.updates;
            // Smaller changes are not heard.
            let end = wanted == 0.0 && sound.muffling != 0.0;
            if (wanted - sound.muffling).abs() > 0.02 || end {
                sound.muffling = wanted;
                audio.set_muffling(voice, wanted);
            }
        }
        let updates = self.updates;
        self.sounds.retain(|_, sound| sound.seen == updates);
    }

    /// Sound that is thrown back by the walls, or bent around an edge, gets everywhere.
    /// Returns how many of the places around the listener have a clear way to a source,
    /// from 0 to 1.
    fn ways(&self, physics: &Physics, source: Vec3, count: usize, turn: u64) -> f32 {
        let step = PROBES / count;
        let first = turn as usize % step;
        let open = (0..count).map(|i| {
            let probe = &self.probes[first + i * step];
            let (point, share) = match (probe.hit, self.listener) {
                (Some(hit), _) => (hit.point - probe.direction * 0.05, 1.0),
                (None, Some(listener)) => (listener + probe.direction * OVER, 0.5),
                (None, None) => return 0.0,
            };
            if physics.thickness_between(point, source) == 0.0 {
                share
            } else {
                0.0
            }
        });
        open.sum::<f32>() / count as f32
    }
}

impl Probe {
    fn look(&mut self, listener: Vec3, physics: &Physics, world: &World) {
        self.hit = None;
        self.wall = None;
        let Some(hit) = physics.sound_ray(listener, self.direction, REACH) else {
            return;
        };
        let collider = world.get::<Collider>(hit.entity);
        let absorption = collider.map_or(0.1, |collider| collider.absorption.clamp(0.0, 1.0));
        self.hit = Some(Hit {
            point: hit.point,
            distance: hit.distance,
            absorption,
        });

        // The echo of the listener's own sounds comes from where the wall is closest.
        let distance = (listener - hit.point).dot(hit.normal);
        if distance < CLOSEST_ECHO {
            return;
        }
        let side = hit.normal.any_orthonormal_vector();
        let up = hit.normal.cross(side);
        let sides = [Vec3::ZERO, side, -side, up, -up];
        let same = sides.iter().filter(|side| {
            // Small things are not a wall.
            let from = listener + **side * WALL;
            let other = physics.sound_ray(from, -hit.normal, distance + 0.5);
            other.is_some_and(|other| {
                (other.distance - distance).abs() < 0.5 && other.normal.dot(hit.normal) > 0.97
            })
        });
        let strength = same.count() as f32 / sides.len() as f32 * (1.0 - absorption);
        self.wall = (strength > 0.25).then_some(Wall {
            point: hit.point,
            normal: hit.normal,
            strength,
        });
    }
}

/// How much something muffles, from 0 to 1, by its thickness in meters. Even a pane of glass
/// is easy to hear.
fn blocked(thickness: f32) -> f32 {
    if thickness < 1e-3 {
        return 0.0;
    }
    0.35 + 0.65 * (1.0 - (-thickness / 0.08).exp())
}

#[cfg(test)]
mod tests {
    use l2_audio::{Place, Playback};
    use l2_ecs::Entity;

    use super::*;
    use crate::{Transform, physics::Shape};

    struct Test {
        world: World,
        physics: Physics,
        audio: Audio,
        acoustics: Acoustics,
    }

    impl Test {
        /// Boxes with a center and a size, on the ground or in empty space.
        fn new(ground: bool, boxes: &[(Vec3, Vec3)]) -> Self {
            let mut world = World::new();
            if ground {
                let collider = Collider {
                    absorption: 0.5,
                    ..Collider::new(Shape::HalfSpace)
                };
                world.spawn((Transform::default(), collider));
            }
            for (center, size) in boxes {
                let transform = Transform::from_translation(*center);
                world.spawn((transform, Collider::cuboid(*size)));
            }
            let mut physics = Physics::new();
            physics.step(&mut world, 1.0 / 60.0);
            Self {
                world,
                physics,
                audio: Audio::silent(),
                acoustics: Acoustics::default(),
            }
        }

        fn update(&mut self, listener: Vec3) -> Room {
            self.audio.set_listener(listener, glam::Quat::IDENTITY);
            self.acoustics
                .update(&mut self.audio, &self.physics, &self.world);
            self.audio.update();
            self.audio.room()
        }

        fn muffling(&mut self, listener: Vec3, source: Vec3) -> f32 {
            let sound = l2_audio::Sound::from_frames(vec![[0.1; 2]; 48_000], 1000);
            let playback = Playback {
                place: Some(Place::new(source)),
                ..Default::default()
            };
            let voice = self.audio.play_with(&sound, playback);
            self.update(listener);
            let sound = self.acoustics.sounds.get(&voice);
            let first = sound.map_or(0.0, |sound| sound.muffling);
            for _ in 0..120 {
                self.update(listener);
            }
            let sound = self.acoustics.sounds.get(&voice);
            let later = sound.map_or(0.0, |sound| sound.muffling);
            assert!(
                (first - later).abs() < 0.25,
                "{first} at first, then {later}"
            );
            later
        }
    }

    /// Six walls that enclose a space with a size, seen from its center.
    fn walls(size: Vec3) -> Vec<(Vec3, Vec3)> {
        let outside = size + Vec3::splat(0.4);
        let wall = |axis: Vec3| {
            let thin = outside * (Vec3::ONE - axis.abs()) + axis.abs() * 0.2;
            (axis * (size / 2.0 + Vec3::splat(0.1)), thin)
        };
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        axes.iter().flat_map(|a| [wall(*a), wall(-*a)]).collect()
    }

    #[test]
    fn rooms_reverberate_and_fields_do_not() {
        let small = Test::new(false, &walls(Vec3::new(6.0, 2.8, 7.0))).update(Vec3::ZERO);
        assert!((0.5..1.6).contains(&small.decay), "{small:?}");
        assert!(small.level > 0.3, "{small:?}");
        assert_eq!(small.echoes, [None; Room::ECHOES]);

        let hall = Test::new(false, &walls(Vec3::new(40.0, 14.0, 60.0))).update(Vec3::ZERO);
        assert!(hall.decay > 3.0 * small.decay, "{hall:?}");
        assert!(hall.level < small.level && hall.size > 3.0 * small.size);
        assert!(hall.echoes.iter().flatten().count() >= 4, "{hall:?}");

        let mut furnished = Test::new(false, &walls(Vec3::new(6.0, 2.8, 7.0)));
        let colliders = furnished.world.query::<&mut Collider>();
        { colliders }.iter().for_each(|c| c.absorption = 0.5);
        assert!(furnished.update(Vec3::ZERO).decay < 0.25 * small.decay);

        let field = Test::new(true, &[]).update(Vec3::Y * 1.7);
        assert!(field.level < 0.05 && field.decay < 0.3, "{field:?}");
        assert_eq!(field.echoes, [None; Room::ECHOES]);
        assert_eq!(Test::new(false, &[]).update(Vec3::ZERO), Room::NONE);
    }

    #[test]
    fn only_large_and_distant_walls_echo() {
        let wall = (Vec3::new(30.1, 5.0, 0.0), Vec3::new(0.2, 10.0, 40.0));
        let pole = (Vec3::new(0.0, 5.0, 20.0), Vec3::new(0.4, 10.0, 0.4));
        let mut test = Test::new(true, &[wall, pole]);
        let room = test.update(Vec3::Y * 1.7);
        let echoes: Vec<_> = room.echoes.iter().flatten().collect();
        let [echo] = echoes[..] else {
            panic!("{echoes:?}");
        };
        assert!((echo.distance - 30.0).abs() < 0.01 && echo.direction.x > 0.999);
        assert!(echo.strength > 0.8, "{echo:?}");
        // It is known where the wall is, even if no ray was sent there again.
        let room = test.update(Vec3::new(2.0, 1.7, 0.0));
        assert!((room.echoes[0].unwrap().distance - 28.0).abs() < 0.01);
        assert!(test.update(Vec3::new(25.0, 1.7, 0.0)).echoes[0].is_none());
    }

    #[test]
    fn walls_muffle_more_than_glass_and_crates() {
        let ears = Vec3::Y * 1.7;
        let source = Vec3::new(8.0, 1.0, 0.0);
        let behind = |boxes: &[(Vec3, Vec3)]| Test::new(true, boxes).muffling(ears, source);
        assert_eq!(behind(&[]), 0.0);
        let crate_ = behind(&[(Vec3::new(5.0, 0.75, 0.0), Vec3::splat(1.5))]);
        let glass = behind(&[(Vec3::X * 4.0, Vec3::new(0.01, 60.0, 60.0))]);
        let wall = behind(&[(Vec3::X * 4.0, Vec3::new(0.2, 60.0, 60.0))]);
        assert!((0.1..0.5).contains(&crate_), "{crate_}");
        assert!((0.3..0.6).contains(&glass), "{glass}");
        assert!(wall > 0.8, "{wall}");
    }

    #[test]
    fn sound_gets_through_a_door() {
        let source = Vec3::new(6.0, 0.0, 1.0);
        let closed = walls(Vec3::new(6.0, 3.0, 7.0));
        // Leaves a gap in the wall at +X, but not where the source is.
        let mut open = closed.clone();
        open[0] = (Vec3::new(3.1, 0.0, 1.6), Vec3::new(0.2, 3.4, 4.2));
        let closed = Test::new(false, &closed).muffling(Vec3::ZERO, source);
        let open = Test::new(false, &open).muffling(Vec3::ZERO, source);
        assert!(closed > 0.9, "{closed}");
        assert!(open < closed - 0.1, "{open} and {closed}");
    }

    #[test]
    fn things_do_not_muffle_their_own_sound() {
        let mut test = Test::new(true, &[]);
        let ball = Transform::from_translation(Vec3::new(5.0, 1.0, 0.0));
        let _: Entity = test.world.spawn((ball, Collider::sphere(0.3)));
        // Something that has just hit the ground, slightly inside of it.
        test.physics.step(&mut test.world, 1.0 / 60.0);
        assert_eq!(test.muffling(Vec3::Y * 1.7, ball.translation), 0.0);
        let impact = Vec3::new(30.0, -0.01, 0.0);
        assert_eq!(test.muffling(Vec3::Y * 1.7, impact), 0.0);
        test.acoustics.muffling = false;
        assert_eq!(test.muffling(Vec3::Y * 1.7, Vec3::Y * -5.0), 0.0);
    }
}
