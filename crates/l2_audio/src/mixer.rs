//! Adds up everything that plays. This runs on the thread of the sound device, so
//! nothing in here may wait, allocate memory or free it.

use std::sync::{
    Arc,
    mpsc::{Receiver, SyncSender, TrySendError},
};

use glam::Vec3;

use crate::{
    Frame, Place,
    fade::Fade,
    reverb::{Reverb, Room},
    sound::SoundData,
    spatial::{Ear, Listener, ears, in_range, muffled_gain, muffled_range, sharpness},
    stream::{Next, Stream},
    travel::{Follower, Path},
};

/// When more sounds play at once, the quietest ones make place for new ones.
const MAX_TRACKS: usize = 64;
/// Volumes and places are updated after this many frames, and blended in between.
const BLOCK: usize = 128;
/// Seconds after which a change of place is mostly complete.
const SMOOTHING: f32 = 0.02;
/// Seconds in which something gets in the way of a sound.
const MUFFLING: f32 = 0.12;
/// In m/s, in air.
pub(crate) const SPEED_OF_SOUND: f32 = 343.0;
/// How much later a sound may arrive with each second that passes. Beyond this, it would
/// be more than five times as high, or almost stand still. It then skips a part instead.
const DELAY_CHANGES: std::ops::Range<f32> = -4.0..0.95;
/// Sources are not louder than this for the reverberation, however large they are.
const LARGEST: f32 = 4.0;

/// Sounds whose volume can be changed together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Group {
    /// Sounds of the world. The engine pauses them together with the game.
    #[default]
    Effects,
    Music,
    /// Sounds of menus.
    Interface,
}

impl Group {
    pub(crate) const COUNT: usize = 3;
}

/// Sent from the game to the mixer.
pub(crate) enum Command {
    Play(Track),
    Position(u64, Vec3),
    Volume(u64, f32),
    Speed(u64, f32),
    /// What is in the way, from 0 to 1.
    Muffling(u64, f32),
    /// Fades out over a number of seconds.
    Stop(u64, f32),
    Listener(Listener),
    Room(Room),
    SpeedOfSound(f32),
    MasterVolume(f32),
    GroupVolume(Group, f32),
    GroupPaused(Group, bool),
}

pub(crate) enum Source {
    Sound(Arc<SoundData>),
    Music(Stream),
}

/// Something that plays.
pub(crate) struct Track {
    pub id: u64,
    source: Source,
    group: Group,
    looping: bool,
    speed: f32,
    /// Follows the speed. `None` before the first block, like the others.
    current_speed: Option<f32>,
    volume: Fade,
    place: Option<Place>,
    /// Allocated by the game, like the sound. Only for sounds with a place.
    path: Option<Box<Path>>,
    /// Seconds since that was made what is heard now.
    delay: Option<f32>,
    muffling: Fade,
    /// How strongly the surroundings answer.
    echo: f32,
    /// The latest output of the filter for them.
    echo_filtered: f32,
    /// `None` before the first block.
    ears: Option<[Ear; 2]>,
    /// The latest output of the filter for each ear.
    filtered: Frame,
    /// In frames of the source. For music, the part between two frames.
    position: f64,
    /// The latest frames of music.
    window: [Frame; 4],
    /// Nothing was heard of it yet.
    starting: bool,
    stopping: bool,
    done: bool,
}

impl Track {
    pub fn new(id: u64, source: Source, group: Group, looping: bool, speed: f32) -> Self {
        Self {
            id,
            // The first frames of music still have to enter the window.
            position: match source {
                Source::Sound(_) => 0.0,
                Source::Music(_) => 3.0,
            },
            source,
            group,
            looping,
            speed: valid_speed(speed),
            current_speed: None,
            volume: Fade::new(1.0),
            place: None,
            path: None,
            delay: None,
            muffling: Fade::new(0.0),
            echo: 0.0,
            echo_filtered: 0.0,
            ears: None,
            filtered: [0.0; 2],
            window: [[0.0; 2]; 4],
            starting: true,
            stopping: false,
            done: false,
        }
    }

