use l2_assets::ModelData;
use l2_render::{MaterialHandle, MeshHandle, Renderer};

use glam::Mat4;

/// A model that has been uploaded to the GPU.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub parts: Vec<ModelPart>,
}

/// One mesh of a [`Model`].
#[derive(Clone, Copy, Debug)]
pub struct ModelPart {
    pub mesh: MeshHandle,
    pub material: MaterialHandle,
    /// Relative to the model.
    pub transform: Mat4,
}

impl Model {
    pub fn upload(data: &ModelData, renderer: &mut Renderer) -> Self {
        let meshes: Vec<_> = data.meshes.iter().map(|m| renderer.add_mesh(m)).collect();
        let textures: Vec<_> = data
            .textures
            .iter()
            .map(|texture| renderer.add_texture(texture))
            .collect();
        let materials: Vec<_> = data
            .materials
            .iter()
            .map(|material| renderer.add_material(&material.map_textures(|i| textures[i])))
            .collect();
        let parts = data
            .parts
            .iter()
            .map(|part| ModelPart {
                mesh: meshes[part.mesh],
                material: materials[part.material],
                transform: part.transform,
            })
            .collect();
        Self { parts }
    }
}
