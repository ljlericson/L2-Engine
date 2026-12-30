use std::f32::consts::FRAC_PI_2;

use l2_engine::{
    Engine, KeyCode, MouseButton,
    math::{EulerRot, Quat, Vec3},
    render::Camera,
};

/// Radians per unit of mouse motion.
const LOOK_SPEED: f32 = 0.0025;
/// Meters per second.
const MOVE_SPEED: f32 = 5.0;
const SPRINT_FACTOR: f32 = 4.0;

/// WASD to move, Q/E for down/up, Shift to go faster, hold the right mouse
/// button to look around.
pub struct FlyCamera {
    position: Vec3,
    yaw: f32,
    pitch: f32,
}

impl FlyCamera {
    pub fn looking_at(position: Vec3, target: Vec3) -> Self {
        let direction = (target - position).normalize();
        Self {
            position,
            yaw: (-direction.x).atan2(-direction.z),
            pitch: direction.y.asin(),
        }
    }

    pub fn update(&mut self, engine: &mut Engine) {
        if engine.input.mouse_just_pressed(MouseButton::Right) {
            engine.set_cursor_captured(true);
        }
        if engine.input.mouse_just_released(MouseButton::Right) {
            engine.set_cursor_captured(false);
        }

        let input = &engine.input;
        if input.mouse_down(MouseButton::Right) {
            let look = input.mouse_motion() * LOOK_SPEED;
            self.yaw -= look.x;
            // Stop just short of straight up and down.
            let limit = FRAC_PI_2 - 0.01;
            self.pitch = (self.pitch - look.y).clamp(-limit, limit);
        }

        let direction = self.rotation()
            * Vec3::new(
                input.axis(KeyCode::KeyA, KeyCode::KeyD),
                0.0,
                input.axis(KeyCode::KeyW, KeyCode::KeyS),
            )
            + Vec3::Y * input.axis(KeyCode::KeyQ, KeyCode::KeyE);
        let speed = if input.key_down(KeyCode::ShiftLeft) {
            MOVE_SPEED * SPRINT_FACTOR
        } else {
            MOVE_SPEED
        };
        self.position += direction.normalize_or_zero() * speed * engine.time.delta();
    }

    pub fn position(&self) -> Vec3 {
        self.position
    }

    pub fn forward(&self) -> Vec3 {
        self.rotation() * Vec3::NEG_Z
    }

    pub fn camera(&self) -> Camera {
        Camera {
            position: self.position,
            rotation: self.rotation(),
            ..Default::default()
        }
    }

    fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }
}
