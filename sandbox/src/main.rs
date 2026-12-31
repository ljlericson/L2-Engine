//! A small scene for trying out engine features.

mod actions;
mod bullets;
mod controls_menu;
mod debug_panel;
mod enemies;
mod game_ui;
mod glass;
mod health;
mod pistol;
mod player;
mod preferences;
mod random;
mod systems;

use std::{
    f32::consts::PI,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use actions::PlayerAction;
use bullets::Bullets;
use debug_panel::{LampSettings, PeopleSettings, Settings};
use enemies::{Enemies, Enemy, Target};
use game_ui::MenuPage;
use health::Health;
use l2_engine::{
    Binding, BoxError, Engine, Game, GamepadButton, InputDevice, KeyCode, Light, MeshRenderer,
    Model, ModelRenderer, MouseButton, SoundSource, Transform, WindowConfig,
    animation::Animator,
    assets::{LoadError, ModelData, load_model},
    audio::{Place, Playback, Sound},
    character::CharacterController,
    controls::{Action, Controls},
    ecs::{Commands, Entity},
    egui,
    math::{Mat4, Vec2, Vec2Swizzles, Vec3, Vec4},
    physics::{Collider, Geometry, Shape, Velocity},
    profiler,
    ragdoll::Ragdoll,
    render::{
        Atmosphere, Camera, Canvas, Liquid, LiquidBurst, Material, PointLight, Quality, Rect,
        Scene, Sky,
    },
    scene::SceneId,
    ui::Ui,
};
use pistol::Pistol;
use player::Player;
use preferences::{Preferences, ViewPreferences};
use systems::Lamp;

/// Meters per second.
const THROW_SPEED: f32 = 14.0;
const SHOVE_SPEED: f32 = 4.0;
/// People are pushed as hard as another person can.
const SHOVE_PERSON_SPEED: f32 = 1.7;

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");

/// Hours per second while an arrow key is held.
const TIME_SPEED: f32 = 2.0;

/// The files that the sandbox can show.
#[derive(Clone, Copy, PartialEq)]
enum Level {
    Main,
    Saved,
}

impl Level {
    fn path(self) -> PathBuf {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"));
        directory.join(self.name())
    }

    fn name(self) -> &'static str {
        match self {
            Self::Main => "assets/main.scene.ron",
            Self::Saved => "saves/saved.scene.ron",
        }
    }
}

/// The balls to throw, in turn: their prefabs, and roughly what they look like.
const BALLS: [(&str, Vec3); 4] = [
    ("red ball", Vec3::new(1.0, 0.12, 0.08)),
    ("green ball", Vec3::new(0.1, 1.0, 0.25)),
    ("blue ball", Vec3::new(0.1, 0.23, 1.0)),
    ("violet ball", Vec3::new(0.9, 0.18, 1.0)),
];

struct Sandbox {
    level: Level,
    scene: SceneId,
    /// The model named on the command line, instead of what the scene shows.
    exhibit: Option<Exhibit>,
    throw_sound: Sound,
    click_sound: Sound,
    splash_sound: Sound,
    player: Player,
    pistol: Pistol,
    bullets: Bullets,
    enemies: Enemies,
    /// Seconds since the player has died.
    defeat: Option<f32>,
    /// An index into [`BALLS`].
    next_ball: usize,
    settings: Settings,
    controls: Controls<PlayerAction>,
    view: ViewPreferences,
    /// What suits the GPU.
    usual_quality: Quality,
    /// What the file contains.
    saved: Preferences,
    /// Seconds until looking for something to save.
    save_in: f32,
    /// The game stands still while the menu is open.
    menu: Option<MenuPage>,
    notice: Option<Notice>,
}

type Exhibit = (ModelRenderer, Collider, Animator);

/// A short message that disappears by itself.
struct Notice {
    text: String,
    /// Seconds.
    remaining: f32,
}

