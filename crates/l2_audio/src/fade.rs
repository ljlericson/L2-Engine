/// A value that moves to another one at a constant speed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fade {
    pub value: f32,
    pub target: f32,
    /// Change per second.
    speed: f32,
}

impl Fade {
    /// Sudden changes of volume are audible as a click, so they take this long.
    pub const SHORTEST: f32 = 0.015;

    pub fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            speed: 0.0,
        }
    }

    pub fn to(&mut self, target: f32, seconds: f32) {
        self.target = target;
        self.speed = (target - self.value).abs() / seconds.max(Self::SHORTEST);
    }

    /// Lets time pass and returns the new value.
    pub fn advance(&mut self, seconds: f32) -> f32 {
        let step = self.speed * seconds;
        self.value += (self.target - self.value).clamp(-step, step);
        self.value
    }

    pub fn is_silent(&self) -> bool {
        self.value == 0.0 && self.target == 0.0
    }
}
