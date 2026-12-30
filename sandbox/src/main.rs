//! A small scene for trying out engine features.

mod debug_panel;
mod fly_camera;
mod game_ui;
mod systems;

use std::{
    f32::consts::{PI, TAU},
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
};

use debug_panel::{FrameTime, LampSettings, Settings};
use fly_camera::FlyCamera;
use l2_engine::{
    BoxError, Engine, Game, KeyCode, Light, MeshRenderer, Model, ModelRenderer, MouseButton,
    SoundSource, Transform, WindowConfig,
    assets::{LoadError, ModelData, load_model},
    audio::{Group, Playback, Sound},
    ecs::With,
    egui,
    math::{Mat4, Quat, Vec2, Vec3, Vec4},
    physics::{Collider, Geometry, RigidBody, Shape, Velocity},
    render::{
        Atmosphere, Canvas, ColorSpace, Material, MaterialHandle, MeshData, PointLight, Rect,
        Sampling, Scene, Sky,
    },
    ui::Ui,
};
use systems::{ImpactSound, Lamp, Lifetime, Spin};

/// Meters per second.
const THROW_SPEED: f32 = 14.0;
const SHOVE_SPEED: f32 = 4.0;
/// In meters.
const BALL_RADIUS: f32 = 0.12;

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");

/// Hours per second while an arrow key is held.
const TIME_SPEED: f32 = 2.0;

struct Sounds {
    hit_wood: Sound,
    hit_ball: Sound,
    throw: Sound,
    click: Sound,
    /// Of electricity.
    hum: Sound,
}

impl Sounds {
    fn load(engine: &Engine) -> Result<Self, LoadError> {
        let load = |name| engine.load_sound(format!("{ASSETS}/sounds/{name}.wav"));
        Ok(Self {
            hit_wood: load("hit_wood")?,
            hit_ball: load("hit_ball")?,
            throw: load("throw")?,
            click: load("click")?,
            hum: load("hum")?,
        })
    }

    fn crate_impact(&self) -> ImpactSound {
        ImpactSound {
            sound: self.hit_wood.clone(),
            volume: 1.0,
            speed: 1.0,
        }
    }
}

struct Sandbox {
    sounds: Sounds,
    camera: FlyCamera,
    crate_model: Arc<Model>,
    /// Glowing balls in several colors, thrown in turn.
    balls: Vec<(MeshRenderer, Light)>,
    next_ball: usize,
    lamp_material: MaterialHandle,
    settings: Settings,
    frame_time: FrameTime,
    /// The game stands still while the menu is open.
    menu_open: bool,
}

impl Game for Sandbox {
    fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let crate_path = PathBuf::from(ASSETS).join("crate.glb");
        let crate_model = engine.load_model(&crate_path)?;

        // Show the model named on the command line, or else a crate.
        let shown_path = std::env::args_os().nth(1).map_or(crate_path, PathBuf::from);
        let mut shown = load_model(shown_path)?;
        fit(&mut shown, 2.0);
        let outline = Geometry::from_model(&shown);
        let shown = Arc::new(Model::upload(&shown, &mut engine.renderer));
        engine.world.spawn((
            Transform::from_translation(Vec3::Y * 1.2),
            Spin(Vec3::Y * 0.5),
            RigidBody::kinematic(),
            Collider::new(Shape::ConvexHull(outline)),
            ModelRenderer(shown),
        ));

        let sounds = Sounds::load(engine)?;
        let music = engine.load_music(format!("{ASSETS}/sounds/music.ogg"))?;
        engine.audio.set_group_volume(Group::Music, 0.36);
        engine.audio.play_music(&music, 3.0);

        spawn_ground(engine)?;
        spawn_blocks(engine);
        spawn_material_samples(engine, &sounds);
        spawn_pyramid(engine, &crate_model, &sounds);
        let settings = Settings::default();
        let lamp_material = spawn_lamps(engine, &settings.lamps, &sounds);
        let balls = [
            Vec3::new(25.0, 3.0, 2.0),
            Vec3::new(2.0, 20.0, 5.0),
            Vec3::new(3.0, 7.0, 30.0),
            Vec3::new(20.0, 4.0, 22.0),
        ];
        let balls = balls
            .map(|color| glowing_ball(engine, color, BALL_RADIUS))
            .to_vec();

