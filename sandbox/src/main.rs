//! A small scene for trying out engine features.

mod fly_camera;
mod systems;

use std::{path::PathBuf, process::ExitCode, sync::Arc};

use fly_camera::FlyCamera;
use l2_engine::{
    BoxError, Engine, Game, KeyCode, MeshRenderer, Model, ModelRenderer, PreviousTransform,
    Transform, WindowConfig,
    assets::{ModelData, load_model},
    math::{Mat4, Quat, Vec2, Vec3},
    render::{Material, MeshData, Sampling, Scene},
};
use systems::{Lifetime, Spin, Velocity};

/// Meters per second.
const THROW_SPEED: f32 = 12.0;

const ASSETS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets");

struct Sandbox {
    camera: FlyCamera,
    crate_model: Arc<Model>,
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

        let ground_texture =
            engine.load_texture(format!("{ASSETS}/ground.png"), Sampling::default())?;
        let ground_material = engine
            .renderer
            .add_material(&Material::textured(ground_texture));
        let blue = engine
            .renderer
            .add_material(&Material::colored(Vec3::new(0.1, 0.35, 0.7)));
        let cube = engine.renderer.add_mesh(&MeshData::cube(1.0));
        let ground = engine
            .renderer
            .add_mesh(&MeshData::plane(Vec2::splat(20.0)));
        let world = &mut engine.world;

        world.spawn((
            Transform::default(),
            MeshRenderer {
                mesh: ground,
                material: ground_material,
            },
        ));

        let center = Transform::from_translation(Vec3::Y * 1.2);
        world.spawn((
            center,
            PreviousTransform(center),
            Spin(Vec3::Y * 0.5),
            ModelRenderer(shown),
        ));

        for i in 0..8 {
            let around = i as f32 / 8.0 * std::f32::consts::TAU;
            let height = 0.5 + 0.25 * i as f32;
            world.spawn((
                Transform {
                    translation: Vec3::new(around.cos() * 4.0, height / 2.0, around.sin() * 4.0),
                    rotation: Quat::from_rotation_y(-around),
                    scale: Vec3::new(0.8, height, 0.8),
                },
                MeshRenderer {
                    mesh: cube,
                    material: blue,
                },
            ));
        }

        Ok(Self {
            camera: FlyCamera::looking_at(Vec3::new(5.0, 4.0, 8.0), Vec3::Y * 0.5),
            crate_model,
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
    }

    fn render(&self, _engine: &Engine, scene: &mut Scene) {
        scene.camera = self.camera.camera();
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
