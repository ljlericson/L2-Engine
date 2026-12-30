use std::{
    f32::consts::TAU,
    sync::mpsc::{Receiver, SyncSender, sync_channel},
    time::Duration,
};

use super::*;
use crate::{Music, Sound};

const RATE: u32 = 48_000;

struct Harness {
    mixer: Mixer,
    commands: SyncSender<Command>,
    finished: Receiver<Track>,
}

impl Harness {
    fn new() -> Self {
        let (commands, receiver) = sync_channel(1024);
        let (sender, finished) = sync_channel(256);
        Self {
            mixer: Mixer::new(receiver, sender),
            commands,
            finished,
        }
    }

    fn send(&self, command: Command) {
        assert!(self.commands.try_send(command).is_ok());
    }

    fn play(&self, id: u64, sound: &Sound) {
        self.send(Command::Play(track(id, sound)));
    }

    fn fill(&mut self, count: usize) -> Vec<Frame> {
        // Devices ask for pieces of any size.
        let mut output = vec![[9.0; 2]; count];
        for piece in output.chunks_mut(441) {
            self.mixer.fill(piece);
        }
        output
    }

    fn finished(&self) -> Vec<u64> {
        self.finished.try_iter().map(|track| track.id).collect()
    }
}

fn track(id: u64, sound: &Sound) -> Track {
    let source = Source::Sound(sound.data());
    Track::new(id, source, Group::Effects, false, 1.0)
}

fn sine(frequency: f32, rate: u32, seconds: f32) -> Sound {
    let sample = |i| (i as f32 / rate as f32 * frequency * TAU).sin() * 0.5;
    let count = (rate as f32 * seconds).round() as usize;
    Sound::from_frames((0..count).map(|i| [sample(i); 2]).collect(), rate)
}

/// The largest jump from one sample to the next, which is what makes a click.
fn largest_jump(output: &[Frame]) -> f32 {
    let jumps = output
        .windows(2)
        .map(|pair| (pair[1][0] - pair[0][0]).abs());
    jumps.fold(0.0, f32::max)
}

fn power(output: &[Frame], ear: usize) -> f32 {
    output.iter().map(|frame| frame[ear] * frame[ear]).sum()
}

#[test]
fn plain_sounds_are_not_changed_at_all() {
    let mut harness = Harness::new();
    let frames: Vec<_> = (0..1000)
        .map(|i| [(i as f32 * 0.1).sin() * 0.7, (i as f32 * 0.3).cos() * 0.7])
        .collect();
    harness.play(1, &Sound::from_frames(frames.clone(), RATE));
    let output = harness.fill(2000);
    assert_eq!(output[..1000], frames);
    assert!(output[1000..].iter().all(|frame| *frame == [0.0; 2]));
    assert_eq!(harness.finished(), [1]);
}

#[test]
fn other_sample_rates_and_speeds_keep_their_shape() {
    for (rate, speed, frequency) in [
        (22_050, 1.0, 440.0),
        (96_000, 1.0, 440.0),
        (RATE, 1.5, 660.0),
    ] {
        let mut harness = Harness::new();
        let mut track = track(1, &sine(440.0, rate, 1.0));
        track.speed = speed;
        harness.send(Command::Play(track));
        let output = harness.fill(RATE as usize / 2);
        let expected = sine(frequency, RATE, 0.5);
        // The tone starts with a sharp bend, which has no exact shape in between.
        let expected = expected.data();
        let pairs = output.iter().zip(&expected.frames).skip(10);
        let error = pairs.map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0, f32::max);
        assert!(error < 0.003, "{rate} Hz at speed {speed}: {error}");
        harness.fill(RATE as usize / 5);
        assert_eq!(harness.finished().len(), usize::from(speed > 1.4));
    }
}

#[test]
fn loops_have_no_seam() {
    let mut harness = Harness::new();
    let mut looping = track(1, &sine(480.0, RATE, 0.1));
    looping.looping = true;
    let looping = looping.with_place(Some(Place::new(Vec3::new(1.0, 0.0, -1.0))));
    harness.send(Command::Play(looping));
    let output = harness.fill(RATE as usize);
    let expected = 0.5 * TAU * 480.0 / RATE as f32 * 1.3;
    // The beginning is a start from silence.
    assert!(largest_jump(&output[100..]) < expected);
    assert!(power(&output[40_000..], 0) > 100.0);
    assert!(harness.finished().is_empty());
}

