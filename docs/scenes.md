# Scenes

A scene file describes entities in text. It is written in [RON](https://github.com/ron-rs/ron),
which looks much like Rust. By convention, the files end in `.scene.ron` or `.ron`.

```ron
(
    materials: {
        "wood": (base_color: (0.3, 0.15, 0.06), roughness: 0.6),
    },
    // Components that several entities have in common.
    prefabs: {
        "crate": (
            mesh: (shape: Cube(size: 1), material: "wood"),
            collider: (),
            rigid_body: (),
        ),
    },
    entities: [
        (name: "lamp", transform: (translation: (0, 3, 0)), light: (color: (20, 11, 5))),
        (prefab: "crate", transform: (translation: (2, 0.5, 0), rotation: (0, 45, 0))),
        // This one replaces a component of the prefab.
        (prefab: "crate", transform: (translation: (4, 1, 0)), rigid_body: (kind: Kinematic)),
    ],
)
```

| Section | Contents |
|---------|----------|
| `materials` | Named materials. Fields are those of [`Material`](rendering.md#materials); textures are paths. |
| `prefabs` | Named templates for entities. |
| `entities` | What is spawned when the scene is loaded. |
| `state` | Belongs to the game. Written by `save_game`. |

All of them are optional.

An entity is a list of components by name. The
[component reference](scene-components.md) has all of them. Fields that are left out have their
usual value.

## How values are written

| Value | Notation |
|-------|----------|
| Vector | `(1, 2.5, 0)` |
| Rotation of a transform | Degrees around X, Y and Z: `(0, 45, 0)`. Z is applied first, then X, then Y. |
| Scale | One number, or a vector. |
| Color | Linear red, green and blue: `(0.3, 0.15, 0.06)`. Material colors can have an alpha as a fourth number. |
| Enum | `Kinematic`, `Sphere(radius: 0.5)` |
| Optional value | Just the value. `Some` is not needed. |
| Path | Starts at the directory of the scene file, or at the game's assets with `assets:`, for example `"assets:sounds/hum.wav"`. |

## Prefabs

A prefab can use prefabs that are *above* it in the file, for itself or for its children.

An entity takes over all components and children of its prefab. A component that the entity has
itself replaces the one of the prefab **as a whole**; its fields are not merged. With
`rigid_body: (gravity_scale: 0.5)`, the other fields have their usual values, not those of the
prefab.

A prefab can also be spawned from code. The components in the bundle take precedence:

```rust
use l2_engine::{Engine, Transform, ecs::Entity, math::Vec3, scene::SceneId};

fn drop_crate(engine: &mut Engine, scene: SceneId) -> Option<Entity> {
    let place = Transform::from_translation(Vec3::Y * 5.0);
    engine.spawn_prefab(scene, "crate", place)
}
```

## Children

`children` contains entities that belong to the outer one. Their transforms are relative to it.

```ron
(
    prefabs: {
        "car": (
            rigid_body: (),
            children: [
                (name: "body", collider: (shape: Cuboid(size: (2, 1, 4)))),
                (name: "headlight", transform: (translation: (0, 0, -2)), light: ()),
            ],
        ),
    },
    entities: [
        (
            prefab: "car",
            transform: (translation: (0, 1, 0)),
            children: [
                // Changes the prefab's child with this name.
                (name: "headlight", light: (color: (30, 5, 5))),
                // Adds another child.
                (name: "trailer hitch", transform: (translation: (0, 0, 2))),
            ],
        ),
    ],
)
```

Give children a name if entities should be able to change them.

## Loading from code

| Method of `Engine` | Purpose |
|--------------------|---------|
| `load_scene(path)` | Spawns the entities, and returns a `SceneId`. If anything is wrong, nothing is spawned. |
| `unload_scene(id)` | Despawns everything from the scene, including what was spawned from its prefabs. |
| `spawn_prefab(id, name, bundle)` | Spawns an entity from a prefab. |
| `add_to_scene(entity, id)` | Makes an entity part of a scene, so that it is saved and unloaded with it. |
| `save_scene(id, path)` | Writes the scene the way it is right now. |
| `save_game(id, path, &state)` | The same, with data of the game. |
| `scene_state::<T>(id)` | Gets that data back after loading. |

Several scenes can be loaded at once. Loading blocks the game; see
[loading in the background](shipping.md#loading-in-the-background) for a loading screen.

To find an entity, look for its `Name`:

```rust
use l2_engine::{ecs::{Entity, World}, scene::Name};

fn find(world: &World, name: &str) -> Option<Entity> {
    let mut entities = world.query::<(Entity, &Name)>();
    let found = entities.iter().find(|(_, known)| known.0 == name);
    found.map(|(entity, _)| entity)
}
```

## Your own components

A component that implements `Clone`, `Serialize` and `Deserialize` can be used in scenes once it is
registered. Register all components in `Game::register`, which runs before `Game::new`. Add
`serde.workspace = true` to the dependencies of your game for this.

```rust
use l2_engine::{Engine, ecs::Component, math::Vec3};
use serde::{Deserialize, Serialize};

/// Radians per second around each axis.
#[derive(Clone, Serialize, Deserialize)]
struct Spin(Vec3);
impl Component for Spin {}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Health {
    amount: f32,
    /// Not written into files.
    #[serde(skip)]
    just_hit: bool,
}
impl Component for Health {}

impl Default for Health {
    fn default() -> Self {
        Self { amount: 1.0, just_hit: false }
    }
}

fn register(engine: &mut Engine) {
    // In files: `spin: (0, 0.5, 0)`
    engine.register_component::<Spin>("spin");
    // In files: `health: ()` or `health: (amount: 0.5)`
    engine.register_component::<Health>("health");
}
```

`deny_unknown_fields` turns typos into errors. `default` lets files leave out fields.

The names in files must be unique, and `prefab` and `children` are reserved. Components without a
registration still work in code, but are neither loaded nor saved.

### Components that refer to files

Implement `SceneComponent` by hand if a component contains something that is loaded from another
file. `Data` is what is written in the file:

```rust
use l2_engine::{BoxError, audio::Sound, ecs::Component};
use l2_engine::scene::{LoadContext, SaveContext, SceneComponent};

#[derive(Clone)]
struct Bell(Sound);
impl Component for Bell {}

// In files: `bell: "ding.wav"`
impl SceneComponent for Bell {
    type Data = String;

    fn load(path: String, context: &mut LoadContext) -> Result<Self, BoxError> {
        Ok(Self(context.sound(&path)?))
    }

    fn save(&self, context: &SaveContext) -> Option<String> {
        context.sound_path(&self.0)
    }
}
```

`LoadContext` finds sounds, models, geometry, textures, meshes and materials. `SaveContext` does the
opposite, and returns `None` for what did not come from a file.

If your game derives other components from this one, such as a mesh with a random shape, list their
names in `SceneComponent::MAKES`. They are then left out of saved files.
[`glass.rs`](../sandbox/src/glass.rs) does this for shards.

## Saved games

A saved game is a scene file with the current state of all entities, plus whatever your game adds:

```rust
use l2_engine::{BoxError, Engine, scene::SceneId};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Progress {
    score: u32,
    time_of_day: f32,
}

fn save(engine: &mut Engine, scene: SceneId, progress: &Progress) -> Result<(), BoxError> {
    let path = engine.files.user("quick.scene.ron");
    engine.save_game(scene, path, progress)?;
    Ok(())
}

fn load(engine: &mut Engine, old: SceneId) -> Result<(SceneId, Progress), BoxError> {
    let scene = engine.load_scene(engine.files.user("quick.scene.ron"))?;
    engine.unload_scene(old);
    let progress = engine.scene_state(scene)?.unwrap_or_default();
    Ok((scene, progress))
}
```

What is saved:

- Entities from the scene's file, from its prefabs, and those passed to `add_to_scene`. Other
  entities are not.
- Components that are registered. Put `#[serde(skip)]` on fields that should not last.
- Only differences to the prefab, where possible.

A component that cannot be described, for example a mesh generated in code, is left out with a
warning in the log. To list saved games without loading them, read their data with
`scene::saved_state::<T>(path)`.

## Live reloading

This is about files. [Rust code](live-reloading.md) can also change while the game runs.

In debug builds, scenes, models, textures and sounds are loaded again when their files change.
Switch this with `Engine::set_live_reload`. Music and fonts are not reloaded.

- Only what is different in the file is applied, component by component. Everything else stays as
  the game has left it.
- Entities with a `name` are always recognized. Others are matched by similarity.
- An entity that the game has despawned stays away until its description changes.
- If the new version has a mistake, the scene stays as it is. The problem is logged, and listed in
  `Engine::reload_errors` until it is fixed.

`Engine::reloaded` lists the files that were reloaded in this frame. Check it if your game adds
things to a scene after loading.

## Common mistakes

Errors contain the line and column.

| Message | Cause |
|---------|-------|
| ``unknown component `helth` `` | A typo, or `register_component` was not called before `load_scene`. The message lists all known names. |
| ``Unexpected field named `scal` `` | A typo in a field. |
| ``there is no prefab `a`; prefabs can use those above them`` | Move the prefab further up. |
| ``there is no material `blue` `` | Add it to `materials` of the same file. |
| `could not load …` | The path starts at the scene file. Use `assets:` for paths that start at the assets. |
| ``there already is a component called …`` (panic) | The name was registered twice, or belongs to the engine. |
