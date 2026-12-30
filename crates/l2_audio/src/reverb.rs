//! What the surroundings add to a sound: single echoes of distant walls, and the
//! reverberation of a room, in which there are too many echoes to tell them apart.

use glam::{Quat, Vec3};

use crate::{
    Frame,
    spatial::{Ear, direction_ears},
};

/// The surroundings of the listener. The engine finds them out by itself; see
/// `Acoustics` there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// Usual way to the next wall in meters. The reverberation starts after this.
    pub size: f32,
    /// Seconds until a thousandth of the reverberation is left. A living room has about 0.4,
    /// a bare one 1.5 and a cathedral 6.
    pub decay: f32,
    /// How loud the reverberation is compared to a sound right next to the listener. 0 is
    /// the open air.
    pub level: f32,
    pub echoes: [Option<Echo>; Self::ECHOES],
}

impl Room {
    pub const ECHOES: usize = 6;
    /// Nothing around at all.
    pub const NONE: Self = Self {
        size: 1.0,
        decay: 0.1,
        level: 0.0,
        echoes: [None; Self::ECHOES],
    };

    /// Replaces what makes no sense.
    pub(crate) fn valid(self) -> Self {
        let within = |value: f32, low: f32, high: f32| {
            if value.is_finite() {
                value.clamp(low, high)
            } else {
                low
            }
        };
        let echoes = self.echoes.map(|echo| {
            let echo = echo?;
            Some(Echo {
                direction: echo.direction.try_normalize()?,
                distance: within(echo.distance, 0.0, 1000.0),
                strength: within(echo.strength, 0.0, 1.0),
            })
        });
        Self {
            size: within(self.size, 0.0, 100.0),
            decay: within(self.decay, 0.05, 20.0),
            level: within(self.level, 0.0, 2.0),
            echoes,
        }
    }
}

impl Default for Room {
    fn default() -> Self {
        Self::NONE
    }
}

/// A wall that throws the sound back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Echo {
    /// From the listener to the closest point of the wall.
    pub direction: Vec3,
    /// To that point, in meters. The echo needs the time for twice this distance.
    pub distance: f32,
    /// How much of the sound the wall throws back, from 0 to 1.
    pub strength: f32,
}

impl Echo {
    /// Whether it is probably the same wall as in another moment.
    fn is_like(&self, other: &Self) -> bool {
        self.direction.dot(other.direction) > 0.97 && (self.distance - other.distance).abs() < 1.5
    }

    fn gain(&self) -> f32 {
        // It should be 1 / (1 + 2 * distance), but recordings of loud sounds are far too
        // quiet compared to the others, and so would be their echoes.
        self.strength * (1.0 + 2.0 * self.distance).powf(-0.7)
    }
}

/// Seconds after which a change of the room is mostly complete.
const CHANGE: f32 = 0.2;
/// The same for a change of an echo.
const ECHO_CHANGE: f32 = 0.08;
/// Seconds of sound that are kept for echoes.
const LONGEST: f32 = 1.05;
/// Walls swallow most of what is above this frequency.
const ECHO_RANGE: f32 = 6000.0;
/// Whatever is quieter than this is over.
const SILENCE: f32 = 1e-6;

pub(crate) struct Reverb {
    /// What is wanted, and what it is at the moment. The latter has no echoes.
    pub room: Room,
    current: Room,
    rate: f32,
    /// The latest sound. The length is a power of two.
    line: Vec<f32>,
    /// Where the next frame of the line goes.
    at: usize,
    /// More than there are echoes, so that old ones can fade out.
    taps: [Tap; Room::ECHOES + 4],
    network: Network,
    /// For how many frames there has been nothing to hear.
    silent: usize,
}

impl Reverb {
    /// Allocates all the memory that is ever needed.
    pub fn new(rate: f32) -> Self {
        let length = ((rate * LONGEST) as usize).next_power_of_two();
        Self {
            room: Room::NONE,
            current: Room::NONE,
            rate,
            line: vec![0.0; length],
            at: 0,
            taps: [Tap::default(); Room::ECHOES + 4],
            network: Network::new(rate),
            silent: length,
        }
    }