impl Game for Sandbox {
    fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        systems::register(engine);
        engine.renderer.prepare_liquids();
        engine.register_component::<bullets::Surface>("surface");
        engine.register_component::<Enemy>("enemy");
        engine.register_component::<glass::Pane>("pane");
        let exhibit = match std::env::args_os().nth(1) {
            Some(path) => Some(load_exhibit(engine, path.as_ref())?),
            None => None,
        };
        let level = Level::Main;
        let scene = engine.load_scene(level.path())?;

        let music = engine.load_music(format!("{ASSETS}/sounds/music.ogg"))?;
        engine.audio.play_music(&music, 3.0);

        let mut step = |i| engine.load_sound(format!("{ASSETS}/sounds/step_{i}.wav"));
        let steps = [step(1)?, step(2)?, step(3)?];
        let mut sandbox = Self {
            level,
            scene,
            exhibit,
            throw_sound: engine.load_sound(format!("{ASSETS}/sounds/throw.wav"))?,
            click_sound: engine.load_sound(format!("{ASSETS}/sounds/click.wav"))?,
            splash_sound: engine.load_sound(format!("{ASSETS}/sounds/splash.wav"))?,
            player: Player::new(steps),
            pistol: Pistol::new(engine)?,
            bullets: Bullets::new(engine)?,
            enemies: Enemies::new(engine)?,
            defeat: None,
            next_ball: 0,
            settings: Settings::default(),
            controls: Controls::default(),
            view: ViewPreferences::default(),
            usual_quality: engine.renderer.quality(),
            saved: Preferences::default(),
            save_in: 0.0,
            menu: None,
            notice: None,
        };
        sandbox.load_preferences(engine);
        sandbox.prepare_scene(engine);
        Ok(sandbox)
    }

    fn fixed_update(&mut self, engine: &mut Engine) {
        let dt = engine.time.fixed_delta();
        systems::spin(&engine.world, dt);
        systems::fly(&engine.world, dt);
        systems::stroll(&engine.world, self.player.position(), dt);
        bullets::bleed(&engine.world, dt);
        {
            let _scope = profiler::scope("player");
            self.player.fixed_update(engine);
        }
        {
            let _scope = profiler::scope("enemies");
            let target = self.target(engine).filter(|_| self.settings.enemies);
            self.enemies
                .update(engine, self.scene, target, &mut self.bullets);
        }
        self.update_health(engine, dt);
        self.bullets.glass.update(engine);
        systems::expire(&mut engine.world, dt);
        systems::play_impacts(engine);
    }

    fn update(&mut self, engine: &mut Engine) {
        if engine.input.key_just_pressed(KeyCode::F11) {
            engine.set_fullscreen(!engine.fullscreen());
        }
        self.update_preferences(engine);
        if self.update_menu(engine) {
            // What was pressed for this does nothing else.
            return;
        }
        if engine.input.key_just_pressed(KeyCode::F1) {
            self.settings.panel_open = !self.settings.panel_open;
            if self.menu.is_none() {
                engine.set_cursor_captured(!self.settings.panel_open);
            }
        }
        engine.profiler.enabled = self.settings.panel_open;
        self.update_notice(engine);
        if engine.input.key_just_pressed(KeyCode::F5) {
            self.save(engine);
        }
        if engine.input.key_just_pressed(KeyCode::F9) {
            self.open(engine, Level::Saved);
        }
        if self.menu.is_some() {
            return;
        }

        let playing = is_playing(engine);
        let aiming = self.controls.down(&engine.input, PlayerAction::Aim);
        let aiming = aiming && playing && !self.pistol.is_reloading();
        self.player
            .update(engine, &self.controls, &self.view, aiming);
        self.pistol.update(
            engine,
            self.scene,
            &mut self.player,
            &self.controls,
            &mut self.bullets,
        );
        self.update_defeat(engine);
        if self.player.dead {
            return;
        }
        // This click does not fire the pistol yet.
        if !playing && engine.input.mouse_just_pressed(MouseButton::Left) {
            engine.set_cursor_captured(true);
        }
        let started = PlayerAction::ALL.iter().copied();
        let started = started.filter(|action| self.controls.just_pressed(&engine.input, *action));
        for action in started.collect::<Vec<_>>() {
            match action {
                PlayerAction::ThrowCrate => self.throw_crate(engine),
                PlayerAction::ThrowBall => self.throw_ball(engine),
                PlayerAction::Shove => self.shove(engine),
                PlayerAction::Blast => self.blast(engine),
                _ => {}
            }
        }
        self.splash(engine);

        let dt = engine.time.delta();
        let settings = &mut self.settings;
        let hours = engine.input.axis(KeyCode::ArrowLeft, KeyCode::ArrowRight) * TIME_SPEED * dt;
        settings.time_of_day = (settings.time_of_day + hours).clamp(5.5, 18.5);
        let coverage = engine.input.axis(KeyCode::ArrowDown, KeyCode::ArrowUp) * 0.3 * dt;
        settings.clouds.coverage = (settings.clouds.coverage + coverage).clamp(0.0, 1.0);
    }

    fn ui(&mut self, engine: &mut Engine, ui: &mut Ui) {
        match self.menu {
            Some(MenuPage::Main) => self.show_menu(engine, ui),
            Some(MenuPage::Controls { .. }) => self.show_controls(engine, ui),
            None => self.show_hud(engine, ui),
        }
        self.show_messages(engine, ui);
    }

    fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        let Settings { lamps, people, .. } = self.settings;
        if self.settings.show_thoughts {
            self.show_thoughts(engine, ui.ctx());
        }
        if self.settings.panel_open {
            self.show_panel(engine, ui.ctx());
        }
        if self.settings.lamps != lamps {
            update_lamps(engine, &self.settings.lamps);
        }
        if self.settings.people != people {
            update_people(engine, &self.settings.people);
        }
    }

    fn render(&self, engine: &Engine, scene: &mut Scene) {
        let settings = &self.settings;
        scene.camera = self.player.camera();
        // The sun rises in the east (+X) and passes through the south (+Z).
        let (height, east) = ((settings.time_of_day - 6.0) / 12.0 * PI).sin_cos();
        scene.sun.direction = -Vec3::new(east, height * 0.8, height * 0.6);
        scene.sky = Sky::Atmosphere(Atmosphere {
            haze: settings.haze,
            ..Default::default()
        });
        scene.clouds = settings.show_clouds.then_some(settings.clouds);
        scene.exposure = settings.exposure;
        scene.bloom = settings.bloom;
        let health = self.player.entity;
        let health = health.and_then(|entity| engine.world.get::<Health>(entity));
        if let Some(health) = health.filter(|_| !self.player.flying) {
            health.draw(self.player.yaw(), engine.window_size(), &mut scene.canvas);
        }
        if self.menu.is_none() && !self.player.dead {
            draw_crosshair(engine, 1.0 - self.player.aim, &mut scene.canvas);
        }
    }
}

