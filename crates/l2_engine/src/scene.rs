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
//!         (
//!             name: "cart",
//!             transform: (translation: (0, 1, 5)),
//!             rigid_body: (),
//!             // These are relative to the cart and move along with it.
//!             children: [
//!                 (mesh: (shape: Cube(size: 1), material: "wood"), collider: ()),
//!                 (transform: (translation: (0, 0.8, 0)), light: (color: (20, 11, 5))),
//!             ],
//!         ),
//!     ],
//! )
//! ```
//!
//! The engine's components are called `name`, `transform`, `bone`, `mesh`, `model`,
//! `animation`, `animation_events`, `foot_placement`, `ragdoll`, `character`, `navigator`,
//! `view_model`, `light`, `decal`, `particles`, `liquid`, `collider`, `rigid_body`,
//! `velocity`, `joint`, `rope` and `sound_source`. They have the same fields as in Rust, and fields that are left out have
//! their usual value. There are a few differences: rotations are in degrees around X, Y and
//! Z, a scale can be a single number, and models and sounds are paths that start at the
//! directory of the scene file, or at the game's [assets](crate::files) if they begin with
//! `assets:`. Games add their own with
//! [`Engine::register_component`](crate::Engine::register_component).
//!
//! # Doors and ropes
//!
//! [Joints](crate::physics::Joint) and [ropes](crate::physics::Rope) can name what they are
//! connected to:
//!
//! ```ron
//! // The hinge is where the entity is. A weak motor closes the door.
//! (
//!     transform: (translation: (2, 0, 0)),
//!     rigid_body: (),
//!     joint: (
//!         kind: Hinge(axis: (0, 1, 0), range: (-100, 100)),
//!         motor: (goal: Position(0), force: 12),
//!     ),
//!     children: [(prefab: "crate", transform: (translation: (0.5, 1, 0), scale: (1, 2, 0.05)))],
//! ),
//! // Hangs from the ceiling.
//! (
//!     prefab: "crate",
//!     name: "cargo",
//!     transform: (translation: (5, 1, 0)),
//!     rope: (at: (0, 0.5, 0), to: Point((5, 3, 0)), material: "wood"),
//! ),
//! // A second rope from somewhere else.
//! (
//!     transform: (translation: (6, 3, 0)),
//!     rope: (to: Body(to: Named("cargo"), at: (0.5, 0.5, 0)), material: "wood"),
//! ),
//! ```
//!
//! # Children
//!
//! The entities in `children` have the outer one as their
//! [`Parent`]. They can have children themselves.
//!
//! Prefabs can have children too, and a prefab can use those above it, for itself or for
//! its children. An entity with such a prefab gets all of the prefab's children and can
//! add more. A child with the same `name` as one of the prefab's children is not a new
//! one, but changes that child: `(prefab: "car", children: [(name: "door", transform: (…))])`.
//!
//! # Saved games
//!
//! [`Engine::save_game`](crate::Engine::save_game) writes a scene the way it is right now to
//! another file, which can be loaded like any other scene. That includes what was spawned
//! from prefabs. For other entities, call
//! [`Engine::add_to_scene`](crate::Engine::add_to_scene). Whatever is not a component goes
//! into the `state` of the file, which the engine does not look at.
//!
//! # Reloading
//!
//! In debug builds, a scene follows its file: save a change in an editor and it shows
//! up in the running game. Only what is different is updated, component by
//! component, so everything else stays as the game has left it. Entities with a
//! `name` are always recognized. Others are matched by how similar they are.
//!
//! There also is an [editor](crate::editor) that changes such files while showing the scene.
//!
//! If there is a mistake in the file, the scene stays as it is until that is fixed; see
//! [`Engine::reload_errors`](crate::Engine::reload_errors).

mod built_in;
mod component;
pub(crate) mod format;
pub(crate) mod remote;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use l2_assets::{LoadError, LoadErrorKind};
use l2_ecs::{Bundle, Component, Entity, World};
use l2_render::{Material, MaterialHandle, Renderer};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub use built_in::MeshShape;
pub(crate) use built_in::{TransformData, number_text, to_degrees, vector_text};
pub use component::{LoadContext, SaveContext, SceneComponent};
pub use remote::Local;