    /// Adds what the surroundings answer to `input`. Pairs are the values at the start and
    /// the end.
    pub fn add_to(
        &mut self,
        output: &mut [Frame],
        input: &[f32],
        rotation: Quat,
        speed_of_sound: f32,
        volume: (f32, f32),
    ) {
        let count = output.len() as f32;
        let seconds = count / self.rate;
        let old = self.change_room(seconds);
        for tap in &mut self.taps {
            tap.wanted = false;
        }
        if speed_of_sound.is_finite() {
            self.find_taps();
        }

        let off = self.room.level == 0.0 && self.current.level < 1e-4;
        let has_input = !(off && self.taps.iter().all(Tap::is_free));
        let is_silent = !has_input || input.iter().all(|sample| *sample == 0.0);
        if is_silent && self.silent >= self.line.len() {
            for tap in &mut self.taps {
                tap.advance(seconds);
                tap.ears = None;
            }
            return;
        }

        let mask = self.line.len() - 1;
        let longest = (self.line.len() - output.len() - 2) as f32;
        let frames = |seconds: f32| (seconds * self.rate).clamp(0.0, longest);
        for (i, sample) in input.iter().enumerate() {
            let sample = if has_input && sample.is_finite() {
                *sample
            } else {
                0.0
            };
            self.line[(self.at + i) & mask] = sample;
        }
        let read = |line: &[f32], i: usize, delay: f32| {
            let whole = delay as usize;
            let part = delay - whole as f32;
            let place = self.at + i + line.len() - whole;
            let (a, b) = (line[place & mask], line[(place - 1) & mask]);
            a + (b - a) * part
        };

        let mut peak = 0.0f32;
        self.network.set(self.current.decay, self.rate);
        let delays = [old.size, self.current.size].map(|size| frames(size / speed_of_sound));
        for (i, output) in output.iter_mut().enumerate() {
            let t = (i + 1) as f32 / count;
            let blend = |start: f32, end: f32| start + (end - start) * t;
            let sample = read(&self.line, i, blend(delays[0], delays[1]));
            let gain = blend(old.level, self.current.level) * blend(volume.0, volume.1);
            for (output, sample) in output.iter_mut().zip(self.network.next(sample)) {
                peak = peak.max(sample.abs());
                *output += sample * gain;
            }
        }

        for tap in &mut self.taps {
            if tap.is_free() {
                continue;
            }
            let start = *tap;
            tap.advance(seconds);
            let delay = |distance: f32| frames(2.0 * distance / speed_of_sound);
            let delays = (delay(start.distance), delay(tap.distance));
            // Of the direction only.
            let offset = tap.echo.direction * 2.0 * tap.distance;
            let ears = direction_ears(rotation, offset, ECHO_RANGE, self.rate);
            let old_ears = tap.ears.unwrap_or(ears);
            tap.ears = Some(ears);
            for (i, output) in output.iter_mut().enumerate() {
                let t = (i + 1) as f32 / count;
                let blend = |start: f32, end: f32| start + (end - start) * t;
                let gain = blend(start.gain, tap.gain) * blend(volume.0, volume.1);
                let delay = blend(delays.0, delays.1);
                for ear in 0..2 {
                    let (before, after) = (old_ears[ear], ears[ear]);
                    let more = blend(before.delay, after.delay) * self.rate;
                    let sample = read(&self.line, i, (delay + more).min(longest));
                    let filtered = &mut tap.filtered[ear];
                    *filtered += (sample - *filtered) * after.sharpness;
                    output[ear] += *filtered * gain * blend(before.gain, after.gain);
                }
            }
        }

        self.at = (self.at + output.len()) & mask;
        if is_silent && peak < SILENCE {
            self.silent += output.len();
            if self.silent >= self.line.len() {
                // Numbers close to zero would make the processor very slow. The line has
                // nothing but zeros already.
                self.network.clear();
                self.taps.iter_mut().for_each(|tap| tap.filtered = [0.0; 2]);
            }
        } else {
            self.silent = 0;
        }
    }

    /// Goes some way to the wanted room and returns what it was before.
    fn change_room(&mut self, seconds: f32) -> Room {
        let old = self.current;
        let amount = 1.0 - (-seconds / CHANGE).exp();
        let toward = |from: f32, to: f32| from + (to - from) * amount;
        self.current.decay = toward(old.decay, self.room.decay);
        self.current.size = toward(old.size, self.room.size);
        self.current.level = toward(old.level, self.room.level);
        old
    }

