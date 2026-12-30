//! What a sound from some place is like for each ear.

use std::f32::consts::{FRAC_PI_4, SQRT_2, TAU};

use glam::{Quat, Vec3};

/// Seconds that sound takes to travel the radius of a head.
const HEAD_DELAY: f32 = 0.0875 / 343.0;
/// Highest frequency that people hear.
const FULL_RANGE: f32 = 20_000.0;

/// Where a sound comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub position: Vec3,
    /// Size of the source in meters. Within this distance, the sound has its full
    /// volume. At twice the distance, half of it is left.
    pub radius: f32,
    /// Nothing is heard from farther away than this many meters.
    pub range: f32,
}

impl Place {
    pub fn new(position: Vec3) -> Self {
        Self {
            position,
            radius: 1.0,
            range: 100.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Listener {
    pub position: Vec3,
    /// Without any rotation, the listener looks along -Z and up is +Y.
    pub rotation: Quat,
}

/// How a sound arrives at one ear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ear {
    pub gain: f32,
    /// In seconds, compared to the closer ear.
    pub delay: f32,
    /// How quickly the sound follows changes, from 0 to 1. Less than 1 dampens
    /// high tones.
    pub sharpness: f32,
}

impl Ear {
    pub const PLAIN: Self = Self {
        gain: 1.0,
        delay: 0.0,
        sharpness: 1.0,
    };

    pub fn lerp(self, other: Self, amount: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * amount;
        Self {
            gain: lerp(self.gain, other.gain),
            delay: lerp(self.delay, other.delay),
            sharpness: lerp(self.sharpness, other.sharpness),
        }
    }
}

/// The left and the right ear. The rate is that of the output.
///
/// We hear where a sound comes from because it is louder in the closer ear,
/// arrives there earlier, and the head muffles it on the other side.
pub(crate) fn ears(listener: &Listener, place: &Place, rate: f32) -> [Ear; 2] {
    let offset = listener.rotation.inverse() * (place.position - listener.position);
    let distance = offset.length();
    // Something right next to the listener is on all sides.
    let direction = offset / (distance + 0.5);
    let loudness = falloff(distance, place);
    let behind = direction.z.max(0.0);
    // Air dampens high tones over long distances.
    let clear = FULL_RANGE / (1.0 + distance / 60.0) * (1.0 - 0.5 * behind);

    [-1.0, 1.0].map(|side| {
        let toward = (direction.x * side).clamp(-1.0, 1.0);
        let away = (-toward).max(0.0);
        // The power of both ears together stays the same. The far ear always hears
        // something.
        let pan = ((1.0 + toward * 0.85) * FRAC_PI_4).sin() * SQRT_2;
        // The shadow of the head cuts off up to three octaves.
        let cutoff = clear * 2f32.powf(-3.0 * away);
        Ear {
            gain: loudness * pan,
            delay: HEAD_DELAY * (away.asin() + away),
            sharpness: sharpness(cutoff, rate),
        }
    })
}

/// How much of the volume is left.
fn falloff(distance: f32, place: &Place) -> f32 {
    let radius = place.radius.max(0.01);
    // Reaches zero at the end of the range, without a sudden cut.
    let fraction = distance / place.range.max(0.01);
    let window = (1.0 - fraction.powi(4)).max(0.0);
    radius / distance.max(radius) * window * window
}

fn sharpness(cutoff: f32, rate: f32) -> f32 {
    if cutoff >= FULL_RANGE {
        1.0
    } else {
        1.0 - (-TAU * cutoff / rate).exp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn hear(position: Vec3) -> [Ear; 2] {
        ears(&Listener::default(), &Place::new(position), RATE)
    }

    #[test]
    fn sounds_in_the_middle_are_equal_in_both_ears() {
        for position in [Vec3::ZERO, Vec3::NEG_Z * 0.8, Vec3::Z * 5.0, Vec3::Y * 20.0] {
            let [left, right] = hear(position);
            assert_eq!(left, right, "{position}");
        }
        assert!((hear(Vec3::NEG_Z)[0].gain - 1.0).abs() < 1e-3);
    }

    #[test]
    fn the_closer_ear_hears_more_and_earlier() {
        let [left, right] = hear(Vec3::X * 5.0);
        assert!(right.gain > 2.0 * left.gain && left.gain > 0.0);
        assert_eq!(right.delay, 0.0);
        assert!((0.0004..0.0008).contains(&left.delay), "{}", left.delay);
        assert!(left.sharpness < 0.6 * right.sharpness);
        assert_eq!(hear(Vec3::X * -5.0), [right, left]);
    }

    #[test]
    fn turning_around_swaps_the_sides() {
        let listener = Listener {
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_y(std::f32::consts::PI),
        };
        let place = Place::new(listener.position + Vec3::X * 5.0);
        let [left, right] = ears(&listener, &place, RATE);
        assert!(left.gain > 2.0 * right.gain);
    }

    #[test]
    fn volume_falls_with_distance_down_to_nothing() {
        let place = Place {
            radius: 2.0,
            range: 50.0,
            ..Place::new(Vec3::ZERO)
        };
        assert_eq!(falloff(0.0, &place), 1.0);
        assert!((falloff(2.0, &place) - 1.0).abs() < 0.01);
        assert!((falloff(4.0, &place) - 0.5).abs() < 0.01);
        assert_eq!(falloff(50.0, &place), 0.0);
        assert_eq!(falloff(500.0, &place), 0.0);
        let steps = (0..100).map(|i| falloff(i as f32 * 0.5, &place));
        assert!(steps.clone().zip(steps.skip(1)).all(|(a, b)| a >= b));
    }
}