use crate::{
    Transform,
    hierarchy::{Parent, forget_movement, world_transform},
    library::{Library, absolute, read_file},
    loading,
    settings::write_file,
};
use component::{ComponentType, Insert};
use format::{EntityText, Fields, Problem, SceneText};

/// Refers to a scene loaded with [`Engine::load_scene`](crate::Engine::load_scene).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneId(u32);

/// What an entity is called in its scene file, so that the game can find it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Name(pub String);

impl Component for Name {}

/// A scene or [settings](crate::settings) could not be written to a file.
#[derive(Debug, thiserror::Error)]
#[error("could not save {}: {error}", path.display())]
pub struct SaveError {
    pub path: PathBuf,
    pub error: std::io::Error,
}

/// Reads what was given to [`Engine::save_game`](crate::Engine::save_game) without loading the
/// scene, for example to list all saved games. `None` if the file is not a saved game.
pub fn saved_state<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<Option<T>, LoadError> {
    let path = path.as_ref();
    let file = read_file(path, String::from_utf8)?;
    let state = format::parse(&file).and_then(|scene| {
        let state = scene.state.map(|state| format::parse_part(&file, state));
        state.transpose()
    });
    state.map_err(|problem| LoadError {
        path: path.to_owned(),
        kind: LoadErrorKind::Invalid(problem.to_string()),
    })
}

/// Marks the entities that belong to a scene.
#[derive(Clone, Debug)]
struct Origin {
    scene: SceneId,
    prefab: Option<String>,
    /// The position among the children of the entity it was made for.
    index: Option<usize>,
}

impl Component for Origin {}

/// This refers to a prefab, not to a component.
const PREFAB: &str = "prefab";
/// These are not a component either.
const CHILDREN: &str = "children";

/// All loaded scenes.
pub(crate) struct Scenes {
    types: Vec<ComponentType>,
    /// The names of those that can be registered again.
    outdated: BTreeSet<String>,
    loaded: BTreeMap<SceneId, LoadedScene>,
    count: u32,
}

struct LoadedScene {
    path: PathBuf,
    contents: Contents,
    /// The entities of `contents.entities`. The game may have despawned some.
    entities: Vec<Tree>,
    /// The latest version of the file could not be used.
    outdated: bool,
    /// It follows the [editor](crate::editor) instead of the file.
    edited: bool,
}

/// What is in a file.
#[derive(Default)]
struct Contents {
    /// With paths as textures.
    materials: BTreeMap<String, Material<String>>,
    handles: BTreeMap<String, MaterialHandle>,
    /// Each one only uses those before it.
    prefabs: Vec<(String, EntityData)>,
    entities: Vec<EntityData>,
    /// What the game has added, as text.
    state: Option<String>,
}

#[derive(Clone, Default)]
struct EntityData {
    prefab: Option<String>,
    /// Includes those of the prefab.
    components: Components,
    /// Starts with those of the prefab.
    children: Vec<EntityData>,
}

/// What was spawned for an [`EntityData`].
struct Tree {
    entity: Entity,
    children: Vec<Tree>,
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
            outdated: BTreeSet::new(),
            loaded: BTreeMap::new(),
            count: 0,
        }
    }
}

impl Scenes {
    pub fn register<T: SceneComponent>(&mut self, name: &str) {
        let component = ComponentType::new::<T>(name);
        let known = self.types.iter_mut().find(|known| known.name == name);
        if self.outdated.remove(name)
            && let Some(known) = known
        {
            *known = component;
            return;
        }
        let taken = [PREFAB, CHILDREN].contains(&name) || known.is_some();
        assert!(!taken, "there already is a component called `{name}`");
        self.types.push(component);
    }