    /// Gives every echo a tap.
    fn find_taps(&mut self) {
        for echo in self.room.echoes.iter().flatten() {
            let known = |tap: &&mut Tap| !tap.wanted && !tap.is_free() && tap.echo.is_like(echo);
            if let Some(tap) = self.taps.iter_mut().find(known) {
                tap.echo = *echo;
                tap.wanted = true;
            } else if let Some(tap) = self.taps.iter_mut().find(|tap| tap.is_free()) {
                *tap = Tap {
                    echo: *echo,
                    distance: echo.distance,
                    wanted: true,
                    ..Tap::default()
                };
            }
        }
    }
}

/// Plays one echo.
#[derive(Clone, Copy)]
struct Tap {
    echo: Echo,
    /// Follows that of the echo.
    distance: f32,
    gain: f32,
    ears: Option<[Ear; 2]>,
    /// The latest output of the filter for each ear.
    filtered: Frame,
    /// Otherwise it fades out.
    wanted: bool,
}

impl Default for Tap {
    fn default() -> Self {
        Self {
            echo: Echo {
                direction: Vec3::Y,
                distance: 0.0,
                strength: 0.0,
            },
            distance: 0.0,
            gain: 0.0,
            ears: None,
            filtered: [0.0; 2],
            wanted: false,
        }
    }
}

impl Tap {
    fn is_free(&self) -> bool {
        !self.wanted && self.gain == 0.0
    }

    fn advance(&mut self, seconds: f32) {
        let amount = 1.0 - (-seconds / ECHO_CHANGE).exp();
        let target = if self.wanted { self.echo.gain() } else { 0.0 };
        self.gain += (target - self.gain) * amount;
        self.distance += (self.echo.distance - self.distance) * amount;
        if !self.wanted && self.gain < 1e-5 {
            self.gain = 0.0;
        }
    }
}

const LINES: usize = 16;
/// Without a common rhythm, which would be heard as a tone.
const LINE_SECONDS: [f32; LINES] = [
    0.0113, 0.0131, 0.0153, 0.0171, 0.0197, 0.0223, 0.0241, 0.0269, 0.0293, 0.0317, 0.0349, 0.0379,
    0.0413, 0.0449, 0.0487, 0.0533,
];
/// Seconds and gain of what turns a click into noise before it enters the lines.
const DIFFUSERS: [(f32, f32); 4] = [(0.0048, 0.7), (0.0036, 0.7), (0.0127, 0.6), (0.0093, 0.6)];
/// How each line is added to the left and the right. The two have nothing in common, so that
/// the reverberation comes from all around.
const LEFT: u16 = 0b0110_1001_1100_0101;
const RIGHT: u16 = 0b0011_1010_0110_1100;

/// Delay lines that feed each other, with a little less every time.
struct Network {
    lines: [Line; LINES],
    diffusers: [Line; DIFFUSERS.len()],
    /// How much of the volume is left after each line.
    gains: [f32; LINES],
    /// How much each filter keeps of its former output. High tones disappear earlier.
    damping: [f32; LINES],
    filtered: [f32; LINES],
    /// Makes the whole reverberation as loud as the input.
    scale: f32,
    /// What these are for.
    decay: f32,
}

#[derive(Default)]
struct Line {
    samples: Vec<f32>,
    at: usize,
}

impl Line {
    fn new(seconds: f32, rate: f32) -> Self {
        let length = ((seconds * rate).round() as usize).max(1);
        Self {
            samples: vec![0.0; length],
            at: 0,
        }
    }

    fn oldest(&self) -> f32 {
        self.samples[self.at]
    }

    /// Replaces the oldest sample.
    fn push(&mut self, sample: f32) {
        self.samples[self.at] = sample;
        self.at += 1;
        if self.at == self.samples.len() {
            self.at = 0;
        }
    }
}

impl Network {
    fn new(rate: f32) -> Self {
        Self {
            lines: LINE_SECONDS.map(|seconds| Line::new(seconds, rate)),
            diffusers: DIFFUSERS.map(|(seconds, _)| Line::new(seconds, rate)),
            gains: [0.0; LINES],
            damping: [0.0; LINES],
            filtered: [0.0; LINES],
            scale: 0.0,
            decay: 0.0,
        }
    }

    fn set(&mut self, decay: f32, rate: f32) {
        // Too small a difference to be heard.
        if (decay / self.decay - 1.0).abs() < 1e-3 {
            return;
        }
        self.decay = decay;
        let left = |seconds: f32, decay: f32| 0.001f32.powf(seconds / decay);
        let mut energy = 0.0;
        for (i, line) in self.lines.iter().enumerate() {
            let seconds = line.samples.len() as f32 / rate;
            let gain = left(seconds, decay);
            // The highest tones take a fifth of the time.
            let high = left(seconds, decay / 5.0) / gain;
            self.gains[i] = gain;
            self.damping[i] = (1.0 - high) / (1.0 + high);
            energy += gain * gain / LINES as f32;
        }
        self.scale = ((1.0 - energy) / energy.max(1e-6)).sqrt().min(3.0);
    }

