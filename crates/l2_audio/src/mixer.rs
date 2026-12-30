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
    sound::SoundData,
    spatial::{Ear, Listener, ears},
    stream::{Next, Stream},
};

/// When more sounds play at once, the quietest ones make place for new ones.
const MAX_TRACKS: usize = 64;
/// Volumes and places are updated after this many frames, and blended in between.
const BLOCK: usize = 128;
/// Seconds after which a change of place is mostly complete.
const SMOOTHING: f32 = 0.02;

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
    /// Fades out over a number of seconds.
    Stop(u64, f32),
    Listener(Listener),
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
    volume: Fade,
    place: Option<Place>,
    /// `None` before the first block.
    ears: Option<[Ear; 2]>,
    /// The latest output of the filter for each ear.
    filtered: Frame,
    /// In frames of the source. For music, the part between two frames.
    position: f64,
    /// The latest frames of music.
    window: [Frame; 4],
    stopping: bool,
    done: bool,
}

impl Track {
    pub fn new(
        id: u64,
        source: Source,
        group: Group,
        looping: bool,
        speed: f32,
        place: Option<Place>,
    ) -> Self {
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
            volume: Fade::new(1.0),
            place,
            ears: None,
            filtered: [0.0; 2],
            window: [[0.0; 2]; 4],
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
    pub rate: f32,
    commands: Receiver<Command>,
    /// Returns tracks to the game, which frees their memory.
    finished: SyncSender<Track>,
    tracks: Vec<Track>,
    /// Waits for a place, because the game has not taken back the finished ones yet.
    /// Later commands wait too, since they may be about this one.
    held: Option<Track>,
    listener: Listener,
    master: Fade,
    groups: [GroupState; Group::COUNT],
    limiter: Limiter,
}

impl Mixer {
    pub fn new(commands: Receiver<Command>, finished: SyncSender<Track>) -> Self {
        Self {
            rate: 48_000.0,
            commands,
            finished,
            tracks: Vec::with_capacity(MAX_TRACKS),
            held: None,
            listener: Listener::default(),
            master: Fade::new(1.0),
            groups: [(); Group::COUNT].map(|()| GroupState {
                volume: Fade::new(1.0),
                running: Fade::new(1.0),
            }),
            limiter: Limiter { envelope: 0.0 },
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
                if let Some(place) = &mut track.place {
                    place.position = position;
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
            Command::Listener(listener) => self.listener = listener,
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
        for track in &mut self.tracks {
            let (paused, before, after) = groups[track.group as usize];
            if paused || track.done {
                continue;
            }
            let wanted = match &track.place {
                Some(place) => ears(&self.listener, place, self.rate),
                None => [Ear::PLAIN; 2],
            };
            let old = track.ears.unwrap_or(wanted);
            let new = [0, 1].map(|ear| old[ear].lerp(wanted[ear], follow));
            track.ears = Some(new);

            let start = track.volume.value * before;
            let end = track.volume.advance(seconds) * after;
            let gains = [0, 1].map(|ear| (old[ear].gain * start, new[ear].gain * end));
            let settings = Settings {
                gains,
                delays: [0, 1].map(|ear| (old[ear].delay, new[ear].delay)),
                sharpness: new.map(|ear| ear.sharpness),
                rate: self.rate,
            };
            track.add_to(block, &settings);
            if track.stopping && track.volume.is_silent() {
                track.done = true;
            }
        }
    }
}

/// How to play one block for each ear. Pairs are the values at its start and end.
struct Settings {
    gains: [(f32, f32); 2],
    delays: [(f32, f32); 2],
    sharpness: [f32; 2],
    rate: f32,
}

impl Track {
    fn add_to(&mut self, block: &mut [Frame], settings: &Settings) {
        let source_rate = match &self.source {
            Source::Sound(sound) => sound.rate,
            Source::Music(stream) => stream.rate,
        };
        // Frames of the source for each frame of the output.
        let step = f64::from(source_rate) / f64::from(settings.rate) * f64::from(self.speed);
        let count = block.len() as f32;
        for (i, output) in block.iter_mut().enumerate() {
            let t = (i + 1) as f32 / count;
            let blend = |(start, end): (f32, f32)| start + (end - start) * t;
            let samples = match &mut self.source {
                Source::Sound(sound) => {
                    let sample = |ear: usize| {
                        let delay = blend(settings.delays[ear]) * settings.rate;
                        let position = self.position - f64::from(delay) * step;
                        let frame = sound.at(position, self.looping);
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
        }
        if let Source::Sound(sound) = &self.source {
            let length = sound.frames.len() as f64;
            if self.looping && length > 0.0 {
                // Delayed sounds still need what came before.
                if self.position > 2.0 * length {
                    self.position = length + self.position % length;
                }
            } else {
                let delay = settings.delays[0].1.max(settings.delays[1].1) * settings.rate;
                self.done |= self.position - f64::from(delay) * step > length;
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