        Ok(Self {
            sounds,
            camera: FlyCamera::looking_at(Vec3::new(2.0, 2.2, 10.0), Vec3::new(1.0, 1.6, 0.0)),
            crate_model,
            balls,
            next_ball: 0,
            lamp_material,
            settings,
            frame_time: FrameTime::default(),
            menu_open: false,
        })
    }

    fn fixed_update(&mut self, engine: &mut Engine) {
        let dt = engine.time.fixed_delta();
        systems::spin(&engine.world, dt);
        systems::expire(&mut engine.world, dt);
        systems::play_impacts(engine);
    }

    fn update(&mut self, engine: &mut Engine) {
        if engine.input.key_just_pressed(KeyCode::Escape) {
            self.set_menu_open(engine, !self.menu_open);
        }
        if engine.input.key_just_pressed(KeyCode::F1) {
            self.settings.panel_open = !self.settings.panel_open;
        }
        self.frame_time.add(engine.time.delta());
        if self.menu_open {
            return;
        }

        self.camera.update(engine);
        if engine.input.key_just_pressed(KeyCode::Space) {
            self.throw_crate(engine);
        }
        if engine.input.key_just_pressed(KeyCode::KeyF) {
            self.throw_ball(engine);
        }
        if engine.input.mouse_just_pressed(MouseButton::Left) {
            self.shove(engine);
        }

        let dt = engine.time.delta();
        let settings = &mut self.settings;
        let hours = engine.input.axis(KeyCode::ArrowLeft, KeyCode::ArrowRight) * TIME_SPEED * dt;
        settings.time_of_day = (settings.time_of_day + hours).clamp(5.5, 18.5);
        let coverage = engine.input.axis(KeyCode::ArrowDown, KeyCode::ArrowUp) * 0.3 * dt;
        settings.clouds.coverage = (settings.clouds.coverage + coverage).clamp(0.0, 1.0);
    }

    fn ui(&mut self, engine: &mut Engine, ui: &mut Ui) {
        if self.menu_open {
            self.show_menu(engine, ui);
        } else {
            self.show_hud(ui);
        }
    }

    fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        let lamps = self.settings.lamps;
        if self.settings.panel_open {
            self.show_panel(engine, ui.ctx());
        }
        if self.settings.lamps != lamps {
            update_lamps(engine, self.lamp_material, &self.settings.lamps);
        }
    }

    fn render(&self, engine: &Engine, scene: &mut Scene) {
        let settings = &self.settings;
        scene.camera = self.camera.camera();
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
        if !self.menu_open {
            draw_crosshair(engine, &mut scene.canvas);
        }
    }
}

/// Marks what a click shoves.
fn draw_crosshair(engine: &Engine, canvas: &mut Canvas) {
    let scale = engine.scale_factor();
    // On whole pixels, so that it looks sharp.
    let center = (engine.window_size() / 2.0).floor();
    let length = (12.0 * scale).round();
    let width = (2.0 * scale).round();
    let outline = Vec2::splat(2.0 * scale.round());
    let bars = [Vec2::new(length, width), Vec2::new(width, length)];
    // The dark outline keeps it visible in front of bright clouds.
    for bar in bars {
        let bar = Rect::centered(center, bar + outline);
        canvas.rect(bar, Vec4::new(0.0, 0.0, 0.0, 0.4));
    }
    for bar in bars {
        canvas.rect(Rect::centered(center, bar), Vec4::ONE);
    }
}

fn spawn_ground(engine: &mut Engine) -> Result<(), BoxError> {
    let texture = engine.load_texture(
        format!("{ASSETS}/ground.png"),
        ColorSpace::Srgb,
        Sampling::default(),
    )?;
    let material = engine.renderer.add_material(&Material {
        roughness: 0.95,
        ..Material::textured(texture)
    });
    let mesh = engine
        .renderer
        .add_mesh(&MeshData::plane(Vec2::splat(400.0)));
    engine.world.spawn((
        Transform::default(),
        Collider::new(Shape::HalfSpace),
        MeshRenderer { mesh, material },
    ));
    Ok(())
}