    /// Lets new code of the game register its components, which replace those of the old one.
    pub fn register_again(&mut self) {
        let built_in = built_in::component_types().len();
        let types = self.types.iter().skip(built_in);
        self.outdated = types.map(|known| known.name.clone()).collect();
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
        let entities = entities.map(|data| spawn(id, data, None, world)).collect();
        let scene = LoadedScene {
            path,
            contents,
            entities,
            outdated: false,
            edited: false,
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
            .filter(|(_, scene)| !scene.edited)
            .map(|(id, scene)| (*id, scene.path.clone()))
            .collect()
    }

    /// Reads the scene's file again and applies the differences. In case of an error,
    /// nothing changes.
    pub fn reload(
        &mut self,
        id: SceneId,
        world: &mut World,
        resources: Resources,
    ) -> Result<(), LoadError> {
        let Some(scene) = self.loaded.get(&id) else {
            return Ok(());
        };
        let result = read_file(&scene.path, String::from_utf8);
        let result = result.and_then(|file| self.update(id, &file, world, resources));
        if let Some(scene) = self.loaded.get_mut(&id) {
            scene.outdated = result.is_err();
        }
        result
    }

    /// Applies the differences to another version of the scene's file. In case of an error,
    /// nothing changes.
    pub fn update(
        &mut self,
        id: SceneId,
        file: &str,
        world: &mut World,
        mut resources: Resources,
    ) -> Result<(), LoadError> {
        let Some(mut scene) = self.loaded.remove(&id) else {
            return Ok(());
        };
        let result = self.read_text(&scene.path, file, &scene.contents, &mut resources);
        let result = result.map(|(contents, updates)| {
            apply_materials(updates, resources.renderer);
            let trees = std::mem::take(&mut scene.entities);
            let (old, new) = (&scene.contents.entities, &contents.entities);
            scene.entities = self.update_siblings(id, trees, old, new, None, world);
            scene.contents = contents;
        });
        self.loaded.insert(id, scene);
        result
    }

    /// Whether a scene follows an editor instead of its file.
    pub fn set_edited(&mut self, id: SceneId, edited: bool) {
        if let Some(scene) = self.loaded.get_mut(&id) {
            scene.edited = edited;
        }
    }

    /// All entities from the scene's file, each after its parent, with their positions among
    /// their siblings and those of their parents.
    pub fn entities(&self, id: SceneId) -> Vec<(Vec<usize>, Entity)> {
        fn collect(trees: &[Tree], place: &[usize], found: &mut Vec<(Vec<usize>, Entity)>) {
            for (i, tree) in trees.iter().enumerate() {
                let place = [place, &[i]].concat();
                found.push((place.clone(), tree.entity));
                collect(&tree.children, &place, found);
            }
        }
        let mut found = Vec::new();
        if let Some(scene) = self.loaded.get(&id) {
            collect(&scene.entities, &[], &mut found);
        }
        found
    }

    /// The components that an entity has in the file, as uniform text in which nothing is
    /// left out.
    pub fn components(&self, id: SceneId, place: &[usize]) -> Vec<(String, String)> {
        let find = || {
            let (first, rest) = place.split_first()?;
            let first = self.loaded.get(&id)?.contents.entities.get(*first)?;
            rest.iter()
                .try_fold(first, |data, index| data.children.get(*index))
        };
        let components = find().map(|data| &data.components);
        let components = components.into_iter().flatten();
        components
            .map(|(name, value)| (name.clone(), value.text.clone()))
            .collect()
    }

    /// The names of all types of components.
    pub fn component_names(&self) -> impl Iterator<Item = &str> {
        self.types.iter().map(|known| &*known.name)
    }

    /// Updates the entities of a scene, or the children of one entity.
    fn update_siblings(
        &self,
        id: SceneId,
        trees: Vec<Tree>,
        old: &[EntityData],
        new: &[EntityData],
        parent: Option<Entity>,
        world: &mut World,
    ) -> Vec<Tree> {
        let matches = match_entities(old, new);
        let mut trees: Vec<_> = trees.into_iter().map(Some).collect();
        for (i, tree) in trees.iter().enumerate() {
            if let Some(tree) = tree
                && !matches.contains(&Some(i))
            {
                despawn(tree, world);
            }
        }
        let mut updated = Vec::new();
        for (index, (data, old_index)) in new.iter().zip(matches).enumerate() {
            let place = parent.map(|parent| (parent, index));
            let known = old_index.and_then(|i| Some((trees[i].take()?, &old[i])));
            updated.push(match known {
                Some((tree, old)) => self.update_entity(id, tree, old, data, place, world),
                None => spawn(id, data, place, world),
            });
        }
        updated
    }

    fn update_entity(
        &self,
        id: SceneId,
        tree: Tree,
        old: &EntityData,
        new: &EntityData,
        place: Option<(Entity, usize)>,
        world: &mut World,
    ) -> Tree {
        let entity = tree.entity;
        if !world.contains(entity) {
            if same_entity(old, new) {
                // The game had a reason to remove it.
                return tree;
            }
            despawn(&tree, world);
            return spawn(id, new, place, world);
        }
        self.update_components(entity, &old.components, &new.components, world);
        let origin = Origin {
            scene: id,
            prefab: new.prefab.clone(),
            index: place.map(|(_, index)| index),
        };
        let _ = world.insert(entity, origin);
        let (old, new) = (&old.children, &new.children);
        Tree {
            entity,
            children: self.update_siblings(id, tree.children, old, new, Some(entity), world),
        }
    }

    fn update_components(
        &self,
        entity: Entity,
        old: &Components,
        new: &Components,
        world: &mut World,
    ) {
        let transform = |world: &World| world.get::<Transform>(entity).map(|t| *t);
        let before = transform(world);
        for (name, value) in new {
            let known = old.get(name);
            if known.is_none_or(|known| known.text != value.text) {
                (value.insert)(world, entity);
            }
        }
        for name in old.keys() {
            if !new.contains_key(name)
                && let Some(component) = self.types.iter().find(|known| known.name == *name)
            {
                (component.remove)(world, entity);
            }
        }
        // Jump to a new place instead of sliding there.
        let after = transform(world);
        if after != before
            && let Some(after) = after
        {
            forget_movement(world, entity, after);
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
        let contents = &self.loaded.get(&id)?.contents;
        let prefab = find_prefab(&contents.prefabs, name)?;
        let Tree { entity, .. } = spawn(id, prefab, None, world);
        let origin = Origin {
            scene: id,
            prefab: Some(name.to_owned()),
            index: None,
        };
        let _ = world.insert(entity, (origin, bundle));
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
        let file = read_file(path, String::from_utf8)?;
        self.read_text(path, &file, old, resources)
    }

    /// Like [`read`](Self::read), for text that may not be in the file yet.
    fn read_text(
        &self,
        path: &Path,
        file: &str,
        old: &Contents,
        resources: &mut Resources,
    ) -> Result<(Contents, MaterialUpdates), LoadError> {
        self.read_text_from(path, file, old, resources, false)
    }

    /// The text is `remote` if it comes from another computer.
    fn read_text_from(
        &self,
        path: &Path,
        file: &str,
        old: &Contents,
        resources: &mut Resources,
        remote: bool,
    ) -> Result<(Contents, MaterialUpdates), LoadError> {
        let error = |message: String| LoadError {
            path: path.to_owned(),
            kind: LoadErrorKind::Invalid(message),
        };
        let parsed = format::parse(file).map_err(|problem| error(problem.to_string()))?;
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
                    remote,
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
            remote,
        };
        let mut reader = Reader {
            types: &self.types,
            file,
            prefabs: Vec::new(),
            hint: "; prefabs can use those above them",
        };
        for (name, fields) in parsed.prefabs.0 {
            let prefab = reader.read_entity(&fields, EntityData::default(), &mut context);
            let prefab = prefab.map_err(|problem| error(problem.to_string()))?;
            reader.prefabs.push((name, prefab));
        }
        reader.hint = "";
        for fields in parsed.entities {
            let entity = reader.read_entity(&fields, EntityData::default(), &mut context);
            let entity = entity.map_err(|problem| error(problem.to_string()))?;
            contents.entities.push(entity);
        }
        contents.prefabs = reader.prefabs;
        contents.state = parsed.state.map(str::to_owned);
        Ok((contents, updates))
    }

    pub fn add(&self, entity: Entity, scene: SceneId, world: &mut World) {
        let origin = Origin {
            scene,
            prefab: None,
            index: None,
        };
        // It may be despawned by now, or have been moved to another scene.
        let _ = world.insert(entity, origin);
    }

    /// What the game has added to a file.
    pub fn state<T: DeserializeOwned>(&self, id: SceneId) -> Result<Option<T>, LoadError> {
        let Some(scene) = self.loaded.get(&id) else {
            return Ok(None);
        };
        let state = scene.contents.state.as_deref();
        let state = state.map(|state| format::parse_part(state, state));
        state.transpose().map_err(|problem| LoadError {
            path: scene.path.clone(),
            kind: LoadErrorKind::Invalid(format!("state: {}", problem.message)),
        })
    }

    /// Writes the current state of a scene's entities to a file. Without a new `state`, the
    /// old one stays.
    pub fn save(
        &mut self,
        id: SceneId,
        path: &Path,
        state: Option<String>,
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
        let save = || {
            let directory = path.parent().unwrap_or(Path::new(""));
            // An empty path means the current directory.
            let directory = std::path::absolute(directory.join("."))?;
            fs::create_dir_all(&directory)?;
            let directory = directory.canonicalize()?;
            let library = &*resources.library;
            let (mut text, described) = self.describe(id, &scene, &directory, world, library);
            text.state = state.or_else(|| scene.contents.state.clone());
            write_file(path, &text.to_string())?;

            if absolute(path) == scene.path {
                // From now on, look for differences to this version.
                resources.library.watcher.ignore_change(&scene.path);
                let read = self.read(&scene.path, &scene.contents, &mut resources);
                scene.contents = read.map_err(std::io::Error::other)?.0;
                scene.entities = described.iter().map(Described::tree).collect();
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
    ) -> (SceneText, Vec<Described>) {
        let mut text = SceneText {
            materials: self.describe_materials(scene, directory, library),
            ..Default::default()
        };
        let context = SaveContext {
            library,
            directory,
            materials: &scene.contents.handles,
        };
        let described_prefabs = self.describe_prefabs(id, scene, &context);
        for (i, (name, prefab)) in described_prefabs.iter().enumerate() {
            let prefab = prefab.to_text(&described_prefabs[..i]);
            text.prefabs.push((name.clone(), prefab));
        }

        let describer = Describer::new(&self.types, members(id, world), world, &context);
        // Keep the order of the file. Entities that the game added follow after it.
        let mut entities = describer.roots();
        let order: BTreeMap<_, _> = scene.entities.iter().map(|t| t.entity).zip(0..).collect();
        entities.sort_by_key(|entity| (order.get(entity).copied().unwrap_or(usize::MAX), *entity));
        let entities = entities
            .into_iter()
            .map(|entity| describer.describe(entity));
        let entities: Vec<_> = entities.collect();
        let texts = entities.iter().map(|e| e.to_text(&described_prefabs));
        text.entities = texts.collect();
        (text, entities)
    }

    fn describe_materials(
        &self,
        scene: &LoadedScene,
        directory: &Path,
        library: &Library,
    ) -> Vec<(String, String)> {
        let mut described = Vec::new();
        let old_directory = scene.path.parent().unwrap_or(Path::new(""));
        for (name, material) in &scene.contents.materials {
            let material = material.clone().map_textures(|path| {
                let path = loading::resolve(&path, old_directory, &library.assets);
                loading::describe(&absolute(&path), directory, &library.assets)
            });
            match format::to_text(&material) {
                Ok(material) => described.push((name.clone(), material)),
                Err(error) => log::warn!("material `{name}` is not saved: {error}"),
            }
        }

        described
    }

    /// What entities from the prefabs are like at first.
    fn describe_prefabs(
        &self,
        id: SceneId,
        scene: &LoadedScene,
        context: &SaveContext,
    ) -> Vec<(String, Described)> {
        let mut described = Vec::new();
        for (name, prefab) in &scene.contents.prefabs {
            // Paths can be different in the new file.
            let mut world = World::new();
            let Tree { entity, .. } = spawn(id, prefab, None, &mut world);
            let describer = Describer::new(&self.types, members(id, &world), &world, context);
            described.push((name.clone(), describer.describe(entity)));
        }
        described
    }
}

/// Reads the entities of a file.
struct Reader<'a> {
    types: &'a [ComponentType],
    file: &'a str,
    /// Those read so far.
    prefabs: Vec<(String, EntityData)>,
    /// Added to the message about a missing prefab.
    hint: &'static str,
}

impl Reader<'_> {
    /// `data` contains what the entity has already.
    fn read_entity(
        &self,
        fields: &Fields,
        mut data: EntityData,
        context: &mut LoadContext,
    ) -> Result<EntityData, Problem> {
        if let Some(part) = fields.get(PREFAB) {
            let name: String = format::parse_part(self.file, part)?;
            let Some(prefab) = find_prefab(&self.prefabs, &name) else {
                let message = format!("there is no prefab `{name}`{}", self.hint);
                return Err(Problem::new(self.file, part, message));
            };
            data.clone_from(prefab);
            data.prefab = Some(name);
        }
        for (name, part) in &fields.0 {
            if ![PREFAB, CHILDREN].contains(&name.as_str()) {
                let value = self.read_component(name, part, context)?;
                data.components.insert(name.clone(), value);
            }
        }
        if let Some(part) = fields.get(CHILDREN) {
            let inherited = data.children.len();
            for fields in format::parse_part::<Vec<Fields>>(self.file, part)? {
                // The name of a child of the prefab refers to that one.
                let known = match fields.get("name") {
                    Some(name) => {
                        let name = self.read_component("name", name, context)?;
                        let mut children = data.children[..inherited].iter();
                        children.position(|child| child.name() == Some(&name.text))
                    }
                    None => None,
                };
                let start = known.map(|i| data.children[i].clone());
                let child = self.read_entity(&fields, start.unwrap_or_default(), context)?;
                match known {
                    Some(i) => data.children[i] = child,
                    None => data.children.push(child),
                }
            }
        }
        Ok(data)
    }

    fn read_component(
        &self,
        name: &str,
        part: &str,
        context: &mut LoadContext,
    ) -> Result<Value, Problem> {
        let Some(component) = self.types.iter().find(|known| known.name == *name) else {
            let known: Vec<_> = self.types.iter().map(|known| &*known.name).collect();
            let known = known.join(", ");
            let message = format!("unknown component `{name}`; there are {known}");
            return Err(Problem::new(self.file, part, message));
        };
        let (text, insert) = (component.load)(self.file, part, context).map_err(|problem| {
            let message = format!("{name}: {}", problem.message);
            Problem { message, ..problem }
        })?;
        Ok(Value { text, insert })
    }
}

fn find_prefab<'a, T>(prefabs: &'a [(String, T)], name: &str) -> Option<&'a T> {
    let (_, prefab) = prefabs.iter().find(|(known, _)| known == name)?;
    Some(prefab)
}

