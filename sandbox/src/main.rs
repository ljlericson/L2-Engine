//! A small scene for trying out engine features.

mod fly_camera;

use fly_camera::FlyCamera;
use l2_engine::{
    Engine, EngineError, Game, KeyCode, WindowConfig,
    math::{Mat4, Quat, Vec2, Vec3},
    render::{MeshData, MeshHandle, Scene},
};

/// Radians per second.
const SPIN_SPEED: f32 = 1.0;

struct Sandbox {
    camera: FlyCamera,
    cube: MeshHandle,
    ground: MeshHandle,
    angle: f32,
    previous_angle: f32,
}

impl Game for Sandbox {
    fn new(engine: &mut Engine) -> Self {
        Self {
            camera: FlyCamera::looking_at(Vec3::new(5.0, 4.0, 8.0), Vec3::Y * 0.5),
            cube: engine.renderer.add_mesh(&MeshData::cube(1.0)),
            ground: engine
                .renderer
                .add_mesh(&MeshData::plane(Vec2::splat(20.0))),
            angle: 0.0,
            previous_angle: 0.0,
        }
    }

    fn fixed_update(&mut self, engine: &mut Engine) {
        self.previous_angle = self.angle;
        self.angle += SPIN_SPEED * engine.time.fixed_delta();
    }

    fn update(&mut self, engine: &mut Engine) {
        if engine.input.key_just_pressed(KeyCode::Escape) {
            engine.exit();
        }
        self.camera.update(engine);
    }

    fn render(&self, engine: &Engine, scene: &mut Scene) {
        scene.camera = self.camera.camera();

        scene.draw(self.ground, Mat4::IDENTITY, Vec3::splat(0.25));

        // Blend between the last two simulation steps to hide the fixed rate.
        let alpha = engine.time.alpha();
        let angle = self.previous_angle + (self.angle - self.previous_angle) * alpha;
        scene.draw(
            self.cube,
            Mat4::from_rotation_translation(
                Quat::from_rotation_y(angle) * Quat::from_rotation_x(angle * 0.7),
                Vec3::Y * 1.5,
            ),
            Vec3::new(0.9, 0.25, 0.1),
        );

        for i in 0..8 {
            let around = i as f32 / 8.0 * std::f32::consts::TAU;
            let height = 0.5 + 0.25 * i as f32;
            let position = Vec3::new(around.cos() * 4.0, height / 2.0, around.sin() * 4.0);
            scene.draw(
                self.cube,
                Mat4::from_scale_rotation_translation(
                    Vec3::new(0.8, height, 0.8),
                    Quat::from_rotation_y(-around),
                    position,
                ),
                Vec3::new(0.1, 0.35, 0.7),
            );
        }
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
