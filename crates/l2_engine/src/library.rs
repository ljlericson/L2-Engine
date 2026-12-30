//! Keeps track of which file everything was loaded from.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use l2_assets::{LoadError, LoadErrorKind, ModelData, load_model, load_texture};
use l2_audio::Sound;
use l2_render::{ColorSpace, MeshHandle, Renderer, Sampling, TextureData, TextureHandle};

use crate::{Model, physics::Geometry, scene::MeshShape, watcher::FileWatcher};

/// Everything that was loaded so far. Loading something again returns the same.
#[derive(Default)]
pub(crate) struct Library {
    pub watcher: FileWatcher,
    textures: HashMap<(PathBuf, ColorSpace, Sampling), TextureHandle>,
    models: HashMap<PathBuf, FromModel<Model>>,
    /// Separate from `models`, because few of them are needed.
    geometries: HashMap<PathBuf, FromModel<Geometry>>,
    sounds: HashMap<PathBuf, Sound>,
    /// These have no file. Shapes that are no longer used stay, since they are
    /// small and few.
    meshes: Vec<(MeshShape, MeshHandle)>,
}

struct FromModel<T> {
    value: T,
    /// Other files that belong to the model.
    files: Vec<PathBuf>,
}

impl<T> FromModel<T> {
    fn uses(&self, model: &Path, file: &Path) -> bool {
        model == file || self.files.iter().any(|path| path == file)
    }
}

/// The same file always gets the same path.
pub(crate) fn absolute(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_owned())
}

pub(crate) fn read_file<T, E: ToString>(
    path: &Path,
    decode: impl FnOnce(Vec<u8>) -> Result<T, E>,
) -> Result<T, LoadError> {
    let error = |kind| LoadError {
        path: path.to_owned(),
        kind,
    };
    let data = std::fs::read(path).map_err(|e| error(e.into()))?;
    decode(data).map_err(|e| error(LoadErrorKind::Invalid(e.to_string())))
}

impl Library {
    pub fn texture(
        &mut self,
        path: &Path,
        color_space: ColorSpace,
        sampling: Sampling,
        renderer: &mut Renderer,
    ) -> Result<TextureHandle, LoadError> {
        let key = (absolute(path), color_space, sampling);
        if let Some(texture) = self.textures.get(&key) {
            return Ok(*texture);
        }
        self.watcher.watch(&key.0);
        let data = read_texture(path, color_space, sampling, renderer)?;
        let texture = renderer.add_texture(&data);
        self.textures.insert(key, texture);
        Ok(texture)
    }

    pub fn model(&mut self, path: &Path, renderer: &mut Renderer) -> Result<Model, LoadError> {
        let key = absolute(path);
        if let Some(model) = self.models.get(&key) {
            return Ok(model.value.clone());
        }
        let (data, files) = self.read_model(path, renderer)?;
        let value = Model::upload(&data, renderer);
        let model = FromModel { value, files };
        Ok(self.models.entry(key).or_insert(model).value.clone())
    }

    pub fn geometry(&mut self, path: &Path, renderer: &Renderer) -> Result<Geometry, LoadError> {
        let key = absolute(path);
        if let Some(geometry) = self.geometries.get(&key) {
            return Ok(geometry.value.clone());
        }
        let (data, files) = self.read_model(path, renderer)?;
        let value = Geometry::from_model(&data);
        let geometry = FromModel { value, files };
        Ok(self.geometries.entry(key).or_insert(geometry).value.clone())
    }

    pub fn sound(&mut self, path: &Path) -> Result<Sound, LoadError> {
        let key = absolute(path);
        if let Some(sound) = self.sounds.get(&key) {
            return Ok(sound.clone());
        }
        self.watcher.watch(&key);
        let sound = read_file(path, Sound::decode)?;
        self.sounds.insert(key, sound.clone());
        Ok(sound)
    }

    pub fn mesh(&mut self, shape: MeshShape, renderer: &mut Renderer) -> MeshHandle {
        if let Some((_, mesh)) = self.meshes.iter().find(|(known, _)| *known == shape) {
            return *mesh;
        }
        let mesh = renderer.add_mesh(&shape.build());
        self.meshes.push((shape, mesh));
        mesh
    }

