//! Shows a scene on other computers. They get it as text, just like a file, and refer to its
//! entities by their order.

use std::path::Path;

use l2_assets::{LoadError, LoadErrorKind};
use l2_ecs::{Component, Entity, World};

use super::{
    Contents, Described, Describer, LoadContext, LoadedScene, Origin, Reader, Resources,
    SaveContext, SceneId, Scenes, Tree, apply_materials, component::ComponentType, format, spawn,
};
use crate::{
    hierarchy::{Parent, lineage},
    library::Library,
};

/// Keeps an entity that belongs to a [shared scene](crate::multiplayer), and its children,
/// from showing up on the computers of others.
///
/// This is for what does not matter to the game, such as the casings of a pistol: everyone can
/// have their own ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Local;

impl Component for Local {}

/// What the prefabs of a scene are like. Finding this out takes a while.
pub(crate) struct Prefabs(Vec<(String, Described)>);

/// An entity as text, with all entities that it consists of.
pub(crate) type Shared = (String, Vec<Entity>);

fn trees(described: &[Described]) -> Vec<Entity> {
    let mut entities = Vec::new();
    for described in described {
        entities.push(described.entity);
        entities.extend(trees(&described.children));
    }
    entities
}

fn spawned(trees: &[Tree]) -> Vec<Entity> {
    let mut entities = Vec::new();
    for tree in trees {
        entities.push(tree.entity);
        entities.extend(spawned(&tree.children));
    }
    entities
}

impl Scenes {
    /// All entities of a scene that others should see.
    pub fn shared_entities(&self, id: SceneId, world: &World) -> Vec<Entity> {
        let any_local = world.query::<&Local>().iter().next().is_some();
        let is_local = |entity: Entity| {
            let mut line = lineage(world, entity);
            line.any(|entity| world.get::<Local>(entity).is_some())
        };
        let mut query = world.query::<(Entity, &Origin)>();
        let members = query.iter().filter(|(_, origin)| origin.scene == id);
        let members = members.map(|(entity, _)| entity);
        members
            .filter(|entity| !any_local || !is_local(*entity))
            .collect()
    }

    /// The whole scene, as it is right now.
    pub fn share(&self, id: SceneId, world: &World, library: &Library) -> Option<Shared> {
        let scene = self.loaded.get(&id)?;
        let directory = &library.assets;
        let context = SaveContext {
            library,
            directory,
            materials: &scene.contents.handles,
        };
        let prefabs = self.describe_prefabs(id, scene, &context);
        let members = self.shared_entities(id, world);
        let describer = Describer::new(&self.types, members, world, &context);
        let roots = describer.roots().into_iter();
        let entities: Vec<_> = roots.map(|entity| describer.describe(entity)).collect();
        let mut text = format::SceneText {
            materials: self.describe_materials(scene, directory, library),
            ..Default::default()
        };
        for (i, (name, prefab)) in prefabs.iter().enumerate() {
            text.prefabs
                .push((name.clone(), prefab.to_text(&prefabs[..i])));
        }
        text.entities = entities.iter().map(|e| e.to_text(&prefabs)).collect();
        Some((text.to_string(), trees(&entities)))
    }

    pub fn share_prefabs(&self, id: SceneId, library: &Library) -> Option<Prefabs> {
        let scene = self.loaded.get(&id)?;
        let context = SaveContext {
            library,
            directory: &library.assets,
            materials: &scene.contents.handles,
        };
        Some(Prefabs(self.describe_prefabs(id, scene, &context)))
    }

    /// Entities of the scene, each with everything that belongs to it, except for what is not
    /// a member.
    pub fn share_entities(
        &self,
        id: SceneId,
        roots: &[Entity],
        members: Vec<Entity>,
        prefabs: &Prefabs,
        world: &World,
        library: &Library,
    ) -> Vec<Shared> {
        let Some(scene) = self.loaded.get(&id) else {
            return Vec::new();
        };
        let context = SaveContext {
            library,
            directory: &library.assets,
            materials: &scene.contents.handles,
        };
        let describer = Describer::new(&self.types, members, world, &context);
        let share = |root: &Entity| {
            let described = describer.describe(*root);
            let text = described.to_text(&prefabs.0).to_string();
            (text, trees(&[described]))
        };
        roots.iter().map(share).collect()
    }

