//! What the visitor sees and where they go: on foot, or flying through everything.

use std::f32::consts::{FRAC_PI_2, TAU};

use l2_engine::{
    Engine, Input, InputDevice, PreviousTransform, Transform,
    audio::{Playback, Sound},
    character::CharacterController,
    controls::Controls,
    ecs::Entity,
    math::{EulerRot, Quat, Vec2, Vec3},
    render::Camera,
    senses::Noise,
};

use crate::{actions::PlayerAction, online::body_turn, preferences::ViewPreferences};

/// Radians per unit of mouse motion.
const LOOK_SPEED: f32 = 0.0022;
/// Radians per second to the side and up, with a stick that is pushed all the way.
const STICK_SPEED: Vec2 = Vec2::new(3.4, 2.2);
/// Vertical, in radians.
const FIELD_OF_VIEW: f32 = 1.08;

// In m/s.
const WALK_SPEED: f32 = 3.0;
const RUN_SPEED: f32 = 5.6;
const CROUCH_SPEED: f32 = 1.5;
const FLY_SPEED: f32 = 5.0;
const FAST_FLY_SPEED: f32 = 20.0;

pub struct Player {
    /// The entity in the scene, if there is one.
    pub entity: Option<Entity>,
    pub flying: bool,
    /// How the entity is turned if the player looks along -Z, in radians. Bodies face the
    /// other way.
    turn: f32,
    yaw: f32,
    pitch: f32,
    /// Where the camera is, without the movements of the head.
    eyes: Vec3,
    camera: Camera,
    /// How much the pistol is raised to the eye, from 0 to 1.
    pub aim: f32,
    /// From standing still (0) to running (1).
    pub running: f32,
    /// How far the view has turned in this frame, in radians to the right and down.
    pub look: Vec2,
    /// With a gamepad, pressing the button once is enough to keep crouching or running.
    crouching: bool,
    keeps_running: bool,
    kick: Kick,
    /// How many steps were taken, which the head follows.
    strides: f32,
    /// How strongly the head moves.
    bob: f32,
    /// How far the knees gave way after a jump, in meters, and how fast that changes.
    dip: Vec2,
    steps: [Sound; 3],
    pub dead: bool,
    /// From standing (0) to lying on the ground (1), after death.
    fallen: f32,
}

/// The recoil: a spring that pulls the view back to where it was.
#[derive(Default)]
struct Kick {
    /// Yaw and pitch in radians.
    angle: Vec2,
    speed: Vec2,
}

impl Player {
    pub fn new(steps: [Sound; 3]) -> Self {
        Self {
            entity: None,
            flying: false,
            turn: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            eyes: Vec3::Y * 1.7,
            camera: Camera::default(),
            aim: 0.0,
            running: 0.0,
            look: Vec2::ZERO,
            crouching: false,
            keeps_running: false,
            kick: Kick::default(),
            strides: 0.0,
            bob: 0.0,
            dip: Vec2::ZERO,
            steps,
            dead: false,
            fallen: 0.0,
        }
    }

    /// Whether the player can hold something.
    pub fn has_hands(&self) -> bool {
        !self.flying && !self.dead
    }

    /// Continues as an entity of a scene that was just loaded, and looks where it faces.
    /// Without one, the player flies.
    pub fn enter(&mut self, engine: &Engine, entity: Option<Entity>) {
        if entity.is_some() && entity == self.entity {
            return;
        }
        self.entity = entity;
        self.flying = entity.is_none();
        self.dead = false;
        self.fallen = 0.0;
        self.turn = entity.map_or(0.0, |entity| body_turn(engine, entity));
        if let Some(transform) = entity.and_then(|e| engine.world.get::<Transform>(e)) {
            let transform = transform.rotation * Quat::from_rotation_y(-self.turn);
            let forward = transform * Vec3::NEG_Z;
            self.yaw = (-forward.x).atan2(-forward.z);
            self.pitch = 0.0;
        }
    }

    /// Continues in the same place as another entity.
    pub fn change_body(&mut self, engine: &Engine, entity: Entity) {
        self.entity = Some(entity);
        self.turn = body_turn(engine, entity);
    }