    pub fn model_path(&self, model: &Model) -> Option<&Path> {
        let mut models = self.models.iter();
        let (path, _) = models.find(|(_, known)| known.value.same_as(model))?;
        Some(path)
    }

    pub fn geometry_path(&self, geometry: &Geometry) -> Option<&Path> {
        let mut geometries = self.geometries.iter();
        let (path, _) = geometries.find(|(_, known)| known.value == *geometry)?;
        Some(path)
    }

    pub fn sound_path(&self, sound: &Sound) -> Option<&Path> {
        let (path, _) = self.sounds.iter().find(|(_, known)| known.same_as(sound))?;
        Some(path)
    }

    pub fn texture_path(&self, texture: TextureHandle) -> Option<&Path> {
        let mut textures = self.textures.iter();
        let ((path, ..), _) = textures.find(|(_, known)| **known == texture)?;
        Some(path)
    }

    pub fn mesh_shape(&self, mesh: MeshHandle) -> Option<MeshShape> {
        let (shape, _) = self.meshes.iter().find(|(_, known)| *known == mesh)?;
        Some(*shape)
    }

    /// Loads a file again and replaces everything that came from it. If that fails,
    /// the old version stays. Returns whether there was anything to replace.
    pub fn reload(&mut self, file: &Path, renderer: &mut Renderer) -> Result<bool, LoadError> {
        let mut found = false;
        for ((path, color_space, sampling), texture) in &self.textures {
            if path == file {
                let data = read_texture(path, *color_space, *sampling, renderer)?;
                renderer.replace_texture(*texture, &data);
                found = true;
            }
        }

        let models = self.models.iter();
        let geometries = self.geometries.iter();
        let mut paths: Vec<_> = models
            .filter_map(|(path, model)| model.uses(path, file).then(|| path.clone()))
            .chain(geometries.filter_map(|(path, g)| g.uses(path, file).then(|| path.clone())))
            .collect();
        paths.sort();
        paths.dedup();
        for path in paths {
            let (data, files) = self.read_model(&path, renderer)?;
            if let Some(model) = self.models.get_mut(&path) {
                model.value.replace(&data, renderer);
                model.files.clone_from(&files);
            }
            if let Some(geometry) = self.geometries.get_mut(&path) {
                geometry.value.replace(&Geometry::from_model(&data));
                geometry.files = files;
            }
            found = true;
        }

        if let Some(sound) = self.sounds.get(file) {
            sound.replace(&read_file(file, Sound::decode)?);
            found = true;
        }
        Ok(found)
    }

    fn read_model(
        &self,
        path: &Path,
        renderer: &Renderer,
    ) -> Result<(ModelData, Vec<PathBuf>), LoadError> {
        self.watcher.watch(&absolute(path));
        let data = load_model(path)?;
        for texture in &data.textures {
            check_size(texture, path, renderer)?;
        }
        let files: Vec<_> = data.files.iter().map(|file| absolute(file)).collect();
        for file in &files {
            self.watcher.watch(file);
        }
        Ok((data, files))
    }
}

fn read_texture(
    path: &Path,
    color_space: ColorSpace,
    sampling: Sampling,
    renderer: &Renderer,
) -> Result<TextureData, LoadError> {
    let data = load_texture(path, color_space, sampling)?;
    check_size(&data, path, renderer)?;
    Ok(data)
}

/// The renderer panics if a texture is too large.
fn check_size(texture: &TextureData, path: &Path, renderer: &Renderer) -> Result<(), LoadError> {
    let limit = renderer.max_texture_size();
    let TextureData { width, height, .. } = *texture;
    if width.max(height) <= limit {
        return Ok(());
    }
    let message = format!("{width}x{height} pixels are more than this GPU's limit of {limit}");
    Err(LoadError {
        path: path.to_owned(),
        kind: LoadErrorKind::Invalid(message),
    })
}
