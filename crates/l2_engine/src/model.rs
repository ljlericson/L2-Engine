use std::sync::Arc;

use glam::Mat4;
use l2_assets::ModelData;
use l2_render::{MaterialHandle, MeshHandle, Renderer, TextureHandle};

use crate::shared::Shared;

/// A model that has been uploaded to the GPU. Clones refer to the same model.
#[derive(Clone, Debug)]
pub struct Model(Shared<Uploaded>);

/// One mesh of a [`Model`].
#[derive(Clone, Copy, Debug)]
pub struct ModelPart {
    pub mesh: MeshHandle,
    pub material: MaterialHandle,
    /// Relative to the model.
    pub transform: Mat4,
}

#[derive(Clone, Debug, Default)]
struct Uploaded {
    parts: Arc<[ModelPart]>,
    // More than `parts` uses if the model was replaced by a smaller one.
    meshes: Vec<MeshHandle>,
    textures: Vec<TextureHandle>,
    materials: Vec<MaterialHandle>,
}

impl Model {
    pub fn upload(data: &ModelData, renderer: &mut Renderer) -> Self {
        let mut uploaded = Uploaded::default();
        uploaded.upload(data, renderer);
        Self(Shared::new(uploaded))
    }

    pub fn parts(&self) -> Arc<[ModelPart]> {
        self.0.get().parts.clone()
    }

    /// Changes the look of everything that uses this model or a clone of it. This
    /// reuses the memory of the old one.
    pub fn replace(&self, data: &ModelData, renderer: &mut Renderer) {
        let mut uploaded = Uploaded::clone(&self.0.get());
        uploaded.upload(data, renderer);
        self.0.set(Arc::new(uploaded));
    }

    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.0.same_as(&other.0)
    }
}

impl Uploaded {
    fn upload(&mut self, data: &ModelData, renderer: &mut Renderer) {
        for (i, mesh) in data.meshes.iter().enumerate() {
            match self.meshes.get(i) {
                Some(handle) => renderer.replace_mesh(*handle, mesh),
                None => self.meshes.push(renderer.add_mesh(mesh)),
            }
        }
        for (i, texture) in data.textures.iter().enumerate() {
            match self.textures.get(i) {
                Some(handle) => renderer.replace_texture(*handle, texture),
                None => self.textures.push(renderer.add_texture(texture)),
            }
        }
        for (i, material) in data.materials.iter().enumerate() {
            let material = material.map_textures(|texture| self.textures[texture]);
            match self.materials.get(i) {
                Some(handle) => renderer.update_material(*handle, &material),
                None => self.materials.push(renderer.add_material(&material)),
            }
        }
        let parts = data.parts.iter().map(|part| ModelPart {
            mesh: self.meshes[part.mesh],
            material: self.materials[part.material],
            transform: part.transform,
        });
        self.parts = parts.collect();
    }
}