    /// Spawns a scene that comes from another computer. Returns its entities in the order in
    /// which they were [shared](Self::share).
    pub fn load_shared(
        &mut self,
        text: &str,
        world: &mut World,
        mut resources: Resources,
    ) -> Result<(SceneId, Vec<Entity>), LoadError> {
        // There is no such file. This is only where paths start.
        let path = resources.library.assets.join("shared scene");
        let old = Contents::default();
        let (contents, updates) = self.read_text_from(&path, text, &old, &mut resources, true)?;
        apply_materials(updates, resources.renderer);
        let id = SceneId(self.count);
        self.count += 1;
        let entities = contents.entities.iter();
        let entities: Vec<_> = entities.map(|data| spawn(id, data, None, world)).collect();
        let all = spawned(&entities);
        let scene = LoadedScene {
            path,
            contents,
            entities,
            outdated: false,
            edited: false,
        };
        self.loaded.insert(id, scene);
        Ok((id, all))
    }

    /// Adds an entity from another computer to a scene that is from there as well.
    pub fn spawn_shared(
        &mut self,
        id: SceneId,
        text: &str,
        parent: Option<Entity>,
        world: &mut World,
        resources: Resources,
    ) -> Result<Vec<Entity>, LoadError> {
        let error = |message: String| LoadError {
            path: "shared entity".into(),
            kind: LoadErrorKind::Invalid(message),
        };
        let Some(scene) = self.loaded.get_mut(&id) else {
            return Err(error("its scene is not there".into()));
        };
        let fields = format::parse_part(text, text.trim_end().trim_end_matches(','));
        let fields = fields.map_err(|problem| error(problem.to_string()))?;
        let reader = Reader {
            types: &self.types,
            file: text,
            prefabs: std::mem::take(&mut scene.contents.prefabs),
            hint: "",
        };
        let mut context = LoadContext {
            library: resources.library,
            renderer: resources.renderer,
            directory: scene.path.parent().unwrap_or(Path::new("")),
            materials: &scene.contents.handles,
            remote: true,
        };
        let data = reader.read_entity(&fields, Default::default(), &mut context);
        scene.contents.prefabs = reader.prefabs;
        let data = data.map_err(|problem| error(problem.to_string()))?;
        let tree = spawn(id, &data, None, world);
        if let Some(parent) = parent {
            let _ = world.insert(tree.entity, Parent(parent));
        }
        Ok(spawned(&[tree]))
    }

    /// A component as text. `None` if the entity does not have it.
    pub fn component_text(
        &self,
        id: SceneId,
        name: &str,
        entity: Entity,
        world: &World,
        library: &Library,
    ) -> Option<String> {
        let context = SaveContext {
            library,
            directory: &library.assets,
            materials: &self.loaded.get(&id)?.contents.handles,
        };
        (self.component_type(name)?.save)(world, entity, &context)?
    }

    /// Changes, adds or removes a component.
    pub fn set_component(
        &self,
        id: SceneId,
        name: &str,
        text: Option<&str>,
        entity: Entity,
        world: &mut World,
        resources: Resources,
    ) -> Result<(), String> {
        let missing = || format!("there is no component `{name}`");
        let component = self.component_type(name).ok_or_else(missing)?;
        let scene = self.loaded.get(&id).ok_or("the scene is not there")?;
        let Some(text) = text else {
            (component.remove)(world, entity);
            return Ok(());
        };
        let mut context = LoadContext {
            library: resources.library,
            renderer: resources.renderer,
            directory: scene.path.parent().unwrap_or(Path::new("")),
            materials: &scene.contents.handles,
            remote: true,
        };
        let loaded = (component.load)(text, text, &mut context);
        let (_, insert) = loaded.map_err(|problem| problem.message)?;
        insert(world, entity);
        Ok(())
    }

    fn component_type(&self, name: &str) -> Option<&ComponentType> {
        self.types.iter().find(|known| known.name == name)
    }
}