#[test]
fn sounds_with_a_place_arrive_at_one_ear_first() {
    let mut harness = Harness::new();
    let mut frames = vec![[0.0; 2]; 2000];
    // Only on the left in the recording, which must not matter.
    frames[500] = [1.0, 0.0];
    let place = Place::new(Vec3::new(0.0, 0.0, 3.0));
    let click = track(1, &Sound::from_frames(frames, RATE)).with_place(Some(place));
    // Looking along +X, so that +Z is on the right.
    harness.send(Command::Listener(Listener {
        position: Vec3::ZERO,
        rotation: glam::Quat::from_rotation_y(-TAU / 4.0),
    }));
    harness.send(Command::Play(click));
    let output = harness.fill(1500);
    let arrival = |ear: usize| {
        let peak = output.iter().enumerate();
        peak.max_by(|a, b| a.1[ear].total_cmp(&b.1[ear])).unwrap().0
    };
    // The way takes 420 frames.
    assert_eq!(arrival(1), 920);
    assert!((940..955).contains(&arrival(0)), "{}", arrival(0));
    assert!(power(&output, 1) > 4.0 * power(&output, 0));
}

#[test]
fn nothing_clicks_when_things_change() {
    let sound = sine(100.0, RATE, 5.0);
    let smooth = 0.5 * TAU * 100.0 / RATE as f32;
    let mut harness = Harness::new();
    let moving = track(1, &sound).with_place(Some(Place::new(Vec3::X * 2.0)));
    harness.send(Command::Play(moving));
    let mut output = harness.fill(5000);
    harness.send(Command::Position(1, Vec3::X * -2.0));
    output.extend(harness.fill(5000));
    harness.send(Command::Volume(1, 0.2));
    output.extend(harness.fill(5000));
    harness.send(Command::Volume(1, 1.0));
    output.extend(harness.fill(5000));
    harness.send(Command::GroupPaused(Group::Effects, true));
    output.extend(harness.fill(5000));
    assert_eq!(output.last(), Some(&[0.0; 2]));
    harness.send(Command::GroupPaused(Group::Effects, false));
    output.extend(harness.fill(5000));
    harness.send(Command::MasterVolume(0.5));
    output.extend(harness.fill(5000));
    harness.send(Command::Stop(1, 0.03));
    output.extend(harness.fill(5000));
    assert_eq!(output.last(), Some(&[0.0; 2]));
    assert_eq!(harness.finished(), [1]);
    let jump = largest_jump(&output);
    assert!(jump < 3.0 * smooth, "{jump} instead of {smooth}");
}

#[test]
fn too_much_sound_is_turned_down_instead_of_cut_off() {
    let mut harness = Harness::new();
    for id in 0..20 {
        harness.play(id, &sine(200.0, RATE, 1.0));
    }
    let output = harness.fill(RATE as usize);
    let peak = output.iter().fold(0.0, |peak: f32, f| peak.max(f[0].abs()));
    assert!((0.99..=1.0).contains(&peak), "{peak}");
    // Cutting off would leave many samples at the limit.
    let at_limit = output.iter().filter(|frame| frame[0].abs() > 0.999).count();
    assert!(at_limit < output.len() / 10, "{at_limit}");
}

#[test]
fn new_sounds_replace_the_quietest() {
    let mut harness = Harness::new();
    let sound = sine(200.0, RATE, 1.0);
    for id in 0..MAX_TRACKS as u64 {
        let volume = if id == 7 { 0.1 } else { 0.5 };
        harness.send(Command::Play(track(id, &sound).with_volume(volume, 0.0)));
    }
    harness.fill(1000);
    assert!(harness.finished().is_empty());
    harness.play(100, &sound);
    harness.fill(1000);
    assert_eq!(harness.finished(), [7]);
    assert!(harness.mixer.tracks.iter().any(|track| track.id == 100));
}