/// Converts the entities of a scene to text.
struct Describer<'a> {
    types: &'a [ComponentType],
    world: &'a World,
    context: &'a SaveContext<'a>,
    /// All entities of the scene, each with its children that belong to the scene too.
    children: BTreeMap<Entity, Vec<Entity>>,
}

/// The current state of an entity.
struct Described {
    entity: Entity,
    prefab: Option<String>,
    index: Option<usize>,
    /// By name, in the order of the component types.
    components: Vec<(String, String)>,
    /// Those that came from a file are in their original order. Others follow.
    children: Vec<Described>,
}

impl<'a> Describer<'a> {
    fn new(
        types: &'a [ComponentType],
        members: Vec<Entity>,
        world: &'a World,
        context: &'a SaveContext<'a>,
    ) -> Self {
        let mut children: BTreeMap<_, _> = members.iter().map(|e| (*e, Vec::new())).collect();
        for entity in members {
            if let Some(parent) = world.get::<Parent>(entity)
                && let Some(siblings) = children.get_mut(&parent.0)
            {
                siblings.push(entity);
            }
        }
        Self {
            types,
            world,
            context,
            children,
        }
    }

    fn roots(&self) -> Vec<Entity> {
        let is_root = |entity: &&Entity| {
            let parent = self.world.get::<Parent>(**entity);
            parent.is_none_or(|parent| !self.children.contains_key(&parent.0))
        };
        self.children.keys().filter(is_root).copied().collect()
    }

