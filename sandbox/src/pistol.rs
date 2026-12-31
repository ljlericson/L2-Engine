//! The pistol, and the hands that hold it.

use std::time::Duration;

use l2_engine::{
    BoxError, Engine, Light, Model, ModelRenderer, Transform, ViewModel,
    animation::{Animator, bone_transform},
    audio::{Playback, Sound},
    character::CharacterController,
    controls::Controls,
    ecs::Entity,
    math::{EulerRot, Quat, Vec2, Vec3, Vec4},
    multiplayer::To,
    physics::Velocity,
    render::{Camera, ParticleBurst, ParticleLook, PointLight},
    scene::SceneId,
    senses::Noise,
};

use crate::{
    actions::PlayerAction,
    bullets::Bullets,
    online::{Wish, tell_reload, tell_shot},
    people::spawn_litter,
    player::Player,
    random::Random,
    systems::Lifetime,
};

pub const MAGAZINE: u32 = 17;
/// How far away a shot can be heard, in meters. In reality, it would be a lot farther.
pub const SHOT_RANGE: f32 = 20.0;
/// Seconds between two shots.
pub const INTERVAL: f32 = 0.085;

/// Where the pistol is in front of the eyes, in meters.
const HIP: Vec3 = Vec3::new(0.085, -0.095, -0.27);
/// Behind the sights.
const SIGHTS: Vec3 = Vec3::new(0.0, 0.0, -0.31);
/// The line through the sights is this far above the barrel. The same as the bone `sight` in
/// the model.
const SIGHT_HEIGHT: f32 = 0.01575;

pub struct Pistol {
    view: Entity,
    /// In the magazine and the barrel.
    rounds: u32,
    action: Action,
    /// Seconds since the action has begun.
    time: f32,
    /// The mouse was clicked a moment before the pistol was ready.
    wants_shot: bool,
    random: Random,
    /// How far the pistol lags behind the view, in radians.
    lag: Vec2,
    sounds: Sounds,
}

struct Sounds {
    shot: Sound,
    dry: Sound,
    magazine_out: Sound,
    magazine_in: Sound,
    slide: Sound,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Ready,
    /// On the way up.
    Draw,
    Fire,
    Reload {
        /// The slide was open.
        empty: bool,
    },
}

/// Something that happens at a certain moment of a reload.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Moment {
    MagazineOut,
    MagazineDropped,
    MagazineIn,
    SlideClosed,
}

/// In seconds from the start, as in the animations.
const MOMENTS: [(f32, Moment); 4] = [
    (0.26, Moment::MagazineOut),
    (0.44, Moment::MagazineDropped),
    (1.10, Moment::MagazineIn),
    (1.58, Moment::SlideClosed),
];

