use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    time::{Duration, Instant},
};

use glam::{Quat, Vec3};

use crate::{
    Frame, Group, Music, Place, Room, Sound,
    device::Device,
    mixer::{Command, Mixer, SPEED_OF_SOUND, Source, Track},
    spatial::Listener,
    stream::Stream,
};

/// Time between attempts to get back a lost sound device.
const RETRY: Duration = Duration::from_secs(5);
/// Seconds in which a stopped sound fades out.
const STOP: f32 = 0.03;

/// Refers to something that plays or played.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Voice(u64);

/// How to play a sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playback {
    /// Multiplies the samples: 1 is as recorded, and 0.5 clearly quieter.
    pub volume: f32,
    /// 2 is twice as fast and an octave higher.
    pub speed: f32,
    /// Repeat until stopped.
    pub looping: bool,
    pub group: Group,
    /// `None` plays the sound as recorded, without a direction.
    pub place: Option<Place>,
    /// How strongly the surroundings answer, with the [echoes and the
    /// reverberation](Room) that the listener hears: 1 is usual, and 0 not at all. Without
    /// a place, the sound is taken for one that the listener makes. Only for
    /// [`Group::Effects`].
    pub echo: f32,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            volume: 1.0,
            speed: 1.0,
            looping: false,
            group: Group::default(),
            place: None,
            echo: 1.0,
        }
    }
}

enum Output {
    Device(Device),
    /// Without a device, sounds still take their time, but nobody hears them.
    Silent {
        mixer: Box<Mixer>,
        retry_at: Option<Instant>,
    },
}

/// Plays sounds and music.
///
/// Everything takes effect with the next [`update`](Self::update).
pub struct Audio {
    output: Output,
    commands: SyncSender<Command>,
    /// Commands that did not fit into the channel.
    waiting: VecDeque<Command>,
    finished: Receiver<Track>,
    playing: HashSet<u64>,
    /// Of those that play somewhere in the world.
    places: BTreeMap<u64, Place>,
    next_id: u64,
    music: Option<u64>,
    listener: Listener,
    room: Room,
    speed_of_sound: f32,
    master_volume: f32,
    volumes: [f32; Group::COUNT],
    paused: [bool; Group::COUNT],
    updated_at: Instant,
}

const GROUPS: [Group; Group::COUNT] = [Group::Effects, Group::Music, Group::Interface];

impl Default for Audio {
    fn default() -> Self {
        Self::new()
    }
}

impl Audio {
    /// Opens the default sound device. Without one, everything still works but is
    /// silent.
    pub fn new() -> Self {
        let mut audio = Self::silent();
        audio.open(false);
        audio
    }

    /// Does not use a sound device, for example on a server.
    pub fn silent() -> Self {
        let (commands, finished, mixer) = channels();
        Self {
            output: Output::Silent {
                mixer,
                retry_at: None,
            },
            commands,
            waiting: VecDeque::new(),
            finished,
            playing: HashSet::new(),
            places: BTreeMap::new(),
            next_id: 0,
            music: None,
            listener: Listener::default(),
            room: Room::NONE,
            speed_of_sound: SPEED_OF_SOUND,
            master_volume: 1.0,
            volumes: [1.0; Group::COUNT],
            paused: [false; Group::COUNT],
            updated_at: Instant::now(),
        }
    }

    /// Plays a sound without a direction.
    pub fn play(&mut self, sound: &Sound) -> Voice {
        self.play_with(sound, Playback::default())
    }

    /// Plays a sound of the world.
    pub fn play_at(&mut self, sound: &Sound, position: Vec3) -> Voice {
        let place = Some(Place::new(position));
        self.play_with(
            sound,
            Playback {
                place,
                ..Default::default()
            },
        )
    }

    /// If too many sounds play already, the quietest one ends.
    pub fn play_with(&mut self, sound: &Sound, playback: Playback) -> Voice {
        let id = self.new_id();
        let source = Source::Sound(sound.data());
        let Playback {
            volume,
            speed,
            looping,
            group,
            place,
            echo,
        } = playback;
        let place = place.filter(|place| place.position.is_finite());
        if let Some(place) = place {
            self.places.insert(id, place);
        }
        let echo = if group == Group::Effects { echo } else { 0.0 };
        let track = Track::new(id, source, group, looping, speed)
            .with_place(place)
            .with_volume(valid(volume), 0.0)
            .with_echo(valid(echo));
        self.send(Command::Play(track));
        Voice(id)
    }

    /// Plays music over and over, starting at the beginning. Within a number of
    /// seconds, it takes over from the music that played before.
    pub fn play_music(&mut self, music: &Music, fade: f32) -> Voice {
        self.stop_music(fade);
        let id = self.new_id();
        let source = Source::Music(Stream::start(music));
        let track = Track::new(id, source, Group::Music, true, 1.0);
        self.send(Command::Play(track.with_volume(1.0, valid(fade))));
        self.music = Some(id);
        Voice(id)
    }

    /// Fades out the music within a number of seconds.
    pub fn stop_music(&mut self, fade: f32) {
        if let Some(id) = self.music.take() {
            self.send(Command::Stop(id, valid(fade)));
        }
    }