    fn describe(&self, entity: Entity) -> Described {
        let origin = self.world.get::<Origin>(entity);
        let siblings = self.children.get(&entity).into_iter().flatten();
        let mut children: Vec<_> = siblings.map(|child| self.describe(*child)).collect();
        children.sort_by_key(|child| (child.index.unwrap_or(usize::MAX), child.entity));
        // The game may have brought together children of different entities.
        for i in 1..children.len() {
            let (before, rest) = children.split_at_mut(i);
            if before.iter().any(|child| child.index == rest[0].index) {
                rest[0].index = None;
            }
        }
        children.sort_by_key(|child| (child.index.unwrap_or(usize::MAX), child.entity));
        Described {
            entity,
            prefab: origin.as_ref().and_then(|origin| origin.prefab.clone()),
            index: origin.as_ref().and_then(|origin| origin.index),
            components: self.describe_components(entity),
            children,
        }
    }

    fn describe_components(&self, entity: Entity) -> Vec<(String, String)> {
        // Its parent is not in the file, so its place must be relative to the world.
        let parent = self.world.get::<Parent>(entity);
        let alone = parent.is_some_and(|parent| !self.children.contains_key(&parent.0));
        let mut components = Vec::new();
        let mut made = Vec::new();
        for component in self.types {
            if !component.makes.is_empty() && (component.has)(self.world, entity) {
                made.extend(component.makes);
            }
        }
        for component in self.types {
            let name = &component.name;
            if alone && name == "bone" || made.contains(&&**name) {
                continue;
            }
            let text = (component.save)(self.world, entity, self.context);
            match text {
                Some(Some(_)) if alone && name == "transform" => {
                    let place = world_transform(self.world, entity);
                    let place = TransformData::new(&place.unwrap_or_default());
                    components.extend(format::to_text(&place).ok().map(|t| (name.clone(), t)));
                }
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

impl Described {
    fn name(&self) -> Option<&str> {
        let (_, name) = self.components.iter().find(|(name, _)| name == "name")?;
        Some(name)
    }

    fn tree(&self) -> Tree {
        Tree {
            entity: self.entity,
            children: self.children.iter().map(Self::tree).collect(),
        }
    }

    /// Mentions only what is different from the entity's prefab, if possible.
    fn to_text(&self, prefabs: &[(String, Self)]) -> EntityText {
        if let Some(name) = &self.prefab
            && let Some(prefab) = find_prefab(prefabs, name)
            && let Some(mut text) = self.difference(prefab, prefabs)
        {
            // Right after the entity's name.
            let named = text.components.first().is_some_and(|(n, _)| n == "name");
            let prefab = (PREFAB.to_owned(), format::quoted(name));
            text.components.insert(usize::from(named), prefab);
            return text;
        }
        EntityText {
            components: self.components.clone(),
            children: self.children.iter().map(|c| c.to_text(prefabs)).collect(),
        }
    }

    /// What to write if `base` is already there. `None` if a file cannot say it.
    fn difference(&self, base: &Self, prefabs: &[(String, Self)]) -> Option<EntityText> {
        let has = |(name, _): &(String, String)| self.components.iter().any(|(n, _)| n == name);
        if !base.components.iter().all(has) {
            return None;
        }
        let new = self.components.iter();
        let mut text = EntityText {
            components: new
                .filter(|c| !base.components.contains(c))
                .cloned()
                .collect(),
            children: Vec::new(),
        };

        let (inherited, added) = self.children.split_at_checked(base.children.len())?;
        for (index, (child, base_child)) in inherited.iter().zip(&base.children).enumerate() {
            if child.index != Some(index) {
                return None;
            }
            let mut difference = child.difference(base_child, prefabs)?;
            if difference.components.is_empty() && difference.children.is_empty() {
                continue;
            }
            // Only a name can tell which child this is about.
            let name = child.name()?;
            let same_name = base.children.iter().filter(|c| c.name() == Some(name));
            if base_child.name() != Some(name) || same_name.count() > 1 {
                return None;
            }
            let name = ("name".to_owned(), name.to_owned());
            difference.components.insert(0, name);
            text.children.push(difference);
        }
        for child in added {
            let ambiguous = child.name().is_some()
                && base
                    .children
                    .iter()
                    .any(|known| known.name() == child.name());
            if ambiguous {
                return None;
            }
            text.children.push(child.to_text(prefabs));
        }
        Some(text)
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

/// Spawns an entity and its children. `place` is its parent, and its position among the
/// children of that.
fn spawn(
    id: SceneId,
    data: &EntityData,
    place: Option<(Entity, usize)>,
    world: &mut World,
) -> Tree {
    let entity = world.spawn(Origin {
        scene: id,
        prefab: data.prefab.clone(),
        index: place.map(|(_, index)| index),
    });
    if let Some((parent, _)) = place {
        let _ = world.insert(entity, Parent(parent));
    }
    for value in data.components.values() {
        (value.insert)(world, entity);
    }
    let children = data.children.iter().enumerate();
    let children = children.map(|(i, child)| spawn(id, child, Some((entity, i)), world));
    Tree {
        entity,
        children: children.collect(),
    }
}

fn despawn(tree: &Tree, world: &mut World) {
    let _ = world.despawn(tree.entity);
    for child in &tree.children {
        despawn(child, world);
    }
}

impl EntityData {
    /// As text.
    fn name(&self) -> Option<&str> {
        Some(&self.components.get("name")?.text)
    }
}

fn same_entity(a: &EntityData, b: &EntityData) -> bool {
    a.components.len() == b.components.len()
        && a.children.len() == b.children.len()
        && similarity(a, b) == a.components.len() + a.children.len()
}

/// The number of equal components and children.
fn similarity(a: &EntityData, b: &EntityData) -> usize {
    let same = |(name, value): &(&String, &Value)| {
        let other = b.components.get(*name);
        other.is_some_and(|other| other.text == value.text)
    };
    let children = a.children.iter().zip(&b.children);
    let same_children = children.filter(|(a, b)| same_entity(a, b));
    a.components.iter().filter(same).count() + same_children.count()
}

/// Finds the old version of every new entity.
fn match_entities(old: &[EntityData], new: &[EntityData]) -> Vec<Option<usize>> {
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
    let old_names: Vec<_> = old.iter().map(EntityData::name).collect();
    let new_names: Vec<_> = new.iter().map(EntityData::name).collect();
    find(&mut matches, &|o, n| {
        old_names[o].is_some() && old_names[o] == new_names[n]
    });
    // Those that did not change must not be mistaken for others.
    let unnamed = |o: usize, n: usize| old_names[o].is_none() && new_names[n].is_none();
    find(&mut matches, &|o, n| {
        unnamed(o, n) && same_entity(&old[o], &new[n])
    });

    for (n, found) in matches.iter_mut().enumerate() {
        if found.is_some() || new_names[n].is_some() {
            continue;
        }
        let candidates = rest.iter().enumerate().filter(|(_, o)| unnamed(**o, n));
        let scored = candidates.map(|(position, o)| {
            let score = similarity(&old[*o], &new[n]);
            (score, std::cmp::Reverse(position))
        });
        if let Some((1.., std::cmp::Reverse(position))) = scored.max() {
            *found = Some(rest.remove(position));
        }
    }
    matches
}
