//! A small scene for trying out engine features.

mod fly_camera;
mod systems;

use std::{
    f32::consts::{PI, TAU},
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
};

use fly_camera::FlyCamera;
use l2_engine::{
    BoxError, Engine, Game, KeyCode, MeshRenderer, Model, ModelRenderer, PreviousTransform,
    Transform, WindowConfig,
    assets::{ModelData, load_model},
    math::{Mat4, Quat, Vec2, Vec3},
    render::{Clouds, ColorSpace, Material, MeshData, Sampling, Scene},
};
use systems::{Lifetime, Spin, Velocity};

/// Meters per second.
const THROW_SPEED: f32 = 12.0;

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");

/// Hours per second while an arrow key is held.
const TIME_SPEED: f32 = 2.0;

struct Sandbox {
    camera: FlyCamera,
    crate_model: Arc<Model>,
    /// In hours. The sun rises at 6 and sets at 18.
    time_of_day: f32,
    cloud_coverage: f32,
}

impl Game for Sandbox {
    fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let crate_path = PathBuf::from(ASSETS).join("crate.glb");
        let crate_model = engine.load_model(&crate_path)?;

        // Show the model named on the command line, or else a crate.
        let shown_path = std::env::args_os().nth(1).map_or(crate_path, PathBuf::from);
        let mut shown = load_model(shown_path)?;
        fit(&mut shown, 2.0);
        let shown = Arc::new(Model::upload(&shown, &mut engine.renderer));
        let center = Transform::from_translation(Vec3::Y * 1.2);
        engine.world.spawn((
            center,
            PreviousTransform(center),
            Spin(Vec3::Y * 0.5),
            ModelRenderer(shown),
        ));

        spawn_ground(engine)?;
        spawn_blocks(engine);
        spawn_material_samples(engine);

        Ok(Self {
            camera: FlyCamera::looking_at(Vec3::new(4.0, 2.2, 9.0), Vec3::new(0.0, 1.9, 0.0)),
            crate_model,
            time_of_day: 9.5,
            cloud_coverage: Clouds::default().coverage,
        })
    }

    fn fixed_update(&mut self, engine: &mut Engine) {
        let dt = engine.time.fixed_delta();
        systems::spin(&engine.world, dt);
        systems::fall_and_bounce(&engine.world, dt);
        systems::expire(&mut engine.world, dt);
    }

    fn update(&mut self, engine: &mut Engine) {
        if engine.input.key_just_pressed(KeyCode::Escape) {
            engine.exit();
        }
        self.camera.update(engine);
        if engine.input.key_just_pressed(KeyCode::Space) {
            self.throw_crate(engine);
        }

        let dt = engine.time.delta();
        let hours = engine.input.axis(KeyCode::ArrowLeft, KeyCode::ArrowRight) * TIME_SPEED * dt;
        self.time_of_day = (self.time_of_day + hours).clamp(5.5, 18.5);
        let coverage = engine.input.axis(KeyCode::ArrowDown, KeyCode::ArrowUp) * 0.3 * dt;
        self.cloud_coverage = (self.cloud_coverage + coverage).clamp(0.0, 1.0);
    }

    fn render(&self, _engine: &Engine, scene: &mut Scene) {
        scene.camera = self.camera.camera();
        // The sun rises in the east (+X) and passes through the south (+Z).
        let (height, east) = ((self.time_of_day - 6.0) / 12.0 * PI).sin_cos();
        scene.sun.direction = -Vec3::new(east, height * 0.8, height * 0.6);
        scene.clouds = Some(Clouds {
            coverage: self.cloud_coverage,
            ..Default::default()
        });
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
    engine
        .world
        .spawn((Transform::default(), MeshRenderer { mesh, material }));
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
            MeshRenderer { mesh, material },
        ));
    }
}

/// Two rows of spheres, plastic and gold, from polished to matte.
fn spawn_material_samples(engine: &mut Engine) {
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
                MeshRenderer { mesh, material },
            ));
        }
    }
}

impl Sandbox {
    fn throw_crate(&self, engine: &mut Engine) {
        let forward = self.camera.forward();
        let start = Transform {
            translation: self.camera.position() + forward,
            scale: Vec3::splat(0.4),
            ..Default::default()
        };
        engine.world.spawn((
            start,
            PreviousTransform(start),
            Velocity(forward * THROW_SPEED),
            Spin(Vec3::new(3.0, 5.0, 0.0)),
            Lifetime(5.0),
            ModelRenderer(self.crate_model.clone()),
        ));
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