    /// Whether it has not ended yet. A paused sound still counts as playing.
    pub fn is_playing(&self, voice: Voice) -> bool {
        self.playing.contains(&voice.0)
    }

    /// The number of sounds that have not ended yet, including music.
    pub fn playing(&self) -> usize {
        self.playing.len()
    }

    pub fn stop(&mut self, voice: Voice) {
        self.send(Command::Stop(voice.0, STOP));
    }

    /// Moves a sound that was started with a place.
    pub fn set_position(&mut self, voice: Voice, position: Vec3) {
        if let Some(place) = self.places.get_mut(&voice.0)
            && position.is_finite()
        {
            place.position = position;
            self.send(Command::Position(voice.0, position));
        }
    }

    /// The places of all sounds that have one and have not ended yet, in the order in which
    /// they were started.
    pub fn places(&self) -> impl Iterator<Item = (Voice, Place)> {
        self.places.iter().map(|(id, place)| (Voice(*id), *place))
    }

    /// Dampens a sound because something is in its way: 0 is nothing, and 1 a thick wall.
    /// The engine does this for sounds with a place.
    pub fn set_muffling(&mut self, voice: Voice, muffling: f32) {
        self.send(Command::Muffling(voice.0, valid(muffling).min(1.0)));
    }

    pub fn set_volume(&mut self, voice: Voice, volume: f32) {
        self.send(Command::Volume(voice.0, valid(volume)));
    }

    pub fn set_speed(&mut self, voice: Voice, speed: f32) {
        self.send(Command::Speed(voice.0, speed));
    }

    /// Where the player's ears are. The engine sets this to the camera.
    pub fn set_listener(&mut self, position: Vec3, rotation: Quat) {
        let listener = Listener { position, rotation };
        if listener != self.listener && position.is_finite() && rotation.is_finite() {
            self.listener = listener;
            self.send(Command::Listener(listener));
        }
    }

    /// Where the player's ears are.
    pub fn listener(&self) -> Vec3 {
        self.listener.position
    }

    pub fn room(&self) -> Room {
        self.room
    }

    /// Changes what the surroundings of the listener are like. The engine does this.
    pub fn set_room(&mut self, room: Room) {
        let room = room.valid();
        if room != self.room {
            self.room = room;
            self.send(Command::Room(room));
        }
    }

    pub fn speed_of_sound(&self) -> f32 {
        self.speed_of_sound
    }

    /// In m/s. It is 343 in air and 1480 in water. A lower one exaggerates how sounds
    /// change when something passes by. With [`f32::INFINITY`], everything is heard at once
    /// and unchanged, and there are no echoes.
    pub fn set_speed_of_sound(&mut self, speed: f32) {
        // The slowest one still allows sounds from the edge of their usual range.
        let speed = if speed.is_nan() {
            SPEED_OF_SOUND
        } else {
            speed.max(50.0)
        };
        if speed != self.speed_of_sound {
            self.speed_of_sound = speed;
            self.send(Command::SpeedOfSound(speed));
        }
    }

    pub fn master_volume(&self) -> f32 {
        self.master_volume
    }

    /// Changes the volume of everything.
    ///
    /// Hearing is not linear, so for a slider with even steps, use the square of
    /// its value.
    pub fn set_master_volume(&mut self, volume: f32) {
        self.master_volume = valid(volume);
        self.send(Command::MasterVolume(self.master_volume));
    }

    pub fn group_volume(&self, group: Group) -> f32 {
        self.volumes[group as usize]
    }

    /// See also [`set_master_volume`](Self::set_master_volume).
    pub fn set_group_volume(&mut self, group: Group, volume: f32) {
        self.volumes[group as usize] = valid(volume);
        self.send(Command::GroupVolume(group, valid(volume)));
    }

    /// Holds all sounds of a group, to continue them later. Those started meanwhile
    /// wait as well.
    pub fn set_group_paused(&mut self, group: Group, paused: bool) {
        if std::mem::replace(&mut self.paused[group as usize], paused) != paused {
            self.send(Command::GroupPaused(group, paused));
        }
    }

    /// Must be called regularly, at least once per frame. The engine does this.
    pub fn update(&mut self) {
        let now = Instant::now();
        let elapsed = now - self.updated_at;
        self.updated_at = now;
        self.advance(elapsed.as_secs_f32().min(1.0));

        match &self.output {
            Output::Device(device) if device.failed() => self.lose_device(now),
            Output::Silent {
                retry_at: Some(time),
                ..
            } if *time <= now => self.open(true),
            _ => {}
        }
    }

    fn advance(&mut self, seconds: f32) {
        self.send_waiting();
        if let Output::Silent { mixer, .. } = &mut self.output {
            let mut frames = (seconds * mixer.rate()).round() as usize;
            let mut unheard: [Frame; 512] = [[0.0; 2]; 512];
            while frames > 0 {
                let count = frames.min(unheard.len());
                mixer.fill(&mut unheard[..count]);
                frames -= count;
            }
        }
        while let Ok(track) = self.finished.try_recv() {
            self.playing.remove(&track.id);
            self.places.remove(&track.id);
        }
    }

