//! Scene files: entities described in text.
//!
//! [`Engine::load_scene`](crate::Engine::load_scene) reads files like this one,
//! written in [RON](https://github.com/ron-rs/ron), which looks much like Rust:
//!
//! ```ron
//! (
//!     materials: {
//!         "wood": (base_color_texture: "wood.png", roughness: 0.8),
//!     },
//!     // Components that several entities have in common.
//!     prefabs: {
//!         "crate": (
//!             mesh: (shape: Cube(size: 1), material: "wood"),
//!             collider: (shape: Cuboid(size: (1, 1, 1))),
//!             rigid_body: (),
//!         ),
//!     },
//!     entities: [
//!         (name: "lamp", transform: (translation: (0, 3, 0)), light: (color: (20, 11, 5))),
//!         (prefab: "crate", transform: (translation: (2, 0.5, 0), rotation: (0, 45, 0))),
//!         // An entity's own components replace those of the prefab.
//!         (prefab: "crate", transform: (translation: (4, 1, 0), scale: 2), rigid_body: (kind: Kinematic)),
//!     ],
//! )
//! ```
//!
//! The engine's components are called `name`, `transform`, `mesh`, `model`, `light`,
//! `collider`, `rigid_body`, `velocity` and `sound_source`. They have the same fields
//! as in Rust, and fields that are left out have their usual value. There are a few
//! differences: rotations are in degrees around X, Y and Z, a scale can be a single
//! number, and models and sounds are paths that start at the directory of the scene
//! file. Games add their own with
//! [`Engine::register_component`](crate::Engine::register_component).
//!
//! # Reloading
//!
//! In debug builds, a scene follows its file: save a change in an editor and it shows
//! up in the running game. Only what is different is updated, component by
//! component, so everything else stays as the game has left it. Entities with a
//! `name` are always recognized. Others are matched by how similar they are.
//!
//! If there is a mistake in the file, the scene stays as it is until that is fixed; see
//! [`Engine::reload_errors`](crate::Engine::reload_errors).

mod built_in;
mod component;
mod format;
#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use l2_assets::{LoadError, LoadErrorKind};
use l2_ecs::{Bundle, Component, Entity, World};
use l2_render::{Material, MaterialHandle, Renderer};
use serde::{Deserialize, Serialize};

pub use built_in::MeshShape;
pub use component::{LoadContext, SaveContext, SceneComponent};

use crate::{
    PreviousTransform, Transform,
    library::{Library, absolute, read_file},
};
use component::{ComponentType, Insert, relative_path};
use format::{Fields, Problem, SceneText};

/// Refers to a scene loaded with [`Engine::load_scene`](crate::Engine::load_scene).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneId(u32);

/// What an entity is called in its scene file, so that the game can find it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Name(pub String);

impl Component for Name {}

/// A scene could not be written to a file.
#[derive(Debug, thiserror::Error)]
#[error("could not save {}: {error}", path.display())]
pub struct SaveError {
    pub path: PathBuf,
    pub error: std::io::Error,
}

/// Marks the entities that belong to a scene.
#[derive(Clone, Debug)]
struct Origin {
    scene: SceneId,
    prefab: Option<String>,
}

impl Component for Origin {}

/// This refers to a prefab, not to a component.
const PREFAB: &str = "prefab";

/// All loaded scenes.
pub(crate) struct Scenes {
    types: Vec<ComponentType>,
    loaded: BTreeMap<SceneId, LoadedScene>,
    count: u32,
}

struct LoadedScene {
    path: PathBuf,
    contents: Contents,
    /// The entities of `contents.entities`. The game may have despawned some.
    entities: Vec<Entity>,
    /// The latest version of the file could not be used.
    outdated: bool,
}

/// What is in a file.
#[derive(Default)]
struct Contents {
    /// With paths as textures.
    materials: BTreeMap<String, Material<String>>,
    handles: BTreeMap<String, MaterialHandle>,
    prefabs: BTreeMap<String, Components>,
    entities: Vec<EntityData>,
}

struct EntityData {
    prefab: Option<String>,
    /// Includes those of the prefab.
    components: Components,
}

