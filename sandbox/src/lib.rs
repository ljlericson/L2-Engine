//! A small scene for trying out engine features.

mod actions;
mod bullets;
mod controls_menu;
mod crash_menu;
mod debug_panel;
mod editing;
mod enemies;
mod game_ui;
mod glass;
mod health;
mod online;
mod online_menu;
mod people;
mod pistol;
mod player;
mod preferences;
mod random;
mod saves;
mod systems;

use std::{collections::BTreeMap, f32::consts::PI, path::Path, process::ExitCode, time::Duration};

use actions::PlayerAction;
use bullets::Bullets;
use debug_panel::{LampSettings, PeopleSettings, Settings};
use enemies::{Enemies, Enemy};
use game_ui::MenuPage;
use health::Health;
use l2_engine::{
    Binding, BoxError, Engine, Game, GamepadButton, InputDevice, KeyCode, Light, MeshRenderer,
    Model, ModelRenderer, MouseButton, Preload, SoundSource, Transform, WindowConfig,
    animation::Animator,
    assets::{LoadError, ModelData, load_model},
    audio::{Place, Playback, Sound},
    controls::{Action, Controls},
    crash,
    ecs::{Commands, Entity},
    editor::Editor,
    egui,
    files::GameFiles,
    game_files,
    math::{Mat4, Vec2, Vec2Swizzles, Vec3, Vec4},
    multiplayer::To,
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
use online::{DEFEAT_PAUSE, News, Online, Thrown, Wish, tell};
use people::Avatar;
use pistol::Pistol;
use player::Player;
use preferences::{Preferences, ViewPreferences};
use saves::{Level, Opening, Slot};
use systems::Lamp;

/// Meters per second.
const THROW_SPEED: f32 = 14.0;
const SHOVE_SPEED: f32 = 4.0;
/// People are pushed as hard as another person can.
const SHOVE_PERSON_SPEED: f32 = 1.7;

/// Seconds until the loading screen has faded away.
const COVER_FADE: f32 = 0.5;

/// Hours per second while an arrow key is held.
const TIME_SPEED: f32 = 2.0;

/// The balls to throw, in turn: their prefabs, and roughly what they look like.
const BALLS: [(&str, Vec3); 4] = [
    ("red ball", Vec3::new(1.0, 0.12, 0.08)),
    ("green ball", Vec3::new(0.1, 1.0, 0.25)),
    ("blue ball", Vec3::new(0.1, 0.23, 1.0)),
    ("violet ball", Vec3::new(0.9, 0.18, 1.0)),
];

/// The sandbox, or what is shown until its files are loaded.
enum App {
    Loading(Preload),
    Playing(Box<Sandbox>),
}

struct Sandbox {
    level: Level,
    scene: SceneId,
    /// What replaces the scene when it is loaded.
    opening: Option<Opening>,
    /// Replaces the game while the level is being changed.
    editor: Option<Editor>,
    /// How opaque the loading screen is.
    cover: f32,
    /// What the menu says about saved games.
    slots: Vec<Slot>,
    /// What the player calls them.
    save_names: BTreeMap<u8, String>,
    /// Seconds that were spent in this game.
    played: f64,
    /// The model named on the command line, instead of what the scene shows.
    exhibit: Option<Exhibit>,
    throw_sound: Sound,
    click_sound: Sound,
    splash_sound: Sound,
    player: Player,
    pistol: Pistol,
    bullets: Bullets,
    enemies: Enemies,
    online: Online,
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
    /// What the player should know about the last time.
    crash: Option<crash::Report>,
    notice: Option<Notice>,
}

type Exhibit = (ModelRenderer, Collider, Animator);

/// A short message that disappears by itself.
struct Notice {
    text: String,
    /// Seconds.
    remaining: f32,
}

impl Game for App {
    fn register(engine: &mut Engine) {
        systems::register(engine);
    }

    fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        engine.renderer.prepare_liquids();
        let files = saves::first_files(engine);
        Ok(Self::Loading(engine.preload(files)))
    }

    fn fixed_update(&mut self, engine: &mut Engine) {
        if let Self::Playing(sandbox) = self {
            sandbox.fixed_update(engine);
        }
    }

    fn update(&mut self, engine: &mut Engine) {
        match self {
            Self::Playing(sandbox) => sandbox.update(engine),
            Self::Loading(preload) if preload.is_finished() => match Sandbox::new(engine) {
                Ok(sandbox) => *self = Self::Playing(sandbox.into()),
                Err(error) => engine.fail(error),
            },
            Self::Loading(_) => {}
        }
    }

    fn ui(&mut self, engine: &mut Engine, ui: &mut Ui) {
        match self {
            Self::Playing(sandbox) => sandbox.ui(engine, ui),
            Self::Loading(preload) => saves::show_cover(ui, 1.0, Some(preload.progress())),
        }
    }

    fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        if let Self::Playing(sandbox) = self {
            sandbox.debug_ui(engine, ui);
        }
    }

    fn render(&self, engine: &Engine, scene: &mut Scene) {
        if let Self::Playing(sandbox) = self {
            sandbox.render(engine, scene);
        }
    }

    fn keep(&mut self, engine: &mut Engine) -> Result<(), BoxError> {
        match self {
            Self::Playing(sandbox) => sandbox.keep(engine),
            Self::Loading(_) => Err("it is still loading".into()),
        }
    }
}