#[test]
fn values_that_are_not_numbers_do_no_lasting_harm() {
    let mut harness = Harness::new();
    let broken = Sound::from_frames(vec![[f32::NAN, f32::INFINITY]; 100], RATE);
    harness.play(1, &broken);
    let output = harness.fill(1000);
    assert!(output.iter().flatten().all(|sample| sample.is_finite()));
    harness.play(2, &sine(440.0, RATE, 1.0));
    let output = harness.fill(1000);
    assert!(output[1..].iter().any(|frame| frame[0] > 0.4));
}

/// A WAV file with 16 bits per sample.
fn wav(frames: &[Frame], rate: u32) -> Vec<u8> {
    let size = frames.len() as u32 * 4;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1u16, 2].map(u16::to_le_bytes).concat());
    file.extend([rate, rate * 4].map(u32::to_le_bytes).concat());
    file.extend([4u16, 16].map(u16::to_le_bytes).concat());
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    for sample in frames.iter().flatten() {
        file.extend(((sample * 32768.0) as i16).to_le_bytes());
    }
    file
}

#[test]
fn music_repeats_without_a_gap() {
    let frames: Vec<_> = (0..10_000).map(|i| [i as f32 / 20_000.0, -0.25]).collect();
    let music = Music::decode(wav(&frames, RATE)).unwrap();
    let mut harness = Harness::new();
    let source = Source::Music(Stream::start(&music));
    let track = Track::new(1, source, Group::Music, true, 1.0);
    harness.send(Command::Play(track));
    let mut output = Vec::new();
    while output.len() < 45_000 {
        // The decoder is a thread that needs a moment, unlike in reality.
        std::thread::sleep(Duration::from_millis(2));
        output.extend(harness.fill(441));
    }
    let start = output.iter().position(|frame| frame[1] < -0.2).unwrap();
    for (i, frame) in output[start..].iter().enumerate() {
        let expected = frames[i % frames.len()];
        let close = (0..2).all(|ear| (frame[ear] - expected[ear]).abs() < 1e-3);
        assert!(close, "{frame:?} instead of {expected:?} at {i}");
    }
}

/// How often the left ear hears the tone swing up in each second.
fn frequency(output: &[Frame]) -> f32 {
    let mut crossings = Vec::new();
    for (i, pair) in output.windows(2).enumerate() {
        let (a, b) = (pair[0][0], pair[1][0]);
        if a < 0.0 && b >= 0.0 {
            crossings.push(i as f32 + a / (a - b));
        }
    }
    let time = (crossings.last().unwrap() - crossings[0]) / RATE as f32;
    (crossings.len() - 1) as f32 / time
}

/// Plays a tone that moves from one place, updated as often as in a game.
fn moving(from: Vec3, velocity: Vec3, seconds: f32) -> Vec<Frame> {
    let mut harness = Harness::new();
    let source = Source::Sound(sine(500.0, RATE, 0.1).data());
    let place = Place {
        radius: 100.0,
        range: 1000.0,
        ..Place::new(from)
    };
    let track = Track::new(1, source, Group::Effects, true, 1.0).with_place(Some(place));
    harness.send(Command::Play(track));
    let mut output = Vec::new();
    for i in 0..(seconds * 60.0) as usize {
        let position = from + velocity * i as f32 / 60.0;
        harness.send(Command::Position(1, position));
        output.extend(harness.fill(RATE as usize / 60));
    }
    output
}

#[test]
fn whatever_passes_by_becomes_lower() {
    let second = RATE as usize;
    let output = moving(Vec3::new(-60.0, 0.0, -4.0), Vec3::X * 40.0, 3.0);
    let before = frequency(&output[second / 2..second]);
    let after = frequency(&output[second * 5 / 2..]);
    let expected = [-1.0, 1.0].map(|side| 500.0 / (1.0 + side * 40.0 / SPEED_OF_SOUND));
    assert!((before / expected[0] - 1.0).abs() < 0.004, "{before}");
    assert!((after / expected[1] - 1.0).abs() < 0.004, "{after}");
    let smooth = 0.5 * TAU * 500.0 / RATE as f32;
    let jump = largest_jump(&output[5000..]);
    assert!(jump < 1.8 * smooth, "{jump} instead of {smooth}");
}