impl Pistol {
    pub fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let model: Model = engine.load_model(engine.files.asset("glock.glb"))?;
        let mut animator = Animator::default();
        animator.play_once("draw", 0.0);
        let view = engine.world.spawn((
            Transform::from_translation(HIP),
            ViewModel,
            ModelRenderer(model),
            animator,
        ));
        let mut sound =
            |name: &str| engine.load_sound(engine.files.asset(format!("sounds/{name}.wav")));
        let sounds = Sounds {
            shot: sound("shot")?,
            dry: sound("dry")?,
            magazine_out: sound("mag_out")?,
            magazine_in: sound("mag_in")?,
            slide: sound("slide")?,
        };
        Ok(Self {
            view,
            rounds: MAGAZINE,
            action: Action::Draw,
            time: 0.0,
            wants_shot: false,
            random: Random::new(1),
            lag: Vec2::ZERO,
            sounds,
        })
    }

    pub fn rounds(&self) -> u32 {
        self.rounds
    }

    /// Ends whatever the hands were doing.
    pub fn set_rounds(&mut self, rounds: u32) {
        self.rounds = rounds.min(MAGAZINE + 1);
        self.action = Action::Ready;
        self.wants_shot = false;
    }

    pub fn is_reloading(&self) -> bool {
        matches!(self.action, Action::Reload { .. })
    }

    /// Runs once per frame, after the player has moved. `active` is whether they use the hands,
    /// rather than a menu.
    pub fn update(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        player: &mut Player,
        controls: &Controls<PlayerAction>,
        bullets: &mut Bullets,
        active: bool,
    ) {
        let dt = engine.time.delta().min(0.1);
        let before = self.time;
        self.time += dt;
        let clip_over = {
            let animator = engine.world.get::<Animator>(self.view);
            animator.is_none_or(|animator| animator.finished())
        };
        if let Action::Reload { empty } = self.action {
            for (moment, what) in MOMENTS {
                if before < moment && moment <= self.time {
                    self.reload_moment(engine, scene, player, what, empty);
                }
            }
        }
        if self.action != Action::Ready && clip_over && self.time > 0.1 {
            self.action = Action::Ready;
        }

        let input = &engine.input;
        let usable = active && player.has_hands();
        let clicked = usable && controls.just_pressed(input, PlayerAction::Fire);
        let reload = usable && controls.just_pressed(input, PlayerAction::Reload);
        let running = player.running > 0.6;
        self.wants_shot |= clicked;
        let ready = match self.action {
            Action::Ready => true,
            Action::Fire => self.time >= INTERVAL,
            Action::Draw | Action::Reload { .. } => false,
        };
        if ready && self.wants_shot {
            self.wants_shot = false;
            if self.rounds > 0 {
                self.fire(engine, scene, player, bullets);
            } else {
                self.play(engine, "dry_empty", 0.0);
                self.action = Action::Fire;
                self.time = 0.0;
                play(engine, &self.sounds.dry, 0.5, 1.0);
            }
        } else if ready && reload && self.rounds <= MAGAZINE {
            let empty = self.rounds == 0;
            self.play(engine, if empty { "reload_empty" } else { "reload" }, 0.06);
            self.action = Action::Reload { empty };
            self.time = 0.0;
            tell_reload(engine, player.entity);
        } else if self.action == Action::Ready {
            let clip = if self.rounds == 0 {
                "idle_empty"
            } else {
                "idle"
            };
            if let Some(mut animator) = engine.world.get_mut::<Animator>(self.view) {
                animator.play(clip, 0.12);
            }
        }
        if !matches!(self.action, Action::Fire) {
            self.wants_shot = false;
        }
        self.place(engine, player, dt, running);
    }

    fn play(&self, engine: &Engine, clip: &str, fade: f32) {
        if let Some(mut animator) = engine.world.get_mut::<Animator>(self.view) {
            animator.play_once(clip, fade);
        }
    }

    /// Moves the hands to where the player wants them.
    fn place(&mut self, engine: &Engine, player: &Player, dt: f32, running: bool) {
        let aim = match self.is_reloading() {
            true => 0.0,
            false => player.aim,
        };
        let ease = aim * aim * (3.0 - 2.0 * aim);
        let loose = 1.0 - 0.85 * ease;
        // It is a little behind when the view turns.
        self.lag += player.look * 0.55;
        self.lag *= (-11.0 * dt).exp();
        self.lag = self.lag.clamp_length_max(0.09);
        let sway = player.sway();

        let sights = SIGHTS - Vec3::Y * SIGHT_HEIGHT;
        let mut position = HIP.lerp(sights, ease);
        position += Vec3::new(sway.x * 0.007, sway.y * 0.005, 0.0) * loose;
        position += Vec3::new(self.lag.x * 0.10, -self.lag.y * 0.10, 0.0) * loose;
        let mut angles = Vec3::new(self.lag.y * 0.7, self.lag.x * 0.7, self.lag.x * 0.9) * loose;
        if running && !self.is_reloading() {
            let amount = (player.running - 0.6) / 0.4;
            position += Vec3::new(0.0, -0.035, 0.03) * amount;
            angles += Vec3::new(-0.35, 0.55, 0.10) * amount;
        }
        let transform = Transform {
            translation: position,
            rotation: Quat::from_euler(EulerRot::YXZ, angles.y, angles.x, angles.z),
            scale: Vec3::splat(if player.has_hands() { 1.0 } else { 0.0 }),
        };
        if let Some(mut current) = engine.world.get_mut::<Transform>(self.view) {
            *current = transform;
        }
    }

    /// Until the next [`update`](Self::update).
    pub fn hide(&self, engine: &Engine) {
        if let Some(mut place) = engine.world.get_mut::<Transform>(self.view) {
            place.scale = Vec3::ZERO;
        }
    }

    /// Where a bone of the pistol appears to be in the world.
    fn bone(&self, engine: &Engine, camera: &Camera, name: &str) -> Transform {
        let camera = Transform {
            translation: camera.position,
            rotation: camera.rotation,
            ..Default::default()
        };
        // The view model itself is relative to the camera.
        camera * bone_transform(&engine.world, self.view, name).unwrap_or_default()
    }

    fn fire(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        player: &mut Player,
        bullets: &mut Bullets,
    ) {
        let camera = player.camera();
        let muzzle = self.bone(engine, &camera, "muzzle");
        let port = self.bone(engine, &camera, "ejection");
        self.rounds -= 1;
        self.action = Action::Fire;
        self.time = 0.0;
        self.play(
            engine,
            if self.rounds == 0 {
                "fire_last"
            } else {
                "fire"
            },
            0.0,
        );
        let pitch = self.random.between(0.97, 1.03);
        let playback = Playback {
            volume: 0.75,
            speed: pitch,
            // The recording is much quieter than a real shot, so the walls answer more.
            echo: 2.5,
            ..Default::default()
        };
        engine.audio.play_with(&self.sounds.shot, playback);

        let speed = self.speed(engine, player);
        // In radians.
        let spread = (0.011 + 0.006 * speed) * (1.0 - player.aim) + 0.0012;
        let turn = self.random.between(0.0, std::f32::consts::TAU);
        let away = spread * self.random.between(0.0, 1.0).sqrt();
        let direction = Vec3::new(away * turn.cos(), away * turn.sin(), -1.0);
        let direction = camera.rotation * direction.normalize();
        if engine.multiplayer.is_guest() {
            let wish = Wish::Fire {
                from: camera.position,
                direction,
            };
            engine.multiplayer.send(To::Host, &wish);
        } else {
            bullets.fire(
                engine,
                scene,
                player.entity,
                camera.position,
                direction,
                0.0,
                &mut self.random,
            );
            if let Some(entity) = player.entity {
                tell_shot(engine, entity);
            }
        }

        muzzle_effects(engine, muzzle.translation, camera.rotation * Vec3::NEG_Z);
        engine.noises.make(Noise {
            position: camera.position,
            range: SHOT_RANGE,
            source: player.entity,
        });
        self.eject(engine, scene, player, port.translation);
        engine
            .gamepads
            .rumble(0.45, 0.9, Duration::from_millis(100));
        let side = self.random.between(-0.006, 0.009);
        player.kick(Vec2::new(side, self.random.between(0.024, 0.032)) * (1.0 - 0.3 * player.aim));
    }

    fn speed(&self, engine: &Engine, player: &Player) -> f32 {
        let character = player
            .entity
            .and_then(|e| engine.world.get::<CharacterController>(e));
        character.map_or(0.0, |character| character.velocity().length())
    }

    fn velocity(&self, engine: &Engine, player: &Player) -> Vec3 {
        let character = player
            .entity
            .and_then(|e| engine.world.get::<CharacterController>(e));
        character.map_or(Vec3::ZERO, |character| character.velocity())
    }

    /// Throws out the empty case.
    fn eject(&mut self, engine: &mut Engine, scene: SceneId, player: &Player, port: Vec3) {
        let rotation = player.camera().rotation;
        let random = &mut self.random;
        let away = Vec3::new(
            random.between(1.6, 2.4),
            random.between(1.3, 2.0),
            random.between(0.1, 0.8),
        );
        let transform = Transform {
            translation: outside(player, port),
            rotation,
            ..Default::default()
        };
        let velocity = Velocity {
            linear: rotation * away + self.velocity(engine, player),
            angular: rotation
                * Vec3::new(
                    self.random.between(-9.0, 9.0),
                    self.random.between(12.0, 34.0),
                    self.random.between(-9.0, 9.0),
                ),
        };
        spawn_litter(engine, scene, "casing", transform, velocity);
    }

    fn reload_moment(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        player: &Player,
        moment: Moment,
        empty: bool,
    ) {
        match moment {
            Moment::MagazineOut => {
                play(engine, &self.sounds.magazine_out, 0.5, 1.0);
                // One stays in the barrel.
                self.rounds = self.rounds.min(1);
            }
            Moment::MagazineDropped => {
                // From here on, it falls on its own.
                let camera = player.camera();
                let place = self.bone(engine, &camera, "gun");
                let down = place.rotation * Vec3::new(0.0, -0.92, 0.39);
                let transform = Transform {
                    translation: outside(player, place.translation + down * 0.2),
                    rotation: place.rotation,
                    ..Default::default()
                };
                let velocity = Velocity {
                    linear: down * 1.6 + self.velocity(engine, player),
                    angular: camera.rotation * Vec3::new(2.0, 0.5, 1.0),
                };
                spawn_litter(engine, scene, "empty magazine", transform, velocity);
            }
            Moment::MagazineIn => {
                play(engine, &self.sounds.magazine_in, 0.6, 1.0);
                self.rounds += MAGAZINE;
            }
            Moment::SlideClosed if empty => play(engine, &self.sounds.slide, 0.6, 1.0),
            Moment::SlideClosed => {}
        }
    }
}