type Components = BTreeMap<String, Value>;

/// The value of a component.
#[derive(Clone)]
struct Value {
    /// Tells whether two values are equal.
    text: String,
    insert: Insert,
}

/// The parts of the engine that hold what scenes refer to.
pub(crate) struct Resources<'a> {
    pub library: &'a mut Library,
    pub renderer: &'a mut Renderer,
}

impl Default for Scenes {
    fn default() -> Self {
        Self {
            types: built_in::component_types(),
            loaded: BTreeMap::new(),
            count: 0,
        }
    }
}

impl Scenes {
    pub fn register<T: SceneComponent>(&mut self, name: &str) {
        let taken = name == PREFAB || self.types.iter().any(|known| known.name == name);
        assert!(!taken, "there already is a component called `{name}`");
        self.types.push(ComponentType::new::<T>(name));
    }

    pub fn load(
        &mut self,
        path: &Path,
        world: &mut World,
        mut resources: Resources,
    ) -> Result<SceneId, LoadError> {
        let path = absolute(path);
        resources.library.watcher.watch(&path);
        let old = Contents::default();
        let (contents, updates) = self.read(&path, &old, &mut resources)?;
        apply_materials(updates, resources.renderer);

        let id = SceneId(self.count);
        self.count += 1;
        let entities = contents.entities.iter();
        let entities = entities.map(|data| spawn(id, data, world)).collect();
        let scene = LoadedScene {
            path,
            contents,
            entities,
            outdated: false,
        };
        self.loaded.insert(id, scene);
        Ok(id)
    }

    /// Returns the path of the scene if it was loaded.
    pub fn unload(&mut self, id: SceneId, world: &mut World) -> Option<PathBuf> {
        for entity in members(id, world) {
            let _ = world.despawn(entity);
        }
        Some(self.loaded.remove(&id)?.path)
    }

    /// Scenes to [`reload`](Self::reload) after some files were changed.
    pub fn affected(&self, changed: &[PathBuf]) -> Vec<(SceneId, PathBuf)> {
        let scenes = self.loaded.iter();
        scenes
            // Those that could not be loaded may have been waiting for another file.
            .filter(|(_, scene)| scene.outdated || changed.contains(&scene.path))
            .map(|(id, scene)| (*id, scene.path.clone()))
            .collect()
    }

    /// Reads the scene's file again and applies the differences. In case of an error,
    /// nothing changes.
    pub fn reload(
        &mut self,
        id: SceneId,
        world: &mut World,
        mut resources: Resources,
    ) -> Result<(), LoadError> {
        let Some(mut scene) = self.loaded.remove(&id) else {
            return Ok(());
        };
        let result = self.read(&scene.path, &scene.contents, &mut resources);
        scene.outdated = result.is_err();
        let result = result.map(|(contents, updates)| {
            apply_materials(updates, resources.renderer);
            self.update_entities(id, &mut scene, &contents, world);
            scene.contents = contents;
        });
        self.loaded.insert(id, scene);
        result
    }

    fn update_entities(
        &self,
        id: SceneId,
        scene: &mut LoadedScene,
        new: &Contents,
        world: &mut World,
    ) {
        let old = &scene.contents.entities;
        let matches = match_entities(old, &new.entities);
        for (i, entity) in scene.entities.iter().enumerate() {
            if !matches.contains(&Some(i)) {
                let _ = world.despawn(*entity);
            }
        }
        let entities = new.entities.iter().zip(matches).map(|(data, old_index)| {
            let Some(i) = old_index else {
                return spawn(id, data, world);
            };
            let entity = scene.entities[i];
            if world.contains(entity) {
                self.update_entity(entity, &old[i], data, world);
                let prefab = data.prefab.clone();
                let _ = world.insert(entity, Origin { scene: id, prefab });
                entity
            } else if same_components(&old[i].components, &data.components) {
                // The game had a reason to remove it.
                entity
            } else {
                spawn(id, data, world)
            }
        });
        scene.entities = entities.collect();
    }