    pub fn with_volume(mut self, volume: f32, fade_in: f32) -> Self {
        self.volume = Fade::new(volume);
        if fade_in > 0.0 {
            self.volume = Fade::new(0.0);
            self.volume.to(volume, fade_in);
        }
        self
    }

    /// Without a place, it is played as recorded.
    pub fn with_place(mut self, place: Option<Place>) -> Self {
        self.place = place;
        self.path = place.map(|place| Box::new(Path::new(place.position)));
        self
    }

    pub fn with_echo(mut self, echo: f32) -> Self {
        self.echo = echo;
        self
    }

    /// How loud it is at the moment, for choosing the least important one.
    fn loudness(&self) -> f32 {
        let ears = self.ears.unwrap_or([Ear::PLAIN; 2]);
        self.volume.value * ears[0].gain.max(ears[1].gain)
    }
}

/// Keeps nonsense from the game out of the calculations.
fn valid_speed(speed: f32) -> f32 {
    if speed.is_finite() {
        speed.clamp(0.0, 16.0)
    } else {
        1.0
    }
}

struct GroupState {
    volume: Fade,
    /// 0 while paused.
    running: Fade,
}

pub(crate) struct Mixer {
    /// Frames per second of the output.
    rate: f32,
    commands: Receiver<Command>,
    /// Returns tracks to the game, which frees their memory.
    finished: SyncSender<Track>,
    tracks: Vec<Track>,
    /// Waits for a place, because the game has not taken back the finished ones yet.
    /// Later commands wait too, since they may be about this one.
    held: Option<Track>,
    listener: Listener,
    /// The position of the listener, without steps.
    ears: Follower,
    speed_of_sound: f32,
    reverb: Reverb,
    master: Fade,
    groups: [GroupState; Group::COUNT],
    limiter: Limiter,
}

impl Mixer {
    pub fn new(commands: Receiver<Command>, finished: SyncSender<Track>) -> Self {
        let rate = 48_000.0;
        Self {
            rate,
            commands,
            finished,
            tracks: Vec::with_capacity(MAX_TRACKS),
            held: None,
            listener: Listener::default(),
            ears: Follower::default(),
            speed_of_sound: SPEED_OF_SOUND,
            reverb: Reverb::new(rate),
            master: Fade::new(1.0),
            groups: [(); Group::COUNT].map(|()| GroupState {
                volume: Fade::new(1.0),
                running: Fade::new(1.0),
            }),
            limiter: Limiter { envelope: 0.0 },
        }
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }

    /// Unlike everything else in here, this allocates memory. It must be called before the
    /// mixer is given to the device.
    pub fn set_rate(&mut self, rate: f32) {
        if rate != self.rate {
            self.rate = rate;
            let room = self.reverb.room;
            self.reverb = Reverb::new(rate);
            self.reverb.room = room;
        }
    }

    /// Replaces the contents of `output` by the next frames.
    pub fn fill(&mut self, output: &mut [Frame]) {
        if let Some(track) = self.held.take() {
            self.add(track);
        }
        while self.held.is_none()
            && let Ok(command) = self.commands.try_recv()
        {
            self.run(command);
        }
        for block in output.chunks_mut(BLOCK) {
            block.fill([0.0; 2]);
            self.mix(block);
        }
        self.limiter.apply(output, self.rate);
        self.return_finished();
    }