#[test]
fn moving_in_steps_does_not_add_other_tones() {
    // Leaves only what is not the tone itself.
    let output = moving(Vec3::X * 30.0, Vec3::X * 20.0, 2.0);
    let output = &output[RATE as usize..];
    let frequency = f64::from(frequency(output));
    let part = |frequency: f64| {
        let mut sum = (0.0, 0.0);
        for (i, frame) in output.iter().enumerate() {
            let phase = i as f64 / f64::from(RATE) * frequency * std::f64::consts::TAU;
            // Fades in and out, so that the ends do not matter.
            let window = (i as f64 / output.len() as f64 * std::f64::consts::PI).sin();
            let sample = f64::from(frame[0]) * window * window;
            sum = (sum.0 + sample * phase.cos(), sum.1 + sample * phase.sin());
        }
        sum.0.hypot(sum.1)
    };
    let tone = part(frequency);
    for side in [-60.0, 60.0] {
        let other = part(frequency + side) / tone;
        // 50 dB less.
        assert!(other < 0.003, "{other}");
    }
}

#[test]
fn sounds_are_heard_when_they_arrive_and_to_their_end() {
    let mut harness = Harness::new();
    let mut frames = vec![[0.0; 2]; 1000];
    frames[0] = [1.0; 2];
    frames[999] = [1.0; 2];
    let mut far = track(1, &Sound::from_frames(frames, RATE));
    far.speed = 0.5;
    let far = far.with_place(Some(Place::new(Vec3::NEG_Z * 68.6)));
    harness.send(Command::Play(far));
    // 0.2 seconds, and then twice the length.
    let output = harness.fill(9590);
    assert!(output.iter().all(|frame| frame[0].abs() < 1e-6));
    let output = harness.fill(20);
    assert!(power(&output, 0) > 0.0);
    assert!(harness.finished().is_empty());
    harness.fill(1900);
    let output = harness.fill(300);
    assert!(power(&output, 0) > 0.0);
    harness.fill(500);
    assert_eq!(harness.finished(), [1]);
}

#[test]
fn teleporting_neither_clicks_nor_howls() {
    let mut harness = Harness::new();
    let source = Source::Sound(sine(200.0, RATE, 0.1).data());
    let place = Place::new(Vec3::X * 3.0);
    let track = Track::new(1, source, Group::Effects, true, 1.0).with_place(Some(place));
    harness.send(Command::Play(track));
    harness.fill(5000);
    let mut output = Vec::new();
    for x in [90.0, 2.0, 60.0, 1.0] {
        harness.send(Command::Position(1, Vec3::X * x));
        output.extend(harness.fill(4800));
        // Also after a while, the tone is what it was.
        let heard = frequency(&harness.fill(9600));
        assert!((heard - 200.0).abs() < 0.5, "{heard}");
    }
    let smooth = 0.5 * TAU * 200.0 / RATE as f32;
    let jump = largest_jump(&output);
    assert!(jump < 3.0 * smooth, "{jump} instead of {smooth}");
}

#[test]
fn only_sounds_of_the_world_echo() {
    let mut room = Room::NONE;
    room.level = 0.8;
    room.decay = 1.0;
    let answer = |echo: f32, muffling: f32| {
        let mut harness = Harness::new();
        harness.send(Command::Room(room));
        harness.fill(RATE as usize);
        let mut frames = vec![[0.0; 2]; 100];
        frames[0] = [1.0; 2];
        let place = Some(Place::new(Vec3::NEG_Z));
        let source = Source::Sound(Sound::from_frames(frames, RATE).data());
        let track = Track::new(1, source, Group::Effects, false, 1.0).with_place(place);
        harness.send(Command::Play(track.with_echo(echo)));
        harness.send(Command::Muffling(1, muffling));
        let output = harness.fill(RATE as usize);
        assert_eq!(harness.finished(), [1]);
        power(&output[2000..], 0)
    };
    assert_eq!(answer(0.0, 0.0), 0.0);
    let loud = answer(1.0, 0.0);
    assert!((0.05..1.0).contains(&loud), "{loud}");
    assert!((answer(2.0, 0.0) / loud - 4.0).abs() < 0.01);
    assert!(answer(1.0, 1.0) < 0.05 * loud);
}