/// A ring of blocks of increasing height.
fn spawn_blocks(engine: &mut Engine) {
    let mesh = engine.renderer.add_mesh(&MeshData::cube(1.0));
    let material = engine
        .renderer
        .add_material(&Material::colored(Vec3::new(0.1, 0.3, 0.6)));
    for i in 0..8 {
        let around = i as f32 / 8.0 * TAU;
        let height = 0.5 + 0.5 * i as f32;
        engine.world.spawn((
            Transform {
                translation: Vec3::new(around.cos() * 5.0, height / 2.0, around.sin() * 5.0),
                rotation: Quat::from_rotation_y(-around),
                scale: Vec3::new(0.8, height, 0.8),
            },
            Collider::cuboid(Vec3::ONE),
            MeshRenderer { mesh, material },
        ));
    }
}

/// Two rows of spheres, plastic and gold, from polished to matte. They roll away
/// when something hits them.
fn spawn_material_samples(engine: &mut Engine, sounds: &Sounds) {
    let mesh = engine.renderer.add_mesh(&MeshData::sphere(0.35));
    let rows = [
        (0.0, Vec3::new(0.7, 0.06, 0.04)),
        (1.0, Vec3::new(1.0, 0.77, 0.34)),
    ];
    for (row, (metallic, color)) in rows.into_iter().enumerate() {
        for i in 0..6 {
            let material = engine.renderer.add_material(&Material {
                metallic,
                roughness: i as f32 / 5.0,
                ..Material::colored(color)
            });
            let position = Vec3::new(i as f32 * 0.9 - 2.25, 0.35, 3.0 - row as f32 * 0.9);
            engine.world.spawn((
                Transform::from_translation(position),
                Collider::sphere(0.35),
                RigidBody {
                    angular_damping: 0.5,
                    ..RigidBody::dynamic()
                },
                MeshRenderer { mesh, material },
                ImpactSound {
                    sound: sounds.hit_ball.clone(),
                    volume: 0.7,
                    speed: 0.7,
                },
            ));
        }
    }
}

/// A sphere that looks as bright as the light it gives off.
fn glowing_ball(engine: &mut Engine, color: Vec3, radius: f32) -> (MeshRenderer, Light) {
    let mesh = engine.renderer.add_mesh(&MeshData::sphere(radius));
    let material = engine.renderer.add_material(&glow(color, radius));
    let light = Light(PointLight {
        color,
        radius,
        ..Default::default()
    });
    (MeshRenderer { mesh, material }, light)
}

/// The material of a glowing ball.
fn glow(color: Vec3, radius: f32) -> Material {
    Material {
        emissive: color / (PI * radius * radius),
        ..Material::colored(Vec3::ZERO)
    }
}

/// Warm lamps above every other block. Returns the material they share.
fn spawn_lamps(engine: &mut Engine, settings: &LampSettings, sounds: &Sounds) -> MaterialHandle {
    let mesh = engine.renderer.add_mesh(&MeshData::sphere(1.0));
    let material = engine.renderer.add_material(&Material::default());
    let renderer = MeshRenderer { mesh, material };
    let hum = SoundSource {
        radius: 0.4,
        range: 12.0,
        ..SoundSource::new(sounds.hum.clone())
    };
    for i in (1..8).step_by(2) {
        let around = i as f32 / 8.0 * TAU;
        let height = 0.5 + 0.5 * i as f32;
        let position = Vec3::new(around.cos() * 5.0, height + 0.4, around.sin() * 5.0);
        let transform = Transform::from_translation(position);
        engine
            .world
            .spawn((transform, Lamp, renderer, Light::default(), hum.clone()));
    }
    update_lamps(engine, material, settings);
    material
}

fn update_lamps(engine: &mut Engine, material: MaterialHandle, settings: &LampSettings) {
    let brightness = if settings.on {
        settings.brightness
    } else {
        0.0
    };
    let light = PointLight {
        color: Vec3::new(20.0, 11.0, 4.5) * brightness,
        radius: settings.radius,
        shadows: settings.shadows,
        ..Default::default()
    };
    engine
        .renderer
        .update_material(material, &glow(light.color, light.radius));
    let mut lamps = engine
        .world
        .query_filtered::<(&mut Light, &mut Transform, &mut SoundSource), With<Lamp>>();
    for (lamp, transform, hum) in lamps.iter() {
        lamp.0 = light;
        transform.scale = Vec3::splat(light.radius);
        hum.volume = if settings.on { 0.5 } else { 0.0 };
    }
}

