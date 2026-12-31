# Entities and components

An *entity* is an id. *Components* are plain Rust values attached to it. *Systems* are ordinary
functions that go through a `World`; there is no scheduler, so you call them in the order you want.

```rust
use l2_engine::{Engine, Transform, ecs::{Component, World}, math::Vec3};

struct Drift(Vec3);
impl Component for Drift {}

fn drift(world: &World, dt: f32) {
    for (transform, drift) in world.query::<(&mut Transform, &Drift)>().iter() {
        transform.translation += drift.0 * dt;
    }
}

// Call this from `Game::fixed_update`.
fn fixed_update(engine: &mut Engine) {
    drift(&engine.world, engine.time.fixed_delta());
}
```

`Component` has to be implemented by hand, so that a value of the wrong type is not attached by
accident. It requires `Send + Sync + 'static`.

## Working with a world

| Operation | Call | Needs |
|-----------|------|-------|
| Create | `world.spawn((A, B))` | `&mut World` |
| Delete | `world.despawn(entity)` | `&mut World` |
| Add or replace components | `world.insert(entity, (A, B))` | `&mut World` |
| Remove a component | `world.remove::<A>(entity)` | `&mut World` |
| Read or write one component | `world.get::<A>(entity)`, `get_mut` | `&World` |
| Go through many | `world.query::<(&A, &mut B)>().iter()` | `&World` |
| Check for existence | `world.contains(entity)` | `&World` |

A bundle is one component or a tuple of up to eight bundles. Tuples can be nested. Ids of despawned
entities never become valid again, so it is safe to keep them.

## Queries

| Item | Yields |
|------|--------|
| `&T`, `&mut T` | The component. Entities without it are skipped. |
| `Option<Q>` | The item if the entity has it, without skipping the entity. |
| `Entity` | The id. |
| A tuple | Up to eight of these, which can be tuples themselves. |

Filters select entities without borrowing the component:

```rust
use l2_engine::{Hidden, Transform, ecs::{Component, Entity, With, Without, World}};

struct Enemy;
impl Component for Enemy {}

fn visible_enemies(world: &World) -> Vec<Entity> {
    let mut query = world.query_filtered::<(Entity, &Transform), (With<Enemy>, Without<Hidden>)>();
    query.iter().map(|(entity, _)| entity).collect()
}
```

The order of the results is not defined.

## Borrowing

Component access is checked at run time, like a `RefCell`. Two queries can be alive together as
long as they do not write what the other uses *for entities with the same set of components*.
Otherwise, the second one panics.

A borrow lasts until the query, or the `Ref` or `RefMut` from `get` and `get_mut`, is dropped. If
you hit a panic, `drop` the first borrow earlier or put it into a block of its own.

Spawning, despawning, inserting and removing need `&mut World`, which you do not have during a
query. Collect the changes in `Commands`, and apply them afterwards:

```rust
use l2_engine::ecs::{Commands, Component, Entity, World};

struct Lifetime(f32);
impl Component for Lifetime {}

fn expire(world: &mut World, dt: f32) {
    let mut commands = Commands::new();
    for (entity, lifetime) in world.query::<(Entity, &mut Lifetime)>().iter() {
        lifetime.0 -= dt;
        if lifetime.0 <= 0.0 {
            commands.despawn(entity);
        }
    }
    commands.apply(world);
}
```

Commands for entities that no longer exist are skipped. `Commands::queue` takes any closure.

## Performance

Entities with the same component types share an *archetype*, which stores each type in an array of
its own. Queries are therefore fast. Adding or removing a component moves the entity to another
archetype, so prefer changing a value over toggling a marker component every frame.

## Parents and children

An entity with a `Parent` has a `Transform` that is relative to it. It moves, turns and grows with
the parent, and is despawned with it.

```rust
use l2_engine::{Transform, ecs::World, hierarchy::{Parent, world_transform}, math::Vec3};

let mut world = World::new();
let car = world.spawn(Transform::from_translation(Vec3::X * 10.0));
let wheel = world.spawn((Transform::from_translation(Vec3::Z), Parent(car)));

let place = world_transform(&world, wheel).unwrap();
assert_eq!(place.translation, Vec3::new(10.0, 0.0, 1.0));
```

| Function in `hierarchy` | Purpose |
|-------------------------|---------|
| `world_transform(world, entity)` | Where an entity really is. `None` if a parent is missing. |
| `attach(world, child, parent)` | Set the parent without moving the child in the world. |
| `attach_to_bone(world, child, parent, bone)` | The same, for a bone of the parent's model. |
| `detach(world, child)` | Remove the parent without moving the child. |
| `children(world, entity)` | Direct children. This looks at every child in the world. |
| `lineage(world, entity)` | The entity, its parent, and so on. |

Inserting `Parent` directly keeps the numbers in the transform, so the entity jumps. Use `attach`
to pick something up.

Orphans are despawned after `fixed_update` and before drawing, not at the moment the parent goes.

## Components of the engine

Those that scene files can contain are in the
[scene component reference](scene-components.md). These exist only in code:

| Component | Purpose |
|-----------|---------|
| `PreviousTransform` | The transform before the latest fixed update, for smooth drawing. |
| `Hidden` | Keeps an entity and its children from being drawn. Everything else goes on. |
| `hierarchy::Parent` | Written as `children` in scene files. |
| `scene::Local` | Keeps an entity from being shared in multiplayer. |
| `multiplayer::Mirrored` | On guests: this entity follows the one of the host. |