    fn run(&mut self, command: Command) {
        let track = |tracks: &mut Vec<Track>, id, change: &dyn Fn(&mut Track)| {
            if let Some(track) = tracks.iter_mut().find(|track| track.id == id) {
                change(track);
            }
        };
        let tracks = &mut self.tracks;
        match command {
            Command::Play(new) => self.add(new),
            Command::Position(id, position) => track(tracks, id, &|track| {
                if let Some(path) = &mut track.path {
                    path.go_to(position);
                }
            }),
            Command::Volume(id, volume) => track(tracks, id, &|track| {
                if !track.stopping {
                    track.volume.to(volume, 0.0);
                }
            }),
            Command::Speed(id, speed) => {
                track(tracks, id, &|track| track.speed = valid_speed(speed));
            }
            Command::Stop(id, seconds) => track(tracks, id, &|track| {
                track.stopping = true;
                track.volume.to(0.0, seconds);
            }),
            Command::Muffling(id, muffling) => track(tracks, id, &|track| {
                if track.delay.is_some() {
                    track.muffling.to(muffling, MUFFLING);
                } else {
                    track.muffling = Fade::new(muffling);
                }
            }),
            Command::Listener(listener) => {
                self.listener = listener;
                self.ears.go_to(listener.position);
            }
            Command::Room(room) => self.reverb.room = room,
            Command::SpeedOfSound(speed) => self.speed_of_sound = speed,
            Command::MasterVolume(volume) => self.master.to(volume, 0.0),
            Command::GroupVolume(group, volume) => {
                self.groups[group as usize].volume.to(volume, 0.0);
            }
            Command::GroupPaused(group, paused) => {
                let running = if paused { 0.0 } else { 1.0 };
                self.groups[group as usize].running.to(running, 0.0);
            }
        }
    }

    fn add(&mut self, track: Track) {
        if self.tracks.len() >= MAX_TRACKS {
            // End the quietest sound right away.
            let sounds = self.tracks.iter_mut();
            let quietest = sounds
                .filter(|track| track.group != Group::Music)
                .min_by(|a, b| a.loudness().total_cmp(&b.loudness()));
            if let Some(quietest) = quietest {
                quietest.done = true;
            }
            self.return_finished();
        }
        if self.tracks.len() < MAX_TRACKS {
            self.tracks.push(track);
        } else {
            self.held = Some(track);
        }
    }

    fn return_finished(&mut self) {
        let mut i = 0;
        while i < self.tracks.len() {
            if self.tracks[i].done {
                let track = self.tracks.swap_remove(i);
                if let Err(TrySendError::Full(track)) = self.finished.try_send(track) {
                    // Try again next time.
                    self.tracks.push(track);
                    return;
                }
            } else {
                i += 1;
            }
        }
    }

    fn mix(&mut self, block: &mut [Frame]) {
        let seconds = block.len() as f32 / self.rate;
        let master = (self.master.value, self.master.advance(seconds));
        let groups = self.groups.each_mut().map(|group| {
            let paused = group.running.is_silent();
            let before = group.volume.value * group.running.value;
            let after = group.volume.advance(seconds) * group.running.advance(seconds);
            (paused, before * master.0, after * master.1)
        });
        let follow = 1.0 - (-seconds / SMOOTHING).exp();
        self.ears.advance(seconds);
        let listener = Listener {
            position: self.ears.position,
            ..self.listener
        };
        let mut echoing = [0.0; BLOCK];
        let echoing = &mut echoing[..block.len()];
        for track in &mut self.tracks {
            let (paused, before, after) = groups[track.group as usize];
            if paused || track.done {
                continue;
            }
            let muffling = track.muffling.advance(seconds);
            let mut wanted = [Ear::PLAIN; 2];
            let mut echo = track.echo * muffled_gain(muffling);
            let mut delay = 0.0;
            if let (Some(place), Some(path)) = (&mut track.place, &mut track.path) {
                path.advance(seconds);
                let guess = track.delay.unwrap_or(0.0);
                let heard = path.heard(listener.position, self.speed_of_sound, guess);
                (delay, place.position) = heard;
                wanted = ears(&listener, place, muffling, self.rate);
                let distance = place.position.distance(listener.position);
                echo *= place.radius.clamp(0.0, LARGEST) * in_range(distance, place);
            }
            let old = track.ears.unwrap_or(wanted);
            let new = [0, 1].map(|ear| old[ear].lerp(wanted[ear], follow));
            track.ears = Some(new);
            let delay = (track.delay.replace(delay).unwrap_or(delay), delay);
            let speed = track.current_speed.unwrap_or(track.speed);
            let speed = (speed, speed + (track.speed - speed) * follow);
            track.current_speed = Some(speed.1);

            let start = track.volume.value * before;
            let end = track.volume.advance(seconds) * after;
            // The volume of everything is applied to the reverberation later.
            let without = |gain: f32, master: f32| gain / master.max(f32::MIN_POSITIVE);
            let settings = Settings {
                gains: [0, 1].map(|ear| (old[ear].gain * start, new[ear].gain * end)),
                delays: [0, 1].map(|ear| (old[ear].delay, new[ear].delay)),
                sharpness: new.map(|ear| ear.sharpness),
                speed,
                delay,
                echo: (
                    without(start, master.0) * echo,
                    without(end, master.1) * echo,
                ),
                echo_sharpness: sharpness(muffled_range(muffling), self.rate),
                rate: self.rate,
            };
            track.add_to(block, echoing, &settings);
            if track.stopping && track.volume.is_silent() {
                track.done = true;
            }
        }
        let rotation = self.listener.rotation;
        self.reverb
            .add_to(block, echoing, rotation, self.speed_of_sound, master);
    }
}

