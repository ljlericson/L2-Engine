use std::sync::Arc;

use glam::{Affine3A, Mat4};
use l2_animation::Rig;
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
    /// Relative to the model, while nothing moves.
    pub transform: Mat4,
    /// The bone that the part is attached to.
    pub bone: usize,
    /// An index into the skins of the model's [`Rig`]. The vertices of such a part follow
    /// the bones of the skin.
    pub skin: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Uploaded {
    pub parts: Arc<[ModelPart]>,
    pub rig: Arc<Rig>,
    /// Where the bones are while nothing moves them.
    pub rest: Vec<Affine3A>,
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

    /// The bones of the model, and the animations that move them.
    pub fn rig(&self) -> Arc<Rig> {
        self.0.get().rig.clone()
    }

    #[cfg(test)]
    pub(crate) fn replace_for_test(&self, rig: Rig) {
        self.0.set(Self::for_test(rig).0.get());
    }

    /// Only bones, without anything to see.
    #[cfg(test)]
    pub(crate) fn for_test(rig: Rig) -> Self {
        Self(Shared::new(Uploaded {
            rest: rig.place(&rig.skeleton.rest_pose()),
            rig: Arc::new(rig),
            ..Default::default()
        }))
    }

    pub(crate) fn contents(&self) -> Arc<Uploaded> {
        self.0.get()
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
            bone: part.bone,
            skin: part.skin,
        });
        self.parts = parts.collect();
        self.rest = data.rig.place(&data.rig.skeleton.rest_pose());
        self.rig = Arc::new(data.rig.clone());
    }
}
