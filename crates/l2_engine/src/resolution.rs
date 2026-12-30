use std::time::Duration;

/// Draws the scene with fewer pixels while the GPU is too slow, so that the game stays
/// smooth.
///
/// This multiplies the [resolution of the renderer's quality](l2_render::Quality::resolution),
/// and has no effect on the user interface. It only does something if frames really come too
/// late, and if that is because of the GPU. Some GPUs cannot measure how long they take; the
/// resolution then stays the same.
#[derive(Clone, Debug)]
pub struct AutoResolution {
    /// By default, this is on.
    pub enabled: bool,
    /// How many frames per second there should be at least. 60 by default.
    pub frame_rate: f32,
    /// The resolution is never multiplied by less than this. 0.5 by default.
    pub lowest: f32,
    scale: f32,
    /// How long frames took recently, altogether and on the GPU, in seconds.
    recent: Vec<(f32, f32)>,
    /// How many more results to ignore, because they are from before the last change.
    outdated: u32,
    /// How often in a row there was time for more pixels.
    good: u32,
    /// How often that has to happen before there are more pixels.
    needed: u32,
    /// How many decisions ago there were more pixels.
    raised: Option<u32>,
}

/// Each decision is based on this many frames.
const FRAMES: usize = 30;
/// Every change makes the renderer create new textures, so there are no smaller ones.
const STEP: f32 = 0.05;
/// How many frames the GPU can be behind.
const PENDING: u32 = 6;

impl Default for AutoResolution {
    fn default() -> Self {
        Self {
            enabled: true,
            frame_rate: 60.0,
            lowest: 0.5,
            scale: 1.0,
            recent: Vec::new(),
            outdated: 0,
            good: 0,
            needed: 2,
            raised: None,
        }
    }
}

impl AutoResolution {
    /// What the resolution is multiplied by right now, from [`lowest`](Self::lowest) to 1.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Takes into account that a frame took this long, of which the GPU worked for `gpu`.
    pub(crate) fn add_frame(&mut self, frame: Duration, gpu: Duration) {
        if !self.enabled {
            self.set_scale(1.0);
            self.recent.clear();
            return;
        }
        if self.outdated > 0 {
            self.outdated -= 1;
            return;
        }
        let budget = 1.0 / self.frame_rate.max(1.0);
        // Loading something says nothing about the frames after it.
        let frame = frame.as_secs_f32().min(4.0 * budget);
        self.recent.push((frame, gpu.as_secs_f32()));
        if self.recent.len() < FRAMES {
            return;
        }
        let count = self.recent.len() as f32;
        let sum = self.recent.drain(..);
        let (frame, gpu) = sum.fold((0.0, 0.0), |a, b| (a.0 + b.0 / count, a.1 + b.1 / count));
        self.decide(frame / budget, gpu / budget);
    }

    /// Both times are relative to how long a frame may take.
    fn decide(&mut self, frame: f32, gpu: f32) {
        self.raised = self.raised.map(|decisions| decisions + 1);
        if frame > 1.08 && gpu > 0.8 {
            // If that was only just possible, wait longer before trying again.
            if self.raised.take().is_some_and(|decisions| decisions < 10) {
                self.needed = (self.needed * 2).min(120);
            }
            self.good = 0;
            // The time is about proportional to the number of pixels.
            let wanted = self.scale * (0.75 / gpu).sqrt().clamp(0.6, 1.0);
            self.set_scale(wanted.min(self.scale - STEP));
            return;
        }
        let more = self.scale + STEP;
        if self.scale < 1.0 && gpu * (more / self.scale).powi(2) < 0.75 {
            self.good += 1;
            if self.good >= self.needed {
                self.good = 0;
                self.raised = Some(0);
                self.set_scale(more);
            }
        } else {
            self.good = 0;
        }
    }

    fn set_scale(&mut self, scale: f32) {
        let scale = (scale / STEP).round() * STEP;
        let scale = scale.clamp(self.lowest.clamp(0.1, 1.0), 1.0);
        if scale != self.scale {
            self.scale = scale;
            self.outdated = PENDING;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays for some seconds on a GPU that takes `cost` milliseconds at the full resolution,
    /// while the rest takes `cpu`. Returns how often the resolution changed.
    fn play(auto: &mut AutoResolution, seconds: f32, cost: f32, cpu: f32) -> u32 {
        let mut changes = 0;
        let mut time = 0.0;
        while time < seconds {
            let before = auto.scale();
            let gpu = cost * before * before;
            // The screen shows 60 frames per second.
            let frame = gpu.max(cpu).max(1000.0 / 60.0);
            let [frame, gpu] = [frame, gpu].map(|ms| Duration::from_secs_f32(ms / 1000.0));
            auto.add_frame(frame, gpu);
            time += frame.as_secs_f32();
            changes += u32::from(auto.scale() != before);
        }
        changes
    }

    #[test]
    fn slow_gpus_draw_fewer_pixels_until_there_is_time_again() {
        let mut auto = AutoResolution::default();
        play(&mut auto, 3.0, 10.0, 5.0);
        assert_eq!(auto.scale(), 1.0);
        play(&mut auto, 5.0, 30.0, 5.0);
        let scale = auto.scale();
        assert!(30.0 * scale * scale < 16.7 && scale > 0.6, "{scale}");
        // It stays like that.
        assert_eq!(play(&mut auto, 60.0, 30.0, 5.0), 0);
        play(&mut auto, 20.0, 5.0, 5.0);
        assert_eq!(auto.scale(), 1.0);
        // There is a limit.
        play(&mut auto, 20.0, 500.0, 5.0);
        assert_eq!(auto.scale(), 0.5);
        auto.enabled = false;
        play(&mut auto, 0.1, 500.0, 5.0);
        assert_eq!(auto.scale(), 1.0);
    }

    #[test]
    fn a_slow_processor_does_not_change_the_resolution() {
        let mut auto = AutoResolution::default();
        assert_eq!(play(&mut auto, 10.0, 8.0, 40.0), 0);
        // A screen with fewer frames per second looks the same.
        assert_eq!(play(&mut auto, 10.0, 1.0, 33.3), 0);
    }

    #[test]
    fn the_resolution_does_not_go_back_and_forth_all_the_time() {
        let mut auto = AutoResolution::default();
        // Whether there is time changes all the time.
        let mut changes = 0;
        for _ in 0..60 {
            changes += play(&mut auto, 3.0, 26.0, 5.0);
            changes += play(&mut auto, 3.0, 14.0, 5.0);
        }
        assert!(changes < 40, "{changes} changes in 6 minutes");
    }
}