/// Whether the player controls the character, rather than the cursor.
fn is_playing(engine: &Engine) -> bool {
    engine.cursor_captured() || engine.input.device() == InputDevice::Gamepad
}

/// Four lines around the center, so that it stays visible. They disappear while aiming.
fn draw_crosshair(engine: &Engine, visible: f32, canvas: &mut Canvas) {
    if visible < 0.05 {
        return;
    }
    let scale = engine.scale_factor();
    // On whole pixels, so that it looks sharp.
    let center = (engine.window_size() / 2.0).floor();
    let length = (7.0 * scale).round();
    let width = (2.0 * scale).round();
    let away = (6.0 * scale + length / 2.0).round();
    let bars = [Vec2::X, Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y].map(|side| {
        let across = side.yx().abs();
        (center + side * away, side.abs() * length + across * width)
    });
    // The dark outline keeps it visible in front of bright clouds.
    for (place, size) in bars {
        let outline = Rect::centered(place, size + 2.0 * scale.round());
        canvas.rect(outline, Vec4::new(0.0, 0.0, 0.0, 0.35 * visible));
    }
    for (place, size) in bars {
        canvas.rect(
            Rect::centered(place, size),
            Vec4::new(1.0, 1.0, 1.0, visible),
        );
    }
}

/// Loads a model to be shown instead of the usual one.
fn load_exhibit(engine: &mut Engine, path: &Path) -> Result<Exhibit, LoadError> {
    let mut data = load_model(path)?;
    fit(&mut data, 1.0);
    let outline = Shape::ConvexHull(Geometry::from_model(&data));
    let model = Model::upload(&data, &mut engine.renderer);
    let animator = match data.rig.clips.first() {
        Some(clip) => Animator::new(clip.name()),
        None => Animator::default(),
    };
    Ok((ModelRenderer(model), Collider::new(outline), animator))
}