    /// Continues a saved game, after [`enter`](Self::enter). `flying` is where the eyes are,
    /// if they left the body.
    pub fn restore(&mut self, pitch: f32, crouching: bool, flying: Option<Vec3>) {
        self.pitch = pitch;
        self.crouching = crouching;
        if let Some(eyes) = flying {
            self.flying = true;
            self.eyes = eyes;
        }
        self.kick = Kick::default();
        self.dip = Vec2::ZERO;
    }

    /// Runs in every fixed update.
    pub fn fixed_update(&mut self, engine: &mut Engine) {
        let Some(entity) = self.entity.filter(|_| !self.flying) else {
            return;
        };
        let Some(character) = engine.world.get::<CharacterController>(entity) else {
            return;
        };
        let landing = character.landing_speed();
        let speed = character.velocity().with_y(0.0).length();
        let grounded = character.is_grounded();
        drop(character);

        let dt = engine.time.fixed_delta();
        let wanted = if grounded {
            (speed / WALK_SPEED).min(1.4)
        } else {
            0.0
        };
        self.bob += (wanted - self.bob) * (1.0 - (-8.0 * dt).exp());
        let fast = ((speed - WALK_SPEED) / (RUN_SPEED - WALK_SPEED)).clamp(0.0, 1.0);
        self.running += (fast - self.running) * (1.0 - (-10.0 * dt).exp());
        // Those who are faster also take longer steps.
        let before = self.strides;
        if grounded && speed > 0.3 {
            self.strides += speed * dt / (0.45 + 0.13 * speed);
        }
        if landing > 1.5 {
            self.dip.y -= 0.35 * landing.min(9.0);
        }
        if before.floor() != self.strides.floor() || landing > 1.5 {
            let index = self.strides as usize % self.steps.len();
            let loudness = 0.10 + 0.05 * speed + 0.04 * landing;
            engine.audio.play_with(
                &self.steps[index],
                Playback {
                    volume: loudness.min(0.7),
                    speed: 0.94 + 0.13 * (self.strides * 3.7).sin().abs(),
                    ..Default::default()
                },
            );
            // Those who crouch are nearly silent.
            engine.noises.make(Noise {
                position: self.eyes,
                range: (2.6 * (speed - 1.0) + 2.5 * landing).max(1.0),
                source: Some(entity),
            });
        }
    }

    /// What feet sound like on the ground.
    pub fn steps(&self) -> &[Sound] {
        &self.steps
    }

    /// Reads the input and moves the camera. Runs once per frame. If the player is not
    /// `active`, but writes something for example, they stand still.
    pub fn update(
        &mut self,
        engine: &mut Engine,
        controls: &Controls<PlayerAction>,
        view: &ViewPreferences,
        aiming: bool,
        active: bool,
    ) {
        let dt = engine.time.delta().min(0.1);
        self.look = match active {
            true => look(engine, controls, view, dt),
            false => Vec2::ZERO,
        };
        self.look *= self.camera.fov_y / FIELD_OF_VIEW;
        self.yaw = (self.yaw - self.look.x).rem_euclid(TAU);
        // Stop just short of straight up and down.
        let limit = FRAC_PI_2 - 0.01;
        self.pitch = (self.pitch - self.look.y).clamp(-limit, limit);

        let flies = active && controls.just_pressed(&engine.input, PlayerAction::Fly);
        // The body of a guest belongs to the host.
        if flies && !self.dead && !engine.multiplayer.is_guest() {
            self.toggle_flying(engine);
        }
        if self.flying {
            if active {
                self.fly(engine, controls, dt);
            }
        } else {
            self.walk(engine, controls, aiming, active);
        }

        if self.dead {
            self.fallen = (self.fallen + 1.7 * dt).min(1.0);
        }
        let aim = f32::from(aiming && self.has_hands());
        self.aim += (aim - self.aim) * (1.0 - (-14.0 * dt).exp());
        self.kick.advance(dt);
        // Critically damped springs.
        let pull = -220.0 * self.dip.x - 2.0 * 220_f32.sqrt() * self.dip.y;
        self.dip.y += pull * dt;
        self.dip.x += self.dip.y * dt;
        self.place_camera();
    }

