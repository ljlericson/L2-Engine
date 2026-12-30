//! A small scene for trying out engine features.

mod fly_camera;
mod systems;

use fly_camera::FlyCamera;
use l2_engine::{
    Engine, EngineError, Game, KeyCode, MeshRenderer, PreviousTransform, Transform, WindowConfig,
    math::{Quat, Vec2, Vec3},
    render::{MeshData, MeshHandle, Scene},
};
use systems::{Lifetime, Spin, Velocity};

/// Meters per second.
const THROW_SPEED: f32 = 12.0;

struct Sandbox {
    camera: FlyCamera,
    cube: MeshHandle,
}

impl Game for Sandbox {
    fn new(engine: &mut Engine) -> Self {
        let cube = engine.renderer.add_mesh(&MeshData::cube(1.0));
        let ground = engine
            .renderer
            .add_mesh(&MeshData::plane(Vec2::splat(20.0)));
        let world = &mut engine.world;

        world.spawn((
            Transform::default(),
            MeshRenderer {
                mesh: ground,
                color: Vec3::splat(0.25),
            },
        ));

        let center = Transform::from_translation(Vec3::Y * 1.5);
        world.spawn((
            center,
            PreviousTransform(center),
            Spin(Vec3::new(0.7, 1.0, 0.0)),
            MeshRenderer {
                mesh: cube,
                color: Vec3::new(0.9, 0.25, 0.1),
            },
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
                    color: Vec3::new(0.1, 0.35, 0.7),
                },
            ));
        }

        Self {
            camera: FlyCamera::looking_at(Vec3::new(5.0, 4.0, 8.0), Vec3::Y * 0.5),
            cube,
        }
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
            self.throw_cube(engine);
        }
    }

    fn render(&self, _engine: &Engine, scene: &mut Scene) {
        scene.camera = self.camera.camera();
    }
}

impl Sandbox {
    fn throw_cube(&self, engine: &mut Engine) {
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
            MeshRenderer {
                mesh: self.cube,
                color: Vec3::new(0.9, 0.7, 0.1),
            },
        ));
    }
}

fn main() -> Result<(), EngineError> {
    let filter = env_logger::Env::default().default_filter_or("warn,l2_engine=info,l2_render=info");
    env_logger::Builder::from_env(filter).init();

    l2_engine::run::<Sandbox>(WindowConfig {
        title: "L2-Engine sandbox".into(),
        ..Default::default()
    })
}