/// Centers a model on the origin and scales it to a given size.
fn fit(model: &mut ModelData, size: f32) {
    if let Some(bounds) = model.bounds() {
        let scale = size / bounds.size().max_element().max(f32::MIN_POSITIVE);
        let scale = Mat4::from_scale(Vec3::splat(scale));
        model.transform(scale * Mat4::from_translation(-bounds.center()));
    }
}

/// Makes the lamps shine according to the settings.
fn update_lamps(engine: &mut Engine, settings: &LampSettings) {
    let Engine {
        world, renderer, ..
    } = engine;
    let mut commands = Commands::new();
    let mut lamps = world.query::<(
        Entity,
        &Lamp,
        &MeshRenderer,
        &mut Transform,
        &mut SoundSource,
    )>();
    for (entity, lamp, mesh, transform, hum) in lamps.iter() {
        let brightness = if settings.on {
            settings.brightness
        } else {
            0.0
        };
        let light = PointLight {
            color: lamp.color * brightness,
            radius: lamp.radius * settings.size,
            shadows: settings.shadows,
            ..Default::default()
        };
        // Usually the same for all of them.
        renderer.update_material(mesh.material, &glow(light.color, light.radius));
        transform.scale = Vec3::splat(light.radius);
        hum.volume = if settings.on { lamp.hum } else { 0.0 };
        commands.insert(entity, Light(light));
    }
    drop(lamps);
    commands.apply(world);
}

/// Makes everyone as strong as the settings say.
fn update_people(engine: &mut Engine, settings: &PeopleSettings) {
    for ragdoll in engine.world.query::<&mut Ragdoll>().iter() {
        ragdoll.strength = settings.strength;
        if settings.unconscious {
            ragdoll.knock_out(f32::INFINITY);
        } else {
            ragdoll.wake_up();
        }
    }
}

/// Looks as bright as the light that a sphere gives off.
fn glow(color: Vec3, radius: f32) -> Material {
    Material {
        emissive: color / (PI * radius * radius),
        ..Material::colored(Vec3::ZERO)
    }
}

impl Sandbox {
    /// Adds what is not in the file. Needed whenever the scene was loaded.
    fn prepare_scene(&mut self, engine: &mut Engine) {
        if let Some(exhibit) = &self.exhibit {
            let entity = systems::find(&engine.world, "exhibit");
            if let Some(entity) = entity {
                let _ = engine.world.insert(entity, exhibit.clone());
            }
        }
        let player = systems::find(&engine.world, "player");
        self.player.enter(engine, player);
        if let Some(player) = player
            && engine.world.get::<Health>(player).is_none()
        {
            let _ = engine.world.insert(player, Health::default());
        }
        self.defeat = None;
        self.bullets.glass.clear(engine);
        for (_, place) in engine.world.query::<(&Enemy, &Transform)>().iter() {
            // They should not have to wait for it later.
            engine.navigation.prepare(place.translation, 16.0);
        }
        update_lamps(engine, &self.settings.lamps);
        if self.settings.people != Settings::default().people {
            update_people(engine, &self.settings.people);
        }
    }