    fn next(&mut self, input: f32) -> Frame {
        let mut sample = input;
        for (line, (_, gain)) in self.diffusers.iter_mut().zip(DIFFUSERS) {
            let old = line.oldest();
            let new = sample - gain * old;
            line.push(new);
            sample = old + gain * new;
        }
        let mut values = [0.0; LINES];
        let mut output = [0.0; 2];
        for (i, value) in values.iter_mut().enumerate() {
            let sample = self.lines[i].oldest() * self.gains[i];
            let filtered = &mut self.filtered[i];
            *filtered = sample + (*filtered - sample) * self.damping[i];
            *value = *filtered;
            for (output, signs) in output.iter_mut().zip([LEFT, RIGHT]) {
                *output += if signs >> i & 1 == 1 { *value } else { -*value };
            }
        }
        mix(&mut values);
        for (i, line) in self.lines.iter_mut().enumerate() {
            let sign = if i % 3 == 0 { -0.25 } else { 0.25 };
            line.push(values[i] + sample * sign);
        }
        output.map(|sample| sample * self.scale)
    }

    fn clear(&mut self) {
        for line in self.lines.iter_mut().chain(&mut self.diffusers) {
            line.samples.fill(0.0);
        }
        self.filtered = [0.0; LINES];
    }
}

