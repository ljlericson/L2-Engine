use glam::{Mat4, Vec3};

use crate::{Camera, MaterialHandle, MeshHandle};

/// A light infinitely far away, such as the sun.
#[derive(Clone, Copy, Debug)]
pub struct DirectionalLight {
    /// The direction the light travels in. Need not be normalized.
    pub direction: Vec3,
    pub color: Vec3,
}

/// One object to draw.
#[derive(Clone, Copy, Debug)]
pub struct MeshInstance {
    pub mesh: MeshHandle,
    pub material: MaterialHandle,
    pub transform: Mat4,
}

/// Everything the renderer needs to draw one frame.
#[derive(Clone, Debug)]
pub struct Scene {
    pub camera: Camera,
    pub sun: DirectionalLight,
    pub ambient: Vec3,
    pub clear_color: Vec3,
    pub instances: Vec<MeshInstance>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            camera: Camera::default(),
            sun: DirectionalLight {
                direction: Vec3::new(-0.4, -1.0, -0.6),
                color: Vec3::ONE,
            },
            ambient: Vec3::splat(0.08),
            clear_color: Vec3::new(0.02, 0.03, 0.05),
            instances: Vec::new(),
        }
    }
}

impl Scene {
    pub fn draw(&mut self, mesh: MeshHandle, material: MaterialHandle, transform: Mat4) {
        self.instances.push(MeshInstance {
            mesh,
            material,
            transform,
        });
    }
}