    /// What the enemies attack.
    fn target(&self, engine: &Engine) -> Option<Target> {
        let entity = self.player.entity.filter(|_| self.player.has_hands())?;
        let feet = engine.world.get::<Transform>(entity)?.translation;
        let character = engine.world.get::<CharacterController>(entity)?;
        Some(Target {
            feet,
            eyes: feet + Vec3::Y * character.eye_height(1.0),
            velocity: character.velocity(),
            crouched: character.is_crouched(),
        })
    }

    /// Opens and closes the menu. Returns whether that was so.
    fn update_menu(&mut self, engine: &mut Engine) -> bool {
        let input = &engine.input;
        let start = input.just_pressed(Binding::Gamepad(GamepadButton::Start));
        let escape = input.key_just_pressed(KeyCode::Escape);
        let back = escape || input.just_pressed(Binding::Gamepad(GamepadButton::East));
        let page = match self.menu {
            None if engine.gamepads.was_unplugged() => {
                self.notify("The gamepad was unplugged".into());
                Some(MenuPage::Main)
            }
            None if start || escape => Some(MenuPage::Main),
            Some(_) if start => None,
            Some(MenuPage::Main) if back => None,
            Some(MenuPage::Controls { .. }) if back => Some(MenuPage::Main),
            _ => return false,
        };
        self.set_menu(engine, page);
        true
    }

    fn update_health(&mut self, engine: &mut Engine, dt: f32) {
        let health = self.player.entity;
        let health = health.and_then(|entity| engine.world.get_mut::<Health>(entity));
        let Some(mut health) = health else {
            return;
        };
        if health.was_just_hurt() {
            engine.gamepads.rumble(1.0, 0.4, Duration::from_millis(220));
        }
        health.update(dt);
        if health.is_dead() && !self.player.dead && !self.player.flying {
            self.player.dead = true;
            self.defeat = Some(0.0);
        }
    }

    /// Starts again after the player has died.
    fn update_defeat(&mut self, engine: &mut Engine) {
        let Some(seconds) = &mut self.defeat else {
            return;
        };
        *seconds += engine.time.delta();
        let input = &engine.input;
        let wants = [PlayerAction::Fire, PlayerAction::Jump];
        let wants = wants.map(|action| self.controls.just_pressed(input, action));
        let wants = wants.contains(&true) || input.key_just_pressed(KeyCode::Enter);
        // Not with the last shot.
        if *seconds > 1.0 && wants {
            self.open(engine, self.level);
            self.notice = None;
        }
    }

    /// Replaces the scene.
    fn open(&mut self, engine: &mut Engine, level: Level) {
        match engine.load_scene(level.path()) {
            Ok(scene) => {
                engine.unload_scene(self.scene);
                self.scene = scene;
                self.level = level;
                self.prepare_scene(engine);
                self.notify(format!("Loaded {}", level.name()));
            }
            Err(error) => self.notify(error.to_string()),
        }
    }

    fn save(&mut self, engine: &mut Engine) {
        match engine.save_scene(self.scene, Level::Saved.path()) {
            Ok(()) => self.notify(format!("Saved {}", Level::Saved.name())),
            Err(error) => self.notify(error.to_string()),
        }
    }

    fn notify(&mut self, text: String) {
        self.notice = Some(Notice {
            text,
            remaining: 4.0,
        });
    }

    fn update_notice(&mut self, engine: &mut Engine) {
        if let Some(notice) = &mut self.notice {
            notice.remaining -= engine.time.delta();
        }
        self.notice.take_if(|notice| notice.remaining <= 0.0);

        let reloaded = engine.reloaded().iter().filter_map(|path| path.file_name());
        let reloaded: Vec<_> = reloaded.map(|name| name.to_string_lossy()).collect();
        if !reloaded.is_empty() {
            self.notify(format!("Reloaded {}", reloaded.join(", ")));
            self.prepare_scene(engine);
        }
    }

