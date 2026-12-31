//! Draws ropes as smooth tubes.

use std::collections::BTreeMap;

use glam::{Mat4, Vec3};
use l2_render::{MaterialHandle, MeshHandle, Renderer, Scene};

use crate::physics::{rope_bones, rope_tube};

/// Ropes with the same number of points share a mesh, which follows them like a character
/// follows its bones.
#[derive(Default)]
pub(crate) struct RopeMeshes(BTreeMap<usize, MeshHandle>);

impl RopeMeshes {
    /// Each rope is its radius, material and points.
    pub fn draw(
        &mut self,
        ropes: impl Iterator<Item = (f32, MaterialHandle, Vec<Vec3>)>,
        renderer: &mut Renderer,
        scene: &mut Scene,
    ) {
        for (radius, material, points) in ropes {
            let mesh = self.0.entry(points.len());
            let mesh = *mesh.or_insert_with(|| renderer.add_mesh(&rope_tube(points.len())));
            let bones = scene.add_skin(&rope_bones(&points, radius));
            scene.draw_skinned(mesh, material, Mat4::IDENTITY, bones);
        }
    }
}