/// Moves a point out of the space that the player takes up, so that nothing gets stuck there.
fn outside(player: &Player, point: Vec3) -> Vec3 {
    const RADIUS: f32 = 0.36;
    let offset = (point - player.position()).with_y(0.0);
    let away = offset.normalize_or(player.forward().with_y(0.0).normalize_or(Vec3::X));
    point + away * (RADIUS - offset.length()).max(0.0)
}

/// Fire, sparks, smoke and light in front of a barrel.
pub fn muzzle_effects(engine: &mut Engine, position: Vec3, forward: Vec3) {
    let effects = &mut engine.effects;
    effects.particles(ParticleBurst {
        look: ParticleLook::Flame,
        count: 3,
        position: position + forward * 0.035,
        radius: 0.012,
        velocity: forward * 1.5,
        spread: 0.3,
        lifetime: 0.045,
        variation: 0.35,
        size: (0.05, 0.10),
        glow: Vec3::new(34.0, 17.0, 6.0),
        drag: 0.0,
        spin: 0.0,
        ..Default::default()
    });
    effects.particles(ParticleBurst {
        look: ParticleLook::Spark,
        count: 7,
        position,
        velocity: forward * 9.0,
        spread: 2.6,
        lifetime: 0.09,
        variation: 0.6,
        size: (0.0016, 0.0008),
        glow: Vec3::new(80.0, 38.0, 12.0),
        gravity: 0.5,
        drag: 5.0,
        ..Default::default()
    });
    effects.particles(ParticleBurst {
        count: 7,
        position: position + forward * 0.03,
        radius: 0.01,
        velocity: forward * 1.7,
        spread: 0.35,
        lifetime: 0.9,
        variation: 0.4,
        size: (0.012, 0.16),
        color: Vec4::new(0.62, 0.62, 0.64, 0.13),
        gravity: -0.03,
        drag: 4.5,
        turbulence: 0.7,
        ..Default::default()
    });
    let light = PointLight {
        color: Vec3::new(12.0, 6.5, 2.5),
        range: 12.0,
        // The hands are very close to it. This keeps them from becoming glaring white.
        radius: 0.35,
        // It is over before anyone notices.
        shadows: false,
    };
    // From above. From the front, only the outlines of the hands would be lit.
    let place = Transform::from_translation(position + forward * 0.15 + Vec3::Y * 0.5);
    engine.world.spawn((place, Light(light), Lifetime(0.04)));
}

fn play(engine: &mut Engine, sound: &Sound, volume: f32, speed: f32) {
    let playback = Playback {
        volume,
        speed,
        ..Default::default()
    };
    engine.audio.play_with(sound, playback);
}