    fn update_entity(&self, entity: Entity, old: &EntityData, new: &EntityData, world: &mut World) {
        let transform = |world: &World| world.get::<Transform>(entity).map(|t| *t);
        let before = transform(world);
        for (name, value) in &new.components {
            let known = old.components.get(name);
            if known.is_none_or(|known| known.text != value.text) {
                (value.insert)(world, entity);
            }
        }
        for name in old.components.keys() {
            if !new.components.contains_key(name)
                && let Some(component) = self.types.iter().find(|known| known.name == *name)
            {
                (component.remove)(world, entity);
            }
        }
        // Jump to a new place instead of sliding there.
        let after = transform(world);
        if after != before
            && let Some(after) = after
            && let Some(mut previous) = world.get_mut::<PreviousTransform>(entity)
        {
            previous.0 = after;
        }
    }

    /// Creates an entity from a prefab and additional components. Returns `None` if
    /// there is no such prefab.
    pub fn spawn_prefab(
        &self,
        id: SceneId,
        name: &str,
        bundle: impl Bundle,
        world: &mut World,
    ) -> Option<Entity> {
        let components = self.loaded.get(&id)?.contents.prefabs.get(name)?;
        let prefab = Some(name.to_owned());
        let entity = world.spawn(Origin { scene: id, prefab });
        insert_all(components, entity, world);
        let _ = world.insert(entity, bundle);
        Some(entity)
    }

    /// Reads a file without changing anything visible. Also returns the materials to
    /// change.
    fn read(
        &self,
        path: &Path,
        old: &Contents,
        resources: &mut Resources,
    ) -> Result<(Contents, MaterialUpdates), LoadError> {
        let error = |message: String| LoadError {
            path: path.to_owned(),
            kind: LoadErrorKind::Invalid(message),
        };
        let file = read_file(path, String::from_utf8)?;
        let parsed = format::parse(&file).map_err(|problem| error(problem.to_string()))?;
        let directory = path.parent().unwrap_or(Path::new(""));

        let mut contents = Contents::default();
        let mut updates = Vec::new();
        for (name, material) in parsed.materials.0 {
            let loaded = material.clone().try_map_textures(|path, color_space| {
                let mut context = LoadContext {
                    library: resources.library,
                    renderer: resources.renderer,
                    directory,
                    materials: &contents.handles,
                };
                context.texture(&path, color_space)
            });
            let loaded = loaded.map_err(|e| error(format!("material `{name}`: {e}")))?;
            let handle = match old.handles.get(&name) {
                Some(handle) => {
                    if old.materials.get(&name) != Some(&material) {
                        updates.push((*handle, loaded));
                    }
                    *handle
                }
                None => resources.renderer.add_material(&loaded),
            };
            contents.handles.insert(name.clone(), handle);
            contents.materials.insert(name, material);
        }

        let mut context = LoadContext {
            library: resources.library,
            renderer: resources.renderer,
            directory,
            materials: &contents.handles,
        };
        let read_entities = || {
            for (name, fields) in parsed.prefabs.0 {
                let nested = fields.0.iter().find(|(name, _)| name == PREFAB);
                if let Some((_, part)) = nested {
                    let message = "a prefab cannot use another prefab".to_owned();
                    return Err(Problem::new(&file, part, message));
                }
                let mut components = Components::new();
                self.read_components(&file, &fields, &mut components, &mut context)?;
                contents.prefabs.insert(name, components);
            }
            for fields in parsed.entities {
                let mut components = Components::new();
                let mut prefab = None;
                if let Some((_, part)) = fields.0.iter().find(|(name, _)| name == PREFAB) {
                    let name: String = format::parse_part(&file, part)?;
                    let Some(shared) = contents.prefabs.get(&name) else {
                        let message = format!("there is no prefab `{name}`");
                        return Err(Problem::new(&file, part, message));
                    };
                    components.clone_from(shared);
                    prefab = Some(name);
                }
                self.read_components(&file, &fields, &mut components, &mut context)?;
                contents.entities.push(EntityData { prefab, components });
            }
            Ok(())
        };
        read_entities().map_err(|problem| error(problem.to_string()))?;
        Ok((contents, updates))
    }