/// Spreads every value over all of them, without changing how loud they are together. This
/// is a Hadamard matrix.
fn mix(values: &mut [f32; LINES]) {
    let mut half = LINES / 2;
    while half > 0 {
        for pair in values.chunks_exact_mut(2 * half) {
            let (first, second) = pair.split_at_mut(half);
            for (a, b) in first.iter_mut().zip(second) {
                (*a, *b) = (*a + *b, *a - *b);
            }
        }
        half /= 2;
    }
    for value in values {
        *value *= 0.25;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;
    const SOUND: f32 = 340.0;

    /// The answer to a click, after the room was there for a while.
    fn answer(room: Room, seconds: f32) -> Vec<Frame> {
        let mut reverb = Reverb::new(RATE);
        reverb.room = room;
        run(&mut reverb, 2.0, false);
        run(&mut reverb, seconds, true)
    }

    fn run(reverb: &mut Reverb, seconds: f32, click: bool) -> Vec<Frame> {
        let mut output = vec![[0.0; 2]; (seconds * RATE) as usize];
        for (i, block) in output.chunks_mut(128).enumerate() {
            let mut input = [0.0; 128];
            if click && i == 0 {
                input[0] = 1.0;
            }
            let input = &input[..block.len()];
            reverb.add_to(block, input, Quat::IDENTITY, SOUND, (1.0, 1.0));
        }
        output
    }

    fn energy(output: &[Frame], ear: usize) -> f32 {
        output.iter().map(|frame| frame[ear] * frame[ear]).sum()
    }

    /// Without high tones, which fade earlier.
    fn dull(mut output: Vec<Frame>) -> Vec<Frame> {
        let mut filtered = [[0.0; 2]; 2];
        for frame in &mut output {
            for ear in 0..2 {
                filtered[0][ear] += (frame[ear] - filtered[0][ear]) * 0.1;
                filtered[1][ear] += (filtered[0][ear] - filtered[1][ear]) * 0.1;
                frame[ear] = filtered[1][ear];
            }
        }
        output
    }

    fn hall(decay: f32) -> Room {
        Room {
            size: 6.8,
            decay,
            level: 1.0,
            ..Room::NONE
        }
    }

    #[test]
    fn reverberation_fades_as_quickly_as_it_should() {
        for decay in [0.3, 1.2, 5.0] {
            let output = dull(answer(hall(decay), decay * 1.2));
            // 1000 times less amplitude is a million times less energy.
            let part = |start: f32| {
                let start = (start * decay * RATE) as usize;
                let part = &output[start..start + (0.1 * decay * RATE) as usize];
                energy(part, 0) + energy(part, 1)
            };
            let decibels = 10.0 * (part(0.7) / part(0.2)).log10();
            assert!((decibels + 30.0).abs() < 4.0, "{decibels} dB for {decay} s");
        }
    }

    #[test]
    fn long_reverberation_is_not_louder_than_a_short_one() {
        for decay in [0.3, 1.2, 5.0] {
            let output = dull(answer(hall(decay), decay * 1.2));
            let mut click = vec![[0.0; 2]; 1000];
            click[0] = [1.0; 2];
            let whole = energy(&dull(click), 0);
            for ear in 0..2 {
                let energy = energy(&output, ear) / whole;
                assert!((0.5..2.0).contains(&energy), "{energy} for {decay} s");
            }
            // It comes from everywhere: the ears hear different things.
            let common: f32 = output.iter().map(|[left, right]| left * right).sum();
            assert!(common.abs() / whole < 0.4, "{common}");
        }
    }

    #[test]
    fn reverberation_starts_after_the_way_to_the_walls_and_has_no_gaps() {
        let output = answer(hall(1.0), 1.0);
        let first = output.iter().position(|frame| *frame != [0.0; 2]).unwrap();
        assert!(first as f32 >= 0.02 * RATE, "{first}");
        // After a moment, it is as dense as noise, of which a third is above the average.
        for (i, part) in output[4800..24_000].chunks(960).enumerate() {
            let average = (energy(part, 0) / part.len() as f32).sqrt();
            let loud = part.iter().filter(|frame| frame[0].abs() > average);
            let share = loud.count() as f32 / part.len() as f32;
            assert!((0.2..0.4).contains(&share), "{share} in part {i}");
        }
    }

    #[test]
    fn echoes_come_from_their_walls() {
        let mut room = Room::NONE;
        room.echoes[2] = Some(Echo {
            direction: Vec3::X,
            distance: 34.0,
            strength: 0.9,
        });
        let output = answer(room, 1.0);
        let loudest = |ear: usize| {
            let samples = output.iter().map(|frame| frame[ear].abs()).enumerate();
            samples.max_by(|a, b| a.1.total_cmp(&b.1)).unwrap()
        };
        let (place, volume) = loudest(1);
        // 68 meters.
        assert!(place.abs_diff(9600) < 3, "{place}");
        assert!(volume > 2.0 * loudest(0).1);
        assert!(output[..9500].iter().all(|frame| *frame == [0.0; 2]));
    }

    #[test]
    fn changes_do_not_click() {
        let mut reverb = Reverb::new(RATE);
        let echo = |direction, distance| {
            Some(Echo {
                direction,
                distance,
                strength: 1.0,
            })
        };
        let mut open = hall(2.0);
        open.echoes = [
            echo(Vec3::X, 20.0),
            echo(Vec3::Z, 30.0),
            None,
            None,
            None,
            None,
        ];
        let mut close = hall(0.2);
        close.size = 1.0;
        close.echoes[4] = echo(Vec3::NEG_X, 50.0);
        let mut last = 0.0;
        let mut jump = 0.0f32;
        for i in 0..3000 {
            if i % 300 == 0 {
                reverb.room = if i % 600 == 0 { open } else { close };
            }
            let mut input = [0.0; 128];
            for (k, sample) in input.iter_mut().enumerate() {
                let frame = (i * 128 + k) as f32;
                let time = frame / RATE;
                *sample =
                    (time * 100.0 * std::f32::consts::TAU).sin() * 0.5 * (time * 5.0).min(1.0);
            }
            let mut block = [[0.0; 2]; 128];
            reverb.add_to(&mut block, &input, Quat::IDENTITY, SOUND, (1.0, 1.0));
            for frame in block {
                jump = jump.max((frame[0] - last).abs());
                last = frame[0];
            }
        }
        // The tone itself has 0.0065.
        assert!(jump < 0.05, "{jump}");
    }

    #[test]
    fn silence_costs_nothing_and_leaves_nothing_behind() {
        let mut reverb = Reverb::new(RATE);
        reverb.room = hall(0.5);
        run(&mut reverb, 0.5, true);
        assert!(reverb.silent < reverb.line.len());
        run(&mut reverb, 4.0, false);
        assert!(reverb.silent >= reverb.line.len());
        assert!(reverb.line.iter().all(|sample| *sample == 0.0));
        let output = run(&mut reverb, 0.5, false);
        assert!(output.iter().all(|frame| *frame == [0.0; 2]));
        // Without a room, there is no answer.
        assert!(answer(Room::NONE, 1.0).iter().all(|f| *f == [0.0; 2]));
    }
}