    fn open(&mut self, retry: bool) {
        let (commands, finished, spare) = channels();
        let silent = Output::Silent {
            mixer: spare,
            retry_at: None,
        };
        let Output::Silent { mixer, .. } = std::mem::replace(&mut self.output, silent) else {
            return;
        };
        match Device::open(mixer) {
            Ok(device) => self.output = Output::Device(device),
            Err((mixer, error)) => {
                if retry {
                    log::debug!("still no sound: {error}");
                } else {
                    log::warn!("there will be no sound: {error}");
                }
                let retry_at = retry.then(|| Instant::now() + RETRY);
                match mixer {
                    Some(mixer) => self.output = Output::Silent { mixer, retry_at },
                    None => self.start_over(commands, finished, retry_at),
                }
            }
        }
    }

    fn lose_device(&mut self, now: Instant) {
        let (commands, finished, spare) = channels();
        let silent = Output::Silent {
            mixer: spare,
            retry_at: Some(now),
        };
        let Output::Device(device) = std::mem::replace(&mut self.output, silent) else {
            return;
        };
        match device.close() {
            // Whatever is playing goes on, on the next device.
            Some(mixer) => {
                self.output = Output::Silent {
                    mixer,
                    retry_at: Some(now),
                };
            }
            None => self.start_over(commands, finished, Some(now)),
        }
    }

    /// Uses the new mixer that is in place already, because the old one was lost.
    fn start_over(
        &mut self,
        commands: SyncSender<Command>,
        finished: Receiver<Track>,
        next_try: Option<Instant>,
    ) {
        if let Output::Silent { retry_at, .. } = &mut self.output {
            *retry_at = next_try;
        }
        self.commands = commands;
        self.finished = finished;
        self.waiting.clear();
        self.playing.clear();
        self.places.clear();
        self.music = None;
        self.send(Command::MasterVolume(self.master_volume));
        self.send(Command::Listener(self.listener));
        self.send(Command::Room(self.room));
        self.send(Command::SpeedOfSound(self.speed_of_sound));
        for group in GROUPS {
            let i = group as usize;
            self.send(Command::GroupVolume(group, self.volumes[i]));
            self.send(Command::GroupPaused(group, self.paused[i]));
        }
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.playing.insert(self.next_id);
        self.next_id
    }

    fn send(&mut self, command: Command) {
        self.waiting.push_back(command);
    }

    /// Sends as much as possible without waiting for the mixer.
    fn send_waiting(&mut self) {
        while let Some(command) = self.waiting.pop_front() {
            if let Err(TrySendError::Full(command) | TrySendError::Disconnected(command)) =
                self.commands.try_send(command)
            {
                self.waiting.push_front(command);
                break;
            }
        }
    }
}

/// A new mixer and the channels to talk to it.
fn channels() -> (SyncSender<Command>, Receiver<Track>, Box<Mixer>) {
    let (send_command, commands) = sync_channel(1024);
    let (send_finished, finished) = sync_channel(256);
    let mixer = Box::new(Mixer::new(commands, send_finished));
    (send_command, finished, mixer)
}

/// Turns nonsense into silence.
fn valid(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.max(0.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beep(seconds: f32) -> Sound {
        Sound::from_frames(vec![[0.5; 2]; (seconds * 1000.0) as usize], 1000)
    }

    #[test]
    fn sounds_end_by_themselves_or_when_stopped() {
        let mut audio = Audio::silent();
        let short = audio.play(&beep(0.5));
        let long = audio.play(&beep(9.0));
        let looping = audio.play_with(
            &beep(0.1),
            Playback {
                looping: true,
                ..Default::default()
            },
        );
        audio.advance(0.4);
        assert_eq!(audio.playing(), 3);
        audio.advance(0.2);
        assert!(!audio.is_playing(short));
        assert!(audio.is_playing(long) && audio.is_playing(looping));
        audio.stop(long);
        audio.stop(looping);
        audio.advance(0.1);
        assert_eq!(audio.playing(), 0);
    }

    #[test]
    fn pausing_holds_only_its_group() {
        let mut audio = Audio::silent();
        audio.set_group_paused(Group::Effects, true);
        audio.advance(0.1);
        let effect = audio.play(&beep(0.5));
        let click = audio.play_with(
            &beep(0.5),
            Playback {
                group: Group::Interface,
                ..Default::default()
            },
        );
        audio.advance(1.0);
        assert!(audio.is_playing(effect) && !audio.is_playing(click));
        audio.set_group_paused(Group::Effects, false);
        audio.advance(1.0);
        assert!(!audio.is_playing(effect));
    }

    #[test]
    fn a_flood_of_sounds_is_no_problem() {
        let mut audio = Audio::silent();
        // More than there is place for, in every channel.
        let sound = beep(0.2);
        let voices: Vec<_> = (0..3000).map(|_| audio.play(&sound)).collect();
        for _ in 0..20 {
            audio.advance(0.1);
        }
        assert!(voices.iter().all(|voice| !audio.is_playing(*voice)));
    }
}