    fn read_components(
        &self,
        file: &str,
        fields: &Fields,
        components: &mut Components,
        context: &mut LoadContext,
    ) -> Result<(), Problem> {
        for (name, part) in fields.0.iter().filter(|(name, _)| name != PREFAB) {
            let Some(component) = self.types.iter().find(|known| known.name == *name) else {
                let known: Vec<_> = self.types.iter().map(|known| &*known.name).collect();
                let known = known.join(", ");
                let message = format!("unknown component `{name}`; there are {known}");
                return Err(Problem::new(file, part, message));
            };
            let (text, insert) = (component.load)(file, part, context).map_err(|problem| {
                let message = format!("{name}: {}", problem.message);
                Problem { message, ..problem }
            })?;
            components.insert(name.clone(), Value { text, insert });
        }
        Ok(())
    }

    /// Writes the current state of a scene's entities to a file.
    pub fn save(
        &mut self,
        id: SceneId,
        path: &Path,
        world: &World,
        mut resources: Resources,
    ) -> Result<(), SaveError> {
        let error = |error| SaveError {
            path: path.to_owned(),
            error,
        };
        let Some(mut scene) = self.loaded.remove(&id) else {
            let message = "the scene is not loaded";
            return Err(error(std::io::Error::other(message)));
        };
        let mut save = || {
            let directory = path.parent().unwrap_or(Path::new(""));
            // An empty path means the current directory.
            let directory = std::path::absolute(directory.join("."))?;
            fs::create_dir_all(&directory)?;
            let directory = directory.canonicalize()?;
            let (text, entities) = self.describe(id, &scene, &directory, world, resources.library);
            // Write another file first, so that a crash cannot leave half of one.
            let mut temporary = path.as_os_str().to_owned();
            temporary.push(".new");
            fs::write(&temporary, text.to_string())?;
            fs::rename(&temporary, path)?;

            if absolute(path) == scene.path {
                // From now on, look for differences to this version.
                resources.library.watcher.ignore_change(&scene.path);
                let read = self.read(&scene.path, &scene.contents, &mut resources);
                scene.contents = read.map_err(std::io::Error::other)?.0;
                scene.entities = entities;
            }
            Ok(())
        };
        let result = save().map_err(error);
        self.loaded.insert(id, scene);
        result
    }

    /// Returns the text of a scene and the entities in it.
    fn describe(
        &self,
        id: SceneId,
        scene: &LoadedScene,
        directory: &Path,
        world: &World,
        library: &Library,
    ) -> (SceneText, Vec<Entity>) {
        let Contents {
            materials,
            handles,
            prefabs,
            ..
        } = &scene.contents;
        let mut text = SceneText::default();

        let old_directory = scene.path.parent().unwrap_or(Path::new(""));
        for (name, material) in materials {
            let material = material.clone().map_textures(|path| {
                relative_path(directory, &absolute(&old_directory.join(path)))
            });
            match format::to_text(&material) {
                Ok(material) => text.materials.push((name.clone(), material)),
                Err(error) => log::warn!("material `{name}` is not saved: {error}"),
            }
        }

        let context = SaveContext {
            library,
            directory,
            materials: handles,
        };
        for (name, components) in prefabs {
            let mut world = World::new();
            let entity = world.spawn(());
            insert_all(components, entity, &mut world);
            let components = self.describe_components(entity, &world, &context);
            text.prefabs.push((name.clone(), components));
        }

        // Keep the order of the file. Entities that the game added follow after it.
        let mut entities = members(id, world);
        let order: BTreeMap<_, _> = scene.entities.iter().zip(0..).collect();
        entities.sort_by_key(|entity| (order.get(entity).copied().unwrap_or(usize::MAX), *entity));
        for entity in &entities {
            let mut components = self.describe_components(*entity, world, &context);
            let prefab = world.get::<Origin>(*entity).and_then(|o| o.prefab.clone());
            let prefab = text
                .prefabs
                .iter()
                .find(|(name, _)| Some(name) == prefab.as_ref());
            // A file cannot say that a component of the prefab is missing.
            if let Some((name, shared)) = prefab
                && shared
                    .iter()
                    .all(|(name, _)| components.iter().any(|(known, _)| known == name))
            {
                components.retain(|component| !shared.contains(component));
                // Right after the entity's name.
                let position = usize::from(components.first().is_some_and(|(n, _)| n == "name"));
                components.insert(position, (PREFAB.to_owned(), format::quoted(name)));
            }
            text.entities.push(components);
        }
        (text, entities)
    }

