//! How long sound is on its way.
//!
//! What is heard now was made a moment ago, where the source was at that time. When the
//! distance changes, so does this delay, and the sound is squeezed or stretched. This is
//! the Doppler effect: nothing else is needed for it.

use glam::Vec3;

/// The game moves things in steps, which would be heard as a rough tone. This many seconds
/// smooth them out.
const SMOOTHING: f32 = 0.03;
/// Whatever moves farther than this in one step was put somewhere else.
const TELEPORT: f32 = 10.0;
/// Seconds between the places that are remembered, and their number. Together, they are
/// enough for 350 meters.
const STEP: f32 = 0.008;
const REMEMBERED: usize = 128;

/// Follows a position without sudden changes of its speed.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Follower {
    target: Vec3,
    /// Follows the target, and is followed itself.
    between: Vec3,
    pub position: Vec3,
}

impl Follower {
    pub fn new(position: Vec3) -> Self {
        Self {
            target: position,
            between: position,
            position,
        }
    }

    /// Returns whether it is there right away, because this is far from the last target.
    pub fn go_to(&mut self, target: Vec3) -> bool {
        let far = self.target.distance(target) > TELEPORT;
        if far {
            *self = Self::new(target);
        }
        self.target = target;
        far
    }

    pub fn advance(&mut self, seconds: f32) {
        let amount = 1.0 - (-seconds / SMOOTHING).exp();
        self.between += (self.target - self.between) * amount;
        self.position += (self.between - self.position) * amount;
    }
}

/// Where a source is, and where it has been.
pub(crate) struct Path {
    source: Follower,
    past: [Vec3; REMEMBERED],
    /// The index of the latest place in the past, and how many seconds ago that was.
    latest: usize,
    since: f32,
}

impl Path {
    pub fn new(position: Vec3) -> Self {
        Self {
            source: Follower::new(position),
            past: [position; REMEMBERED],
            latest: 0,
            since: 0.0,
        }
    }

    pub fn go_to(&mut self, position: Vec3) {
        if self.source.go_to(position) {
            self.past = [position; REMEMBERED];
        }
    }

    pub fn advance(&mut self, seconds: f32) {
        let before = self.source.position;
        self.source.advance(seconds);
        let mut left = self.since + seconds;
        while left >= STEP {
            left -= STEP;
            // It may have been in the middle of this time.
            let ago = (left / seconds).min(1.0);
            self.latest = (self.latest + 1) % REMEMBERED;
            self.past[self.latest] = self.source.position.lerp(before, ago);
        }
        self.since = left;
    }

    /// Where the source was a number of seconds ago.
    fn at(&self, ago: f32) -> Vec3 {
        if ago < self.since {
            return self
                .source
                .position
                .lerp(self.past[self.latest], ago / self.since);
        }
        let steps = (ago - self.since) / STEP;
        let back = (steps as usize).min(REMEMBERED - 2);
        let place = |back: usize| self.past[(self.latest + REMEMBERED - back) % REMEMBERED];
        place(back).lerp(place(back + 1), (steps - back as f32).min(1.0))
    }

    /// How many seconds ago the sound was made that a listener hears now, and where. The
    /// guess should be a recent result.
    pub fn heard(&self, listener: Vec3, speed_of_sound: f32, guess: f32) -> (f32, Vec3) {
        let mut delay = guess;
        // Each round removes most of the error, unless the source is about as fast as sound.
        for _ in 0..4 {
            delay = self.at(delay).distance(listener) / speed_of_sound;
        }
        (delay, self.at(delay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOUND: f32 = 340.0;
    const BLOCK: f32 = 128.0 / 48_000.0;

    /// The delay in every block while something moves at a constant speed.
    fn fly(from: Vec3, velocity: Vec3, seconds: f32) -> Vec<f32> {
        let mut path = Path::new(from);
        let mut delay = from.length() / SOUND;
        let blocks = (seconds / BLOCK) as usize;
        let delays = (0..blocks).map(|i| {
            // Like in a game with 60 updates per second.
            let time = (i as f32 * BLOCK * 60.0).floor() / 60.0;
            path.go_to(from + velocity * time);
            path.advance(BLOCK);
            (delay, _) = path.heard(Vec3::ZERO, SOUND, delay);
            delay
        });
        delays.collect()
    }

    #[test]
    fn sound_is_squeezed_as_much_as_in_reality() {
        for speed in [-60.0, -20.0, 20.0, 60.0] {
            let delays = fly(Vec3::X * 60.0, Vec3::X * speed, 0.8);
            let changes = delays.windows(2).map(|pair| (pair[1] - pair[0]) / BLOCK);
            // A tone is higher by this factor.
            let expected = 1.0 / (1.0 + speed / SOUND);
            for (i, change) in changes.enumerate().skip(220) {
                let shift = 1.0 - change;
                // A tenth of a semitone.
                assert!(
                    (shift / expected - 1.0).abs() < 0.006,
                    "{shift} instead of {expected} at {speed} m/s in block {i}"
                );
            }
        }
    }

    #[test]
    fn nobody_hears_a_change_before_the_sound_arrives() {
        // 0.5 seconds away.
        let delays = fly(Vec3::X * 170.0, Vec3::X * -50.0, 0.7);
        let start = delays.iter().position(|delay| *delay < 0.499).unwrap();
        let time = start as f32 * BLOCK;
        assert!((0.5..0.62).contains(&time), "{time}");
    }

    #[test]
    fn whatever_is_moved_far_away_is_there_at_once() {
        let mut path = Path::new(Vec3::ZERO);
        path.advance(1.0);
        path.go_to(Vec3::X * 68.0);
        path.advance(BLOCK);
        let (delay, place) = path.heard(Vec3::ZERO, SOUND, 0.0);
        assert!((delay - 0.2).abs() < 1e-5, "{delay}");
        assert_eq!(place, Vec3::X * 68.0);
        let (delay, _) = path.heard(Vec3::ZERO, f32::INFINITY, 0.0);
        assert_eq!(delay, 0.0);
    }
}