    fn toggle_flying(&mut self, engine: &mut Engine) {
        let Some(entity) = self.entity else {
            return;
        };
        self.flying = !self.flying;
        self.kick = Kick::default();
        let Some(mut character) = engine.world.get_mut::<CharacterController>(entity) else {
            return;
        };
        character.movement = Vec3::ZERO;
        character.crouch = false;
        if !self.flying {
            // Continues here on foot, after a fall.
            character.set_velocity(Vec3::ZERO);
            let feet = self.eyes - Vec3::Y * character.eye_height(1.0);
            drop(character);
            if let Some(mut transform) = engine.world.get_mut::<Transform>(entity) {
                transform.translation = feet.with_y(feet.y.max(0.02));
                if let Some(mut previous) = engine.world.get_mut::<PreviousTransform>(entity) {
                    previous.0 = *transform;
                }
            }
        }
    }

    fn walk(
        &mut self,
        engine: &mut Engine,
        controls: &Controls<PlayerAction>,
        aiming: bool,
        active: bool,
    ) {
        let Some(entity) = self.entity else {
            return;
        };
        let alpha = engine.time.alpha();
        let place = match (
            engine.world.get::<Transform>(entity),
            engine.world.get::<PreviousTransform>(entity),
        ) {
            (Some(now), Some(before)) => before.0.interpolate(&now, alpha),
            (Some(now), None) => *now,
            // Not there anymore.
            (None, _) => {
                self.entity = None;
                self.flying = true;
                return;
            }
        };
        let input = &engine.input;
        let Some(mut character) = engine.world.get_mut::<CharacterController>(entity) else {
            return;
        };
        let active = active && !self.dead;
        let way = match active {
            true => direction(input, controls),
            false => Vec3::ZERO,
        };
        let forward = -way.z > 0.9 * way.x.abs();
        let pressed = |action| active && controls.just_pressed(input, action);
        let runs = pressed(PlayerAction::Run);
        let jumps = pressed(PlayerAction::Jump);
        let crouches = pressed(PlayerAction::Crouch);
        if input.device() == InputDevice::Gamepad {
            self.crouching = (self.crouching ^ crouches) && !runs && !jumps;
            self.keeps_running = (self.keeps_running || runs) && !crouches;
            self.keeps_running &= forward && way.length() > 0.5;
        } else if active {
            self.crouching = controls.down(input, PlayerAction::Crouch);
            self.keeps_running = controls.down(input, PlayerAction::Run);
        }
        character.crouch = self.crouching;
        let speed = if character.is_crouched() {
            CROUCH_SPEED
        } else if self.keeps_running && forward && !aiming {
            RUN_SPEED
        } else {
            WALK_SPEED * if aiming { 0.6 } else { 1.0 }
        };
        character.movement = Quat::from_rotation_y(self.yaw) * way * speed;
        if jumps {
            character.jump();
        }
        // A body that falls down takes nobody with it, because the view does that itself.
        let has_fallen = self.dead && self.turn != 0.0;
        if !has_fallen {
            let eyes = place.translation + Vec3::Y * character.eye_height(alpha);
            self.eyes = eyes + character.offset(alpha);
        }
        drop(character);
        // This is where it will look after the scene was saved.
        if !has_fallen && let Some(mut transform) = engine.world.get_mut::<Transform>(entity) {
            transform.rotation = Quat::from_rotation_y(self.yaw + self.turn);
        }
    }

    fn fly(&mut self, engine: &Engine, controls: &Controls<PlayerAction>, dt: f32) {
        let input = &engine.input;
        let up = controls.axis(input, PlayerAction::Crouch, PlayerAction::Jump);
        let way = self.rotation() * direction(input, controls) + Vec3::Y * up;
        let speed = match controls.down(input, PlayerAction::Run) {
            true => FAST_FLY_SPEED,
            false => FLY_SPEED,
        };
        self.eyes += way.clamp_length_max(1.0) * speed * dt;
        self.bob = 0.0;
        self.running = 0.0;
    }