    fn throw_crate(&self, engine: &mut Engine) {
        let forward = self.player.forward();
        let transform = Transform {
            translation: self.player.position() + forward,
            scale: Vec3::splat(0.4),
            ..Default::default()
        };
        let velocity = Velocity {
            linear: forward * THROW_SPEED,
            angular: Vec3::new(3.0, 5.0, 0.0),
        };
        engine.spawn_prefab(self.scene, "thrown crate", (transform, velocity));
        self.play_throw(engine);
    }

    fn throw_ball(&mut self, engine: &mut Engine) {
        let (prefab, _) = BALLS[self.next_ball];
        self.next_ball = (self.next_ball + 1) % BALLS.len();
        let forward = self.player.forward();
        let transform = Transform::from_translation(self.player.position() + forward);
        let velocity = Velocity {
            linear: forward * THROW_SPEED,
            ..Default::default()
        };
        engine.spawn_prefab(self.scene, prefab, (transform, velocity));
        self.play_throw(engine);
    }

    fn play_throw(&self, engine: &mut Engine) {
        let playback = Playback {
            volume: 0.4,
            ..Default::default()
        };
        engine.audio.play_with(&self.throw_sound, playback);
    }

    /// Empties a bucket of water for as long as the key is held.
    fn splash(&self, engine: &mut Engine) {
        /// In liters per second.
        const FLOW: f32 = 2.5;
        if !self.controls.down(&engine.input, PlayerAction::Water) {
            return;
        }
        let Camera {
            position, rotation, ..
        } = self.player.camera();
        engine.effects.liquid(LiquidBurst {
            liquid: Liquid::water(),
            amount: FLOW * engine.time.delta().min(0.05),
            position: position + rotation * Vec3::new(-0.15, -0.2, -0.55),
            radius: 0.014,
            velocity: rotation * Vec3::new(0.12, 0.7, -4.6),
            spread: 0.08,
        });
        if self
            .controls
            .just_pressed(&engine.input, PlayerAction::Water)
        {
            let playback = Playback {
                volume: 0.5,
                ..Default::default()
            };
            engine.audio.play_with(&self.splash_sound, playback);
        }
    }

    /// Pushes whatever is in the center of the view.
    fn shove(&self, engine: &mut Engine) {
        let forward = self.player.forward();
        let physics = &mut engine.physics;
        let player = self.player.entity;
        let others = |entity| Some(entity) != player;
        if let Some(hit) = physics.raycast_where(self.player.position(), forward, 50.0, others)
            && let Some(mass) = physics.mass(hit.entity)
        {
            let speed = match engine.world.get::<Ragdoll>(hit.entity) {
                Some(_) => SHOVE_PERSON_SPEED,
                None => SHOVE_SPEED,
            };
            physics.apply_impulse_at(hit.entity, forward * mass * speed, hit.point);
        }
    }

    /// Lets something invisible explode in the center of the view.
    fn blast(&mut self, engine: &mut Engine) {
        let (from, forward) = (self.player.position(), self.player.forward());
        let player = self.player.entity;
        let others = |entity| Some(entity) != player;
        let hit = engine.physics.raycast_where(from, forward, 50.0, others);
        let Some(hit) = hit else {
            return;
        };
        systems::blast(engine, hit.point);
        self.bullets.glass.blast(engine, hit.point);
        let playback = Playback {
            speed: 0.35,
            place: Some(Place {
                radius: 3.0,
                ..Place::new(hit.point)
            }),
            ..Default::default()
        };
        engine.audio.play_with(&self.throw_sound, playback);
    }
}

fn main() -> ExitCode {
    let filter = env_logger::Env::default().default_filter_or("warn,l2_engine=info,l2_render=info");
    env_logger::Builder::from_env(filter).init();

    let config = WindowConfig {
        title: "L2-Engine sandbox".into(),
        ..Default::default()
    };
    match l2_engine::run::<Sandbox>(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