    fn describe_components(
        &self,
        entity: Entity,
        world: &World,
        context: &SaveContext,
    ) -> Vec<(String, String)> {
        let mut components = Vec::new();
        for component in &self.types {
            let name = &component.name;
            match (component.save)(world, entity, context) {
                Some(Some(text)) => components.push((name.clone(), text)),
                Some(None) => log::warn!(
                    "`{name}` of {entity:?} is not saved, because it was not loaded from a file"
                ),
                None => {}
            }
        }
        components
    }
}

type MaterialUpdates = Vec<(MaterialHandle, Material)>;

fn apply_materials(updates: MaterialUpdates, renderer: &mut Renderer) {
    for (handle, material) in updates {
        renderer.update_material(handle, &material);
    }
}

fn members(id: SceneId, world: &World) -> Vec<Entity> {
    let mut query = world.query::<(Entity, &Origin)>();
    let members = query.iter().filter(|(_, origin)| origin.scene == id);
    members.map(|(entity, _)| entity).collect()
}

fn spawn(id: SceneId, data: &EntityData, world: &mut World) -> Entity {
    let prefab = data.prefab.clone();
    let entity = world.spawn(Origin { scene: id, prefab });
    insert_all(&data.components, entity, world);
    entity
}

fn insert_all(components: &Components, entity: Entity, world: &mut World) {
    for value in components.values() {
        (value.insert)(world, entity);
    }
}

fn same_components(a: &Components, b: &Components) -> bool {
    a.len() == b.len() && similarity(a, b) == a.len()
}

/// The number of equal components.
fn similarity(a: &Components, b: &Components) -> usize {
    let same = |(name, value): &(&String, &Value)| {
        let other = b.get(*name);
        other.is_some_and(|other| other.text == value.text)
    };
    a.iter().filter(same).count()
}

/// Finds the old version of every new entity.
fn match_entities(old: &[EntityData], new: &[EntityData]) -> Vec<Option<usize>> {
    let name = |data: &EntityData| Some(data.components.get("name")?.text.clone());
    let mut matches = vec![None; new.len()];
    // The unused old entities.
    let mut rest: Vec<usize> = (0..old.len()).collect();
    let mut find = |matches: &mut Vec<Option<usize>>, accept: &dyn Fn(usize, usize) -> bool| {
        for (i, found) in matches.iter_mut().enumerate() {
            if found.is_none()
                && let Some(position) = rest.iter().position(|old| accept(*old, i))
            {
                *found = Some(rest.remove(position));
            }
        }
    };
    let old_names: Vec<_> = old.iter().map(name).collect();
    let new_names: Vec<_> = new.iter().map(name).collect();
    find(&mut matches, &|o, n| {
        old_names[o].is_some() && old_names[o] == new_names[n]
    });
    // Those that did not change must not be mistaken for others.
    let unnamed = |o: usize, n: usize| old_names[o].is_none() && new_names[n].is_none();
    find(&mut matches, &|o, n| {
        unnamed(o, n) && same_components(&old[o].components, &new[n].components)
    });

    for (n, found) in matches.iter_mut().enumerate() {
        if found.is_some() || new_names[n].is_some() {
            continue;
        }
        let candidates = rest.iter().enumerate().filter(|(_, o)| unnamed(**o, n));
        let scored = candidates.map(|(position, o)| {
            let score = similarity(&old[*o].components, &new[n].components);
            (score, std::cmp::Reverse(position))
        });
        if let Some((1.., std::cmp::Reverse(position))) = scored.max() {
            *found = Some(rest.remove(position));
        }
    }
    matches
}
