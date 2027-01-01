# Physics

Give an entity a `Collider`, and other things bump into it. Add a `RigidBody`, and it moves. Add a
`Velocity` to throw it, or to read its speed.

![An explosion throws a pyramid of crates apart](images/explosion.jpg)

```rust
use l2_engine::{Engine, Transform, math::Vec3};
use l2_engine::physics::{Collider, RigidBody, Velocity};

fn throw_ball(engine: &mut Engine) {
    engine.world.spawn((
        Transform::from_translation(Vec3::Y * 2.0),
        Collider { bounciness: 0.8, ..Collider::sphere(0.1) },
        RigidBody::dynamic(),
        Velocity { linear: Vec3::X * 10.0, ..Default::default() },
    ));
}
```

This ball is invisible until it also gets a `MeshRenderer` or `ModelRenderer`.

The components are the truth: change, add or remove them at any time, and the simulation follows.
It advances after every `Game::fixed_update`. All fields are in the
[component reference](scene-components.md#collider).

## Kinds of bodies

| Setup | Behavior | Examples |
|-------|----------|----------|
| `Collider` only | Stands still | Walls, ground |
| With a dynamic `RigidBody` | Moved by gravity, collisions and impulses | Crates, balls |
| With a kinematic `RigidBody` | Moved only by changing its `Transform` in `fixed_update`; pushes others and is never pushed back | Lifts, platforms |
| `sensor: true` | Reports contacts without stopping anything | Triggers |

People are special: a [character](characters.md) needs neither a collider nor a body.

### Bodies with several parts

Colliders of children belong to the nearest parent that has a `RigidBody`. A table is one entity with
a `RigidBody`, whose children are the top and the legs with a collider each. Collisions and raycasts
report the part that was hit, and every method that expects a body also accepts a part.

## Collisions

Read these in `fixed_update`, to see each one exactly once:

```rust
use l2_engine::Engine;

fn hard_hits(engine: &Engine) {
    for collision in engine.physics.collisions() {
        let Some(impact) = collision.impact else {
            continue; // They stopped touching, or one is a sensor.
        };
        if collision.started && impact.speed > 3.0 {
            println!("{:?} at {}", collision.entities, impact.position);
        }
    }
}
```

`Collision::other(entity)` returns the entity on the other side. An entity in here may have been
despawned since.

For a trigger, check `collision.sensor` and `collision.started`.

## Forces

| Method of `Physics` | Effect |
|---------------------|--------|
| `apply_impulse(entity, impulse)` | Pushes at the center of mass, in kg·m/s |
| `apply_impulse_at(entity, impulse, point)` | Pushes at a point in the world, which also turns the body |
| `mass(entity)` | Kilograms of a dynamic body or ragdoll. `None` before the first step. |
| `gravity` (field) | Acceleration of everything, in m/s² |

For a lasting force, apply `force * fixed_delta` in every fixed update.

## Raycasts

```rust
use l2_engine::{Engine, ecs::Entity, math::Vec3, physics::RayHit};

/// What someone looks at, other than themselves.
fn looked_at(engine: &Engine, own: Entity, eyes: Vec3, forward: Vec3) -> Option<RayHit> {
    engine.physics.raycast_where(eyes, forward, 50.0, |entity| entity != own)
}
```

| Method | Finds |
|--------|-------|
| `raycast(origin, direction, max_distance)` | The first collider. Sensors are ignored. |
| `raycast_where(…, accept)` | The same, passing through what `accept` refuses |
| `raycast_delayed(…, delay, accept)` | The same, with people where they were a moment ago; see [Multiplayer](multiplayer.md#shooting-at-what-you-see) |
| `is_clear(from, to)` | Whether one can see from one point to the other |
| `find_rope(origin, direction, max_distance, margin)` | The first rope. Other rays do not see ropes. |

A `RayHit` has the entity, point, normal and distance. If a person was hit, `body_part` tells where.

## Joints

A `Joint` connects its entity to something: by default to the nearest parent with a body, and without
one to the place where it is. It can also name an entity. This is a door that falls shut:

```ron
(
    transform: (translation: (2, 0, 0)),
    rigid_body: (),
    joint: (
        kind: Hinge(axis: (0, 1, 0), range: (-100, 100)),
        motor: (goal: Position(0), force: 12),
    ),
    // The hinge is where the entity is. The door reaches from there along X.
    children: [(prefab: "crate", transform: (translation: (0.5, 1, 0), scale: (1, 2, 0.05)))],
)
```

- Place things where they are when the joint is at 0, such as a closed door.
- `Motor::to_position` goes somewhere and holds it. `Motor::with_speed` keeps moving; a weak motor with
  a speed of 0 acts like friction.
- `Physics::joint_position(entity)` tells how far a hinge or slider has moved.
- An entity has only one joint. To hold something at both ends, give the thing at the other end a
  joint to it.
- With a `strength`, the joint breaks. `Physics::broken()` lists what broke in the latest step.

## Ropes

![A swing, a crate and a loose rope hang from a wooden frame](images/ropes.jpg)

A `Rope` begins at its entity, and ends at a fixed point, at another body, or nowhere.

```ron
// Hangs from the ceiling.
(
    prefab: "crate",
    name: "cargo",
    transform: (translation: (5, 1, 0)),
    rope: (at: (0, 0.5, 0), to: Point((5, 3, 0)), material: "wood"),
)
```

- A dynamic body hangs on its rope, however heavy it is. An entity without a body is what the rope is
  tied to.
- Ropes bend around things. Around a corner, they hold less weight and stretch.
- To cut one, find it with `find_rope` and call `cut_rope`:

```rust
use l2_engine::{Engine, math::Vec3};

fn shoot_ropes(engine: &mut Engine, from: Vec3, direction: Vec3, reach: f32) {
    // Within 2 cm of the bullet's path.
    if let Some(hit) = engine.physics.find_rope(from, direction, reach, 0.02) {
        engine.physics.cut_rope(hit.entity, hit.point);
    }
}
```

`find_rope` does not check for walls. Pass the distance of a raycast as `reach`.

## Good to know

- Keep the size of dynamic things between a few centimeters and a few meters. Set `continuous` for
  smaller ones that move fast, such as casings.
- Prefer `ConvexHull` for props, and `Mesh` for level geometry. A `Mesh` has no inside.
- Particles and liquids collide with simpler versions of these shapes, and pass through a `Mesh`. See
  [Rendering](rendering.md#particles-liquids-and-decals).
- `Geometry::new` makes shapes from your own triangles, and `Engine::load_geometry` reads a model.
- `Physics::step` is public so that tests can run it without a window.