    fn place_camera(&mut self) {
        let rotation = self.rotation();
        let mut position = self.eyes;
        let sway = self.sway();
        let bob = Vec3::new(sway.x * 0.012, sway.y * 0.016, 0.0) * (1.0 - 0.7 * self.aim);
        position += Quat::from_rotation_y(self.yaw) * bob + Vec3::Y * self.dip.x;
        // Falls to the side, faster and faster.
        let fallen = self.fallen * self.fallen;
        position.y -= 1.35 * fallen;
        self.camera = Camera {
            position,
            rotation: rotation * Quat::from_rotation_z(1.2 * fallen - sway.x * 0.002),
            fov_y: FIELD_OF_VIEW * (1.0 - 0.22 * self.aim + 0.04 * self.running),
            // The pistol is close to it.
            near: 0.02,
        };
    }

    /// How the head moves to the side and up while walking, from -1 to 1.
    pub fn sway(&self) -> Vec2 {
        // To each side once in two steps, and down with every step.
        let phase = self.strides * std::f32::consts::PI;
        Vec2::new(phase.sin(), -(2.0 * phase).cos()) * self.bob
    }

    /// Turns the view by some radians to the left and up, as a shot does. Most of that goes
    /// away by itself.
    pub fn kick(&mut self, angle: Vec2) {
        const STAYS: f32 = 0.25;
        self.yaw += angle.x * STAYS;
        self.pitch = (self.pitch + angle.y * STAYS).min(FRAC_PI_2 - 0.01);
        self.kick.speed += angle * (1.0 - STAYS) * 45.0;
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    pub fn position(&self) -> Vec3 {
        self.camera.position
    }

    pub fn forward(&self) -> Vec3 {
        self.camera.rotation * Vec3::NEG_Z
    }

    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    pub fn is_crouching(&self) -> bool {
        self.crouching
    }

    fn rotation(&self) -> Quat {
        let limit = FRAC_PI_2 - 0.005;
        let pitch = (self.pitch + self.kick.angle.y).clamp(-limit, limit);
        Quat::from_euler(EulerRot::YXZ, self.yaw + self.kick.angle.x, pitch, 0.0)
    }
}

/// Where the player wants to go, relative to the view. Slower than usual if it is shorter
/// than 1.
fn direction(input: &Input, controls: &Controls<PlayerAction>) -> Vec3 {
    let way = Vec3::new(
        controls.axis(input, PlayerAction::Left, PlayerAction::Right),
        0.0,
        controls.axis(input, PlayerAction::Forward, PlayerAction::Back),
    );
    way.clamp_length_max(1.0)
}

/// How far the mouse and the gamepad turn the view, in radians to the right and down.
fn look(
    engine: &Engine,
    controls: &Controls<PlayerAction>,
    view: &ViewPreferences,
    dt: f32,
) -> Vec2 {
    let input = &engine.input;
    let mouse = match engine.cursor_captured() {
        true => input.mouse_motion() * LOOK_SPEED * view.mouse_speed,
        false => Vec2::ZERO,
    };
    let stick = Vec2::new(
        controls.axis(input, PlayerAction::LookLeft, PlayerAction::LookRight),
        controls.axis(input, PlayerAction::LookUp, PlayerAction::LookDown),
    );
    let stick = stick.clamp_length_max(1.0);
    // Pushing it only a little allows for aiming precisely.
    let stick = stick * stick.length() * STICK_SPEED * view.stick_speed * dt;
    let look = mouse + stick;
    match view.inverted {
        true => look * Vec2::new(1.0, -1.0),
        false => look,
    }
}

impl Kick {
    fn advance(&mut self, dt: f32) {
        const STIFFNESS: f32 = 260.0;
        // Small steps keep the spring stable at low frame rates.
        for _ in 0..4 {
            let dt = dt / 4.0;
            let pull = -STIFFNESS * self.angle - 2.0 * STIFFNESS.sqrt() * self.speed;
            self.speed += pull * dt;
            self.angle += self.speed * dt;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recoil_goes_away_at_any_frame_rate() {
        for rate in [20.0, 60.0, 240.0] {
            let mut kick = Kick {
                speed: Vec2::new(0.2, 1.0),
                ..Default::default()
            };
            let mut highest: f32 = 0.0;
            for _ in 0..(rate as u32) {
                kick.advance(1.0 / rate);
                highest = highest.max(kick.angle.y);
            }
            assert!(highest > 0.01 && highest < 0.03, "{highest} at {rate}");
            assert!(kick.angle.length() < 1e-3, "{:?} at {rate}", kick.angle);
        }
    }
}
