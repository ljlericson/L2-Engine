//! Keeps sounds at the entities they belong to.

use std::collections::HashMap;

use glam::Vec3;
use l2_audio::{Audio, Group, Place, Playback, Sound, Voice};
use l2_ecs::{Component, Entity, World};

use crate::{
    Transform,
    hierarchy::{Parent, world_transform},
};

/// Plays a sound that moves along with the entity's [`Transform`], for as long as
/// the entity has this component. Use [`Audio::play_at`] for short sounds instead.
///
/// The volume and speed can be changed at any time. Another sound starts from the
/// beginning.
#[derive(Clone, Debug)]
pub struct SoundSource {
    pub sound: Sound,
    pub volume: f32,
    pub speed: f32,
    /// Repeat the sound, rather than playing it once.
    pub looping: bool,
    /// See [`Place::radius`].
    pub radius: f32,
    /// See [`Place::range`].
    pub range: f32,
}

impl Component for SoundSource {}

impl SoundSource {
    /// Repeats a sound at its usual volume.
    pub fn new(sound: Sound) -> Self {
        let Place { radius, range, .. } = Place::new(Vec3::ZERO);
        Self {
            sound,
            volume: 1.0,
            speed: 1.0,
            looping: true,
            radius,
            range,
        }
    }
}

/// The sounds of all [`SoundSource`]s.
#[derive(Default)]
pub(crate) struct SoundSources {
    playing: HashMap<Entity, Playing>,
    updates: u64,
}

struct Playing {
    voice: Voice,
    /// The [`Sound::revision`] it was started with.
    revision: u64,
    /// What the voice is set to.
    source: SoundSource,
    position: Vec3,
    /// The latest update in which the entity had the component.
    seen: u64,
}

impl SoundSources {
    /// Starts, changes and stops sounds to match the entities.
    pub fn update(&mut self, world: &World, audio: &mut Audio) {
        self.updates += 1;
        let mut query = world.query::<(Entity, &SoundSource, &Transform, Option<&Parent>)>();
        for (entity, source, transform, parent) in query.iter() {
            let place = match parent {
                Some(_) => world_transform(world, entity),
                None => Some(*transform),
            };
            let Some(Transform {
                translation: position,
                ..
            }) = place
            else {
                continue;
            };
            let known = self.playing.get_mut(&entity);
            if let Some(playing) = known
                && playing.source.sound.same_as(&source.sound)
                && playing.revision == source.sound.revision()
            {
                playing.seen = self.updates;
                playing.follow(source, position, audio);
                continue;
            }
            let playing = Playing {
                voice: start(source, position, audio),
                revision: source.sound.revision(),
                source: source.clone(),
                position,
                seen: self.updates,
            };
            if let Some(old) = self.playing.insert(entity, playing) {
                audio.stop(old.voice);
            }
        }
        self.playing.retain(|_, playing| {
            let keep = playing.seen == self.updates;
            if !keep {
                audio.stop(playing.voice);
            }
            keep
        });
    }
}

fn start(source: &SoundSource, position: Vec3, audio: &mut Audio) -> Voice {
    let playback = Playback {
        volume: source.volume,
        speed: source.speed,
        looping: source.looping,
        group: Group::Effects,
        place: Some(Place {
            position,
            radius: source.radius,
            range: source.range,
        }),
        ..Default::default()
    };
    audio.play_with(&source.sound, playback)
}

impl Playing {
    /// Only sends what is different.
    fn follow(&mut self, source: &SoundSource, position: Vec3, audio: &mut Audio) {
        if self.position != position {
            self.position = position;
            audio.set_position(self.voice, position);
        }
        if self.source.volume != source.volume {
            self.source.volume = source.volume;
            audio.set_volume(self.voice, source.volume);
        }
        if self.source.speed != source.speed {
            self.source.speed = source.speed;
            audio.set_speed(self.voice, source.speed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound() -> Sound {
        Sound::from_frames(vec![[0.1; 2]; 1000], 1000)
    }

    #[test]
    fn sounds_live_as_long_as_their_component() {
        let mut world = World::new();
        let mut audio = Audio::silent();
        let mut sources = SoundSources::default();
        let entity = world.spawn((Transform::default(), SoundSource::new(sound())));
        // One without a place in the world is not heard.
        world.spawn((SoundSource::new(sound()),));

        sources.update(&world, &mut audio);
        let first = sources.playing[&entity].voice;
        sources.update(&world, &mut audio);
        assert_eq!(audio.playing(), 1);
        assert_eq!(sources.playing[&entity].voice, first);

        world.get_mut::<SoundSource>(entity).unwrap().sound = sound();
        sources.update(&world, &mut audio);
        let second = sources.playing[&entity].voice;
        assert_ne!(second, first);

        let current = world.get::<SoundSource>(entity).unwrap().sound.clone();
        current.replace(&sound());
        sources.update(&world, &mut audio);
        assert_ne!(sources.playing[&entity].voice, second);

        let car = world.spawn(Transform::from_translation(Vec3::X * 5.0));
        world.insert(entity, Parent(car)).unwrap();
        sources.update(&world, &mut audio);
        assert_eq!(sources.playing[&entity].position, Vec3::X * 5.0);

        world.despawn(entity).unwrap();
        sources.update(&world, &mut audio);
        assert!(sources.playing.is_empty());
    }
}