/// How to play one block for each ear. Pairs are the values at its start and end.
struct Settings {
    gains: [(f32, f32); 2],
    /// How much later than the closer ear.
    delays: [(f32, f32); 2],
    sharpness: [f32; 2],
    speed: (f32, f32),
    /// How long the sound is on its way.
    delay: (f32, f32),
    /// How much of it the surroundings get.
    echo: (f32, f32),
    echo_sharpness: f32,
    rate: f32,
}

impl Track {
    /// Adds the next part to the output, and to what the surroundings answer to.
    fn add_to(&mut self, block: &mut [Frame], echoing: &mut [f32], settings: &Settings) {
        let source_rate = match &self.source {
            Source::Sound(sound) => sound.rate,
            Source::Music(stream) => stream.rate,
        };
        // Frames of the source for each frame of the output, at the usual speed.
        let ratio = f64::from(source_rate) / f64::from(settings.rate);
        let count = block.len() as f32;
        let (delay_before, delay) = settings.delay;
        if self.starting {
            // It is still on its way.
            self.position -= f64::from(delay * settings.rate * settings.speed.0) * ratio;
            self.starting = false;
        }
        // A sound that is delayed more and more is stretched.
        let mut stretch = (delay - delay_before) * settings.rate / count;
        // Frames of the source to skip, so quickly that it is not heard.
        let mut skip = 0.0;
        if !DELAY_CHANGES.contains(&stretch) {
            skip = -f64::from((delay - delay_before) * settings.rate * settings.speed.1) * ratio;
            stretch = 0.0;
        }
        // The closer ear has no further delay.
        let closer = usize::from(settings.delays[1].1 < settings.delays[0].1);
        let echoes = settings.echo != (0.0, 0.0);
        for (i, output) in block.iter_mut().enumerate() {
            let t = (i + 1) as f32 / count;
            let blend = |(start, end): (f32, f32)| start + (end - start) * t;
            let speed = ratio * f64::from(blend(settings.speed));
            let step = speed * f64::from(1.0 - stretch);
            let samples = match &mut self.source {
                Source::Sound(sound) => {
                    let sample = |ear: usize| {
                        let delay = blend(settings.delays[ear]) * settings.rate;
                        let position = self.position - f64::from(delay) * speed;
                        let mut frame = sound.at(position, self.looping);
                        if skip != 0.0 {
                            let other = sound.at(position + skip, self.looping);
                            frame = [0, 1].map(|side| blend((frame[side], other[side])));
                        }
                        match self.place {
                            // A place has no left and right of its own.
                            Some(_) => (frame[0] + frame[1]) / 2.0,
                            None => frame[ear],
                        }
                    };
                    let samples = [sample(0), sample(1)];
                    self.position += step;
                    samples
                }
                Source::Music(stream) => {
                    while self.position >= 1.0 {
                        match stream.next() {
                            Next::Frame(frame) => {
                                self.window.rotate_left(1);
                                self.window[3] = frame;
                                self.position -= 1.0;
                            }
                            Next::Late => return,
                            Next::End => {
                                self.done = true;
                                return;
                            }
                        }
                    }
                    let frame = interpolate(&self.window, self.position as f32);
                    self.position += step;
                    frame
                }
            };
            for ear in 0..2 {
                let filtered = &mut self.filtered[ear];
                let sharpness = settings.sharpness[ear];
                // Written so that nothing changes at a sharpness of 1.
                *filtered = samples[ear] * sharpness + *filtered * (1.0 - sharpness);
                output[ear] += *filtered * blend(settings.gains[ear]);
            }
            if echoes {
                let sample = match self.place {
                    Some(_) => samples[closer],
                    None => (samples[0] + samples[1]) / 2.0,
                };
                self.echo_filtered += (sample - self.echo_filtered) * settings.echo_sharpness;
                echoing[i] += self.echo_filtered * blend(settings.echo);
            }
        }
        self.position += skip;
        if let Source::Sound(sound) = &self.source {
            let length = sound.frames.len() as f64;
            if self.looping && length > 0.0 {
                // The other ear still needs what came before.
                if self.position > 2.0 * length {
                    self.position = length + self.position % length;
                }
            } else {
                let delay = settings.delays[0].1.max(settings.delays[1].1) * settings.rate;
                let speed = ratio * f64::from(settings.speed.1);
                self.done |= self.position - f64::from(delay) * speed > length;
            }
        }
    }
}

