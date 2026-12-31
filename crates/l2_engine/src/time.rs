use std::time::Duration;

/// Simulation steps per second.
const FIXED_RATE: u32 = 60;
/// How long a fixed update is, in seconds.
pub(crate) const FIXED_DELTA: f32 = 1.0 / FIXED_RATE as f32;

/// Longest frame the simulation tries to catch up on. After a longer stall
/// (a breakpoint, a hidden window) the game resumes rather than fast-forwarding,
/// and slow updates cannot snowball into ever more steps per frame.
const MAX_FRAME: Duration = Duration::from_millis(250);

/// Frame timing, and the bookkeeping that turns variable frames into fixed steps.
#[derive(Debug)]
pub struct Time {
    delta: Duration,
    elapsed: Duration,
    accumulator: Duration,
    step: Duration,
    paused: bool,
}

impl Time {
    pub(crate) fn new() -> Self {
        Self {
            delta: Duration::ZERO,
            elapsed: Duration::ZERO,
            accumulator: Duration::ZERO,
            step: Duration::from_secs(1) / FIXED_RATE,
            paused: false,
        }
    }

    /// Starts a frame that took `real_delta` and returns how many fixed steps to run.
    pub(crate) fn advance(&mut self, real_delta: Duration) -> u32 {
        self.delta = real_delta.min(MAX_FRAME);
        if self.paused {
            return 0;
        }
        self.elapsed += self.delta;
        self.accumulator += self.delta;

        let mut steps = 0;
        while self.accumulator >= self.step {
            self.accumulator -= self.step;
            steps += 1;
        }
        steps
    }

    /// Stops or continues fixed updates, physics, sound effects and
    /// [`elapsed`](Self::elapsed), for example while a menu is open. [`Game::update`](crate::Game::update) and the
    /// user interface still run.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Seconds since the previous frame, even if paused.
    pub fn delta(&self) -> f32 {
        self.delta.as_secs_f32()
    }

    /// Seconds covered by one fixed update.
    pub fn fixed_delta(&self) -> f32 {
        self.step.as_secs_f32()
    }

    /// Time since the game started, excluding pauses and long stalls.
    pub fn elapsed(&self) -> Duration {
        self.elapsed
    }

    /// How far this frame lies between the last fixed update and the next, from
    /// 0 to 1. Blend the previous and current simulation states by this amount
    /// when rendering, so motion stays smooth at any refresh rate.
    pub fn alpha(&self) -> f32 {
        self.accumulator.as_secs_f32() / self.step.as_secs_f32()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_frames_accumulate_into_steps() {
        let mut time = Time::new();
        let half = time.step / 2 + Duration::from_nanos(1);
        assert_eq!(time.advance(half), 0);
        assert!((time.alpha() - 0.5).abs() < 1e-3);
        assert_eq!(time.advance(half), 1);
        assert!(time.alpha() < 1e-3);
    }

    #[test]
    fn slow_frames_run_several_steps() {
        let mut time = Time::new();
        assert_eq!(time.advance(time.step * 3), 3);
    }

    #[test]
    fn time_stands_still_while_paused() {
        let mut time = Time::new();
        time.advance(time.step * 3 / 2);
        let (elapsed, alpha) = (time.elapsed(), time.alpha());
        time.set_paused(true);
        assert_eq!(time.advance(time.step * 3), 0);
        assert_eq!((time.elapsed(), time.alpha()), (elapsed, alpha));
        assert!(time.delta() > 0.0);
        time.set_paused(false);
        assert_eq!(time.advance(time.step), 1);
    }

    #[test]
    fn long_stalls_are_clamped() {
        let mut time = Time::new();
        let steps = time.advance(Duration::from_secs(60));
        assert_eq!(steps, 15);
        assert_eq!(time.elapsed(), MAX_FRAME);
    }
}