/// Crates to knock over.
fn spawn_pyramid(engine: &mut Engine, model: &Arc<Model>, sounds: &Sounds) {
    const SIZE: f32 = 0.5;
    const ROWS: usize = 6;
    for row in 0..ROWS {
        let count = ROWS - row;
        for i in 0..count {
            let x = (i as f32 - (count - 1) as f32 / 2.0) * SIZE * 1.1;
            let y = (row as f32 + 0.5) * SIZE;
            engine.world.spawn((
                Transform {
                    translation: Vec3::new(7.5 + x, y, 1.0),
                    scale: Vec3::splat(SIZE),
                    ..Default::default()
                },
                Collider::cuboid(Vec3::ONE),
                RigidBody::dynamic(),
                ModelRenderer(model.clone()),
                sounds.crate_impact(),
            ));
        }
    }
}

impl Sandbox {
    fn throw_crate(&self, engine: &mut Engine) {
        let forward = self.camera.forward();
        engine.world.spawn((
            Transform {
                translation: self.camera.position() + forward,
                scale: Vec3::splat(0.4),
                ..Default::default()
            },
            // Heavy enough to knock over the pyramid.
            Collider {
                density: 3000.0,
                ..Collider::cuboid(Vec3::ONE)
            },
            RigidBody::dynamic(),
            Velocity {
                linear: forward * THROW_SPEED,
                angular: Vec3::new(3.0, 5.0, 0.0),
            },
            Lifetime(30.0),
            ModelRenderer(self.crate_model.clone()),
            ImpactSound {
                speed: 1.2,
                ..self.sounds.crate_impact()
            },
        ));
        self.play_throw(engine);
    }

    fn throw_ball(&mut self, engine: &mut Engine) {
        let (mesh, light) = self.balls[self.next_ball];
        self.next_ball = (self.next_ball + 1) % self.balls.len();
        let forward = self.camera.forward();
        engine.world.spawn((
            Transform::from_translation(self.camera.position() + forward),
            Collider {
                bounciness: 0.8,
                ..Collider::sphere(BALL_RADIUS)
            },
            RigidBody {
                angular_damping: 0.5,
                ..RigidBody::dynamic()
            },
            Velocity {
                linear: forward * THROW_SPEED,
                ..Default::default()
            },
            Lifetime(30.0),
            (mesh, light),
            ImpactSound {
                sound: self.sounds.hit_ball.clone(),
                volume: 0.8,
                speed: 1.3,
            },
            // Quiet, but it can be followed with closed eyes.
            SoundSource {
                volume: 0.3,
                speed: 2.0,
                radius: 0.4,
                range: 12.0,
                ..SoundSource::new(self.sounds.hum.clone())
            },
        ));
        self.play_throw(engine);
    }

    fn play_throw(&self, engine: &mut Engine) {
        let playback = Playback {
            volume: 0.4,
            ..Default::default()
        };
        engine.audio.play_with(&self.sounds.throw, playback);
    }

    /// Pushes whatever is in the center of the view.
    fn shove(&self, engine: &mut Engine) {
        let forward = self.camera.forward();
        let physics = &mut engine.physics;
        if let Some(hit) = physics.raycast(self.camera.position(), forward, 50.0)
            && let Some(mass) = physics.mass(hit.entity)
        {
            physics.apply_impulse_at(hit.entity, forward * mass * SHOVE_SPEED, hit.point);
        }
    }
}

/// Centers a model on the origin and scales it to a given size.
fn fit(model: &mut ModelData, size: f32) {
    if let Some(bounds) = model.bounds() {
        let scale = size / bounds.size().max_element().max(f32::MIN_POSITIVE);
        let scale = Mat4::from_scale(Vec3::splat(scale));
        model.transform(scale * Mat4::from_translation(-bounds.center()));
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