impl Sandbox {
    fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let exhibit = match std::env::args_os().nth(1) {
            Some(path) => Some(load_exhibit(engine, path.as_ref())?),
            None => None,
        };
        let (level, scene, progress) = saves::first_scene(engine)?;

        let music = engine.load_music(engine.files.asset("music.ogg"))?;
        engine.audio.play_music(&music, 3.0);

        let mut step = |i| engine.load_sound(engine.files.asset(format!("sounds/step_{i}.wav")));
        let steps = [step(1)?, step(2)?, step(3)?];
        let mut sandbox = Self {
            level,
            scene,
            opening: None,
            editor: None,
            cover: 1.0,
            slots: Vec::new(),
            save_names: BTreeMap::new(),
            played: 0.0,
            exhibit,
            throw_sound: engine.load_sound(engine.files.asset("sounds/throw.wav"))?,
            click_sound: engine.load_sound(engine.files.asset("sounds/click.wav"))?,
            splash_sound: engine.load_sound(engine.files.asset("sounds/splash.wav"))?,
            player: Player::new(steps),
            pistol: Pistol::new(engine)?,
            bullets: Bullets::new(engine)?,
            enemies: Enemies::new(),
            online: Online::default(),
            defeat: None,
            next_ball: 0,
            settings: Settings::default(),
            controls: Controls::default(),
            view: ViewPreferences::default(),
            usual_quality: engine.renderer.quality(),
            saved: Preferences::default(),
            save_in: 0.0,
            menu: None,
            crash: None,
            notice: None,
        };
        sandbox.load_preferences(engine);
        sandbox.prepare_scene(engine);
        sandbox.restore(&progress);
        engine.set_cursor_captured(false);
        sandbox.look_for_crashes(engine);
        Ok(sandbox)
    }

    fn fixed_update(&mut self, engine: &mut Engine) {
        let dt = engine.time.fixed_delta();
        // Guests only do what does not matter for others.
        let decides = !engine.multiplayer.is_guest();
        if decides {
            systems::spin(&engine.world, dt);
            systems::fly(&engine.world, dt);
            let mut visitors = vec![self.player.position()];
            visitors.extend(self.targets(engine).iter().map(|target| target.eyes));
            systems::stroll(&engine.world, &visitors, dt);
        }
        bullets::bleed(&engine.world, dt);
        {
            let _scope = profiler::scope("player");
            self.player.fixed_update(engine);
        }
        if engine.multiplayer.is_host() {
            self.update_bodies(engine, dt);
        }
        if decides {
            let _scope = profiler::scope("enemies");
            let mut targets = self.targets(engine);
            targets.retain(|_| self.settings.enemies);
            self.enemies
                .update(engine, self.scene, &targets, &mut self.bullets);
        }
        self.update_health(engine, dt);
        self.bullets.glass.update(engine, self.scene);
        systems::expire(&mut engine.world, dt);
        systems::play_impacts(engine);
        if decides {
            let own = self.player.entity;
            systems::play_footsteps(engine, self.player.steps(), own);
        } else {
            self.play_guessed_footsteps(engine);
        }
    }

    fn update(&mut self, engine: &mut Engine) {
        if engine.input.key_just_pressed(KeyCode::F11) {
            engine.set_fullscreen(!engine.fullscreen());
        }
        self.update_preferences(engine);
        self.update_online(engine);
        if self.update_opening(engine) {
            return;
        }
        if self.update_editor(engine) {
            self.update_notice(engine);
            return;
        }
        self.cover -= engine.time.delta().min(0.05) / COVER_FADE;
        if self.menu.is_none() {
            self.played += f64::from(engine.time.delta());
        }
        if self.update_menu(engine) {
            // What was pressed for this does nothing else.
            return;
        }
        if engine.input.key_just_pressed(KeyCode::F2) && !engine.files.is_installed() {
            self.open_editor(engine);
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
            self.save(engine, Level::QUICK);
        }
        if engine.input.key_just_pressed(KeyCode::F9) {
            self.open(engine, Level::QUICK);
            return;
        }
        // Others do not wait until the menu is closed.
        let is_online = engine.multiplayer.is_online() && !engine.multiplayer.is_joining();
        if self.menu.is_some() && !is_online {
            return;
        }

        let active = self.menu.is_none() && !self.online.is_writing();
        let playing = is_playing(engine) && active;
        let aiming = self.controls.down(&engine.input, PlayerAction::Aim);
        let aiming = aiming && playing && !self.pistol.is_reloading();
        self.player
            .update(engine, &self.controls, &self.view, aiming, active);
        self.pistol.update(
            engine,
            self.scene,
            &mut self.player,
            &self.controls,
            &mut self.bullets,
            playing,
        );
        if !active {
            return;
        }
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
                PlayerAction::ThrowCrate => self.wish_throw(engine, Thrown::Crate),
                PlayerAction::ThrowBall => {
                    let ball = self.thrown();
                    self.wish_throw(engine, ball);
                }
                PlayerAction::Shove => self.wish_shove(engine),
                PlayerAction::Blast => self.wish_blast(engine),
                PlayerAction::Fly if engine.multiplayer.is_guest() => {
                    self.notify("Only the host can fly".into());
                }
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
        if self.editor.is_some() {
            self.show_messages(engine, ui);
            return;
        }
        match self.menu {
            Some(MenuPage::Main) => self.show_menu(engine, ui),
            Some(MenuPage::Controls { .. }) => self.show_controls(engine, ui),
            Some(MenuPage::Saves) => self.show_saves(engine, ui),
            Some(MenuPage::Online) => self.show_online(engine, ui),
            Some(MenuPage::Crash) => self.show_crash(engine, ui),
            None => {
                let is_online = engine.multiplayer.is_online();
                if is_online {
                    self.show_names(engine, ui);
                }
                self.show_hud(engine, ui);
                if is_online {
                    self.show_chat(engine, ui);
                }
            }
        }
        self.show_cover(ui);
        self.show_messages(engine, ui);
    }

    fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        if let Some(editor) = &mut self.editor {
            editor.ui(engine, ui);
            return;
        }
        let Settings { lamps, people, .. } = self.settings;
        if self.settings.show_thoughts && !engine.multiplayer.is_guest() {
            self.show_thoughts(engine, ui.ctx());
        }
        if self.settings.panel_open {
            self.show_panel(engine, ui.ctx());
        }
        if self.settings.lamps != lamps {
            update_lamps(engine, &self.settings.lamps);
        }
        if self.settings.people != people && !engine.multiplayer.is_guest() {
            update_people(engine, &self.settings.people);
        }
    }

    fn render(&self, engine: &Engine, scene: &mut Scene) {
        let settings = &self.settings;
        let camera = self.editor.as_ref().map(Editor::camera);
        scene.camera = camera.unwrap_or_else(|| self.player.camera());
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
        if self.editor.is_some() {
            return;
        }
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
    let mut people = engine.world.query::<(&mut Ragdoll, Option<&Avatar>)>();
    // Players have their health instead.
    let people = people.iter().filter(|(_, avatar)| avatar.is_none());
    for (ragdoll, _) in people {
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
        // In a game with others, the host gives everyone a body.
        let has_body = self.player.entity.is_some_and(|entity| {
            engine.multiplayer.is_host() && engine.world.get::<Avatar>(entity).is_some()
        });
        if !engine.multiplayer.is_guest() {
            let player = systems::find(&engine.world, "player");
            if let Some(player) = player.filter(|_| has_body) {
                let _ = engine.world.despawn(player);
            } else {
                self.player.enter(engine, player);
                self.defeat = None;
            }
            if let Some(player) = player
                && engine.world.get::<Health>(player).is_none()
            {
                let _ = engine.world.insert(player, Health::default());
            }
        }
        self.bullets.restore(engine);
        for (_, place) in engine.world.query::<(&Enemy, &Transform)>().iter() {
            // They should not have to wait for it later.
            engine.navigation.prepare(place.translation, 16.0);
        }
        update_lamps(engine, &self.settings.lamps);
        let is_usual = self.settings.people == Settings::default().people;
        if !is_usual && !engine.multiplayer.is_guest() {
            update_people(engine, &self.settings.people);
        }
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
            Some(MenuPage::Main | MenuPage::Crash) if back => None,
            Some(MenuPage::Controls { .. } | MenuPage::Saves | MenuPage::Online) if back => {
                Some(MenuPage::Main)
            }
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
        if *seconds < DEFEAT_PAUSE || !wants {
            return;
        }
        if engine.multiplayer.is_online() {
            self.wish_return(engine);
        } else {
            self.open(engine, self.level);
            self.notice = None;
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

        if engine.has_new_code() {
            self.notify("The game has new code".into());
        }
        let reloaded = engine.reloaded().iter().filter_map(|path| path.file_name());
        let reloaded: Vec<_> = reloaded.map(|name| name.to_string_lossy()).collect();
        if !reloaded.is_empty() {
            self.notify(format!("Reloaded {}", reloaded.join(", ")));
            self.prepare_scene(engine);
        }
    }

    /// Throws something, or lets the host do it.
    fn wish_throw(&mut self, engine: &mut Engine, what: Thrown) {
        let (from, direction) = (self.player.position(), self.player.forward());
        if engine.multiplayer.is_guest() {
            let wish = Wish::Throw {
                what,
                from,
                direction,
            };
            engine.multiplayer.send(To::Host, &wish);
        } else {
            self.throw(engine, what, from, direction);
            tell(engine, &News::Threw(from));
        }
        self.play_throw(engine, None);
    }

    fn throw(&self, engine: &mut Engine, what: Thrown, from: Vec3, direction: Vec3) {
        let (prefab, scale, angular) = match what {
            Thrown::Crate => ("thrown crate", 0.4, Vec3::new(3.0, 5.0, 0.0)),
            Thrown::Ball(i) => (BALLS[usize::from(i) % BALLS.len()].0, 1.0, Vec3::ZERO),
        };
        let transform = Transform {
            translation: from + direction,
            scale: Vec3::splat(scale),
            ..Default::default()
        };
        let velocity = Velocity {
            linear: direction * THROW_SPEED,
            angular,
        };
        engine.spawn_prefab(self.scene, prefab, (transform, velocity));
    }

    /// Without a place, it is the player on this computer who throws.
    fn play_throw(&self, engine: &mut Engine, place: Option<Vec3>) {
        let playback = Playback {
            volume: 0.4,
            place: place.map(Place::new),
            ..Default::default()
        };
        engine.audio.play_with(&self.throw_sound, playback);
    }

    /// Empties a bucket of water for as long as the key is held.
    fn splash(&mut self, engine: &mut Engine) {
        if !self.controls.down(&engine.input, PlayerAction::Water) {
            return;
        }
        let Camera {
            position, rotation, ..
        } = self.player.camera();
        let position = position + rotation * Vec3::new(-0.15, -0.2, -0.55);
        let velocity = rotation * Vec3::new(0.12, 0.7, -4.6);
        let time = engine.time.delta().min(0.05);
        self.pour(engine, position, velocity, time);
        let first = self
            .controls
            .just_pressed(&engine.input, PlayerAction::Water);
        if first {
            self.play_splash(engine, None);
        }
        self.tell_pour(engine, position, velocity, first);
    }

    /// The water of some seconds.
    fn pour(&self, engine: &mut Engine, position: Vec3, velocity: Vec3, time: f32) {
        /// In liters per second.
        const FLOW: f32 = 2.5;
        engine.effects.liquid(LiquidBurst {
            liquid: Liquid::water(),
            amount: FLOW * time,
            position,
            radius: 0.014,
            velocity,
            spread: 0.08,
        });
    }

    fn play_splash(&self, engine: &mut Engine, place: Option<Vec3>) {
        let playback = Playback {
            volume: 0.5,
            place: place.map(Place::new),
            ..Default::default()
        };
        engine.audio.play_with(&self.splash_sound, playback);
    }

    fn wish_shove(&self, engine: &mut Engine) {
        let (from, direction) = (self.player.position(), self.player.forward());
        if engine.multiplayer.is_guest() {
            let wish = Wish::Shove { from, direction };
            engine.multiplayer.send(To::Host, &wish);
        } else {
            self.shove(engine, self.player.entity, from, direction, 0.0);
        }
    }

    /// Pushes whatever is in the center of someone's view.
    fn shove(
        &self,
        engine: &mut Engine,
        player: Option<Entity>,
        from: Vec3,
        direction: Vec3,
        delay: f32,
    ) {
        let physics = &mut engine.physics;
        let others = |entity| Some(entity) != player;
        if let Some(hit) = physics.raycast_delayed(from, direction, 50.0, delay, others)
            && let Some(mass) = physics.mass(hit.entity)
        {
            let speed = match engine.world.get::<Ragdoll>(hit.entity) {
                Some(_) => SHOVE_PERSON_SPEED,
                None => SHOVE_SPEED,
            };
            physics.apply_impulse_at(hit.entity, direction * mass * speed, hit.point);
        }
    }

    fn wish_blast(&mut self, engine: &mut Engine) {
        let (from, direction) = (self.player.position(), self.player.forward());
        if engine.multiplayer.is_guest() {
            let wish = Wish::Blast { from, direction };
            engine.multiplayer.send(To::Host, &wish);
        } else {
            self.blast(engine, self.player.entity, from, direction);
        }
    }

    /// Lets something invisible explode in the center of someone's view.
    fn blast(&mut self, engine: &mut Engine, player: Option<Entity>, from: Vec3, direction: Vec3) {
        let others = |entity| Some(entity) != player;
        let hit = engine.physics.raycast_where(from, direction, 50.0, others);
        let Some(hit) = hit else {
            return;
        };
        tell(engine, &News::Blast(hit.point));
        self.show_blast(engine, hit.point);
        self.bullets.glass.blast(engine, self.scene, hit.point);
    }

    /// Everything about an explosion that is not decided by the host alone.
    fn show_blast(&self, engine: &mut Engine, center: Vec3) {
        systems::blast(engine, center);
        let playback = Playback {
            speed: 0.35,
            place: Some(Place {
                radius: 3.0,
                ..Place::new(center)
            }),
            ..Default::default()
        };
        engine.audio.play_with(&self.throw_sound, playback);
    }
}

/// Players do not see a terminal, so there is a file for them instead.
fn start_log(files: &GameFiles) {
    let filter = env_logger::Env::default().default_filter_or("warn,l2_engine=info,l2_render=info");
    let mut log = env_logger::Builder::from_env(filter);
    if files.is_installed() {
        let path = files.user("log.txt");
        let _ = path.parent().map(std::fs::create_dir_all);
        if let Ok(file) = std::fs::File::create(path) {
            log.target(env_logger::Target::Pipe(Box::new(file)));
        }
    }
    let log = log.build();
    let level = log.filter();
    // Crash reports contain the latest messages.
    let _ = crash::record(log, level);
}

l2_engine::live!(App, main);

pub fn main() -> ExitCode {
    let files = game_files!("l2-sandbox");
    start_log(&files);
    let config = WindowConfig {
        title: "L2-Engine sandbox".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        fullscreen: preferences::starts_in_fullscreen(&files),
        files,
        ..Default::default()
    };
    match l2_engine::run::<App>(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error}");
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