impl SoundData {
    /// The sound between two frames. Silent before the start and after the end.
    fn at(&self, position: f64, looping: bool) -> Frame {
        let start = position.floor();
        let first = start as i64 - 1;
        let length = self.frames.len() as i64;
        if first + 3 < 0 || length == 0 {
            return [0.0; 2];
        }
        let frame = |i: i64| {
            let i = if looping && i >= length {
                i % length
            } else {
                i
            };
            let frame = usize::try_from(i).ok().and_then(|i| self.frames.get(i));
            frame.copied().unwrap_or([0.0; 2])
        };
        let window = [
            frame(first),
            frame(first + 1),
            frame(first + 2),
            frame(first + 3),
        ];
        interpolate(&window, (position - start) as f32)
    }
}

/// A smooth curve through four frames, between the second and the third.
fn interpolate(window: &[Frame; 4], t: f32) -> Frame {
    if t == 0.0 {
        return window[1];
    }
    [0, 1].map(|channel| {
        let [a, b, c, d] = window.map(|frame| frame[channel]);
        let slope = (c - a) / 2.0;
        let square = a - 2.5 * b + 2.0 * c - d / 2.0;
        let cube = (d - a) / 2.0 + 1.5 * (b - c);
        ((cube * t + square) * t + slope) * t + b
    })
}

/// Turns everything down for a moment when many sounds together are too loud for
/// the device, which would otherwise cut them off with an ugly noise.
struct Limiter {
    /// The recent peak.
    envelope: f32,
}

impl Limiter {
    fn apply(&mut self, output: &mut [Frame], rate: f32) {
        // Recovers to a third within 0.2 seconds.
        let decay = (-1.0 / (0.2 * rate)).exp();
        for frame in output {
            let peak = frame[0].abs().max(frame[1].abs());
            // Also gets rid of values that are not numbers.
            let peak = if peak.is_finite() { peak } else { 0.0 };
            self.envelope = peak.max(self.envelope * decay);
            let gain = 1.0 / self.envelope.max(1.0);
            *frame = frame.map(|sample| {
                if sample.is_finite() {
                    sample * gain
                } else {
                    0.0
                }
            });
        }
    }
}

#[cfg(test)]
mod tests;
