# Scene component reference

All components that [scene files](scenes.md) can contain without any registration. Values after `=`
are defaults. A component whose fields all have defaults can be written as `()`.

| Purpose | Components |
|---------|------------|
| Identity and place | [`name`](#name), [`transform`](#transform), [`bone`](#bone) |
| Visible things | [`mesh`](#mesh), [`model`](#model), [`light`](#light), [`decal`](#decal), [`particles`](#particles), [`liquid`](#liquid), [`view_model`](#view_model) |
| Characters | [`animation`](#animation), [`animation_events`](#animation_events), [`foot_placement`](#foot_placement), [`ragdoll`](#ragdoll), [`character`](#character), [`navigator`](#navigator) |
| Physics | [`collider`](#collider), [`rigid_body`](#rigid_body), [`velocity`](#velocity), [`joint`](#joint), [`rope`](#rope) |
| Sound | [`sound_source`](#sound_source) |

Two more names are not components: `prefab` and `children`. See [Scenes](scenes.md#prefabs).

## name

A string, by which the game, joints, ropes and children of prefabs are found.
Rust: `scene::Name`.

```ron
name: "west door"
```

## transform

Position, rotation and size, relative to the parent if there is one. Nearly every other component
needs it. Rust: `Transform`.

| Field | Default | Meaning |
|-------|---------|---------|
| `translation` | `(0, 0, 0)` | Meters |
| `rotation` | `(0, 0, 0)` | Degrees around X, Y and Z |
| `scale` | `1` | A number, or a vector |

```ron
transform: (translation: (2, 0.5, 0), rotation: (0, 45, 0), scale: (1, 2, 1))
```

## bone

The name of a bone in the parent's model. The transform is then relative to that bone.
Rust: `animation::BoneAttachment`.

```ron
bone: "hand_r"
```

## mesh

A simple shape. Rust: `MeshRenderer`.

| Field | Default | Meaning |
|-------|---------|---------|
| `shape` | required | `Cube(size: 1)`, `Plane(size: (10, 10))` or `Sphere(radius: 0.5)` |
| `material` | required | The name of one of the scene's materials |

```ron
mesh: (shape: Cube(size: 1), material: "wood")
```

A plane faces up, and its texture repeats every meter.

## model

The path of a glTF model (`.glb` or `.gltf`). Rust: `ModelRenderer`.

```ron
model: "crate.glb"
```

## light

A light that shines in all directions. Rust: `Light`.

| Field | Default | Meaning |
|-------|---------|---------|
| `color` | `(10, 10, 10)` | Color and brightness at a distance of one meter |
| `range` | `15` | Nothing farther away is lit. Smaller is faster. |
| `radius` | `0.05` | Size of the source. Larger ones cast softer shadows. What is within this distance casts none. |
| `shadows` | `true` | Whether objects block the light |

```ron
light: (color: (20, 11, 5), range: 8)
```

## decal

A picture on the surfaces inside a box around the entity. The scale is the size of the box: X and Z
of the picture, whose top is toward -Z, and Y for the depth. Rust: `effects::DecalRenderer`.

| Field | Default | Meaning |
|-------|---------|---------|
| `texture` | none | A path. Its alpha is how much it covers. |
| `color` | `(1, 1, 1, 1)` | Multiplies the texture |
| `roughness` | `0.8` | Of the covered surface |

```ron
decal: (color: (0.8, 0.1, 0.1, 0.5), roughness: 0.4)
```

## particles

Repeats a burst of particles. Rust: `effects::ParticleEmitter`.

| Field | Default | Meaning |
|-------|---------|---------|
| `burst` | a small cloud of smoke | See below. Position and velocity are relative to the entity. |
| `rate` | `1` | Bursts per second |
| `enabled` | `true` | |

Fields of `burst` (Rust: `render::ParticleBurst`):

| Field | Default | Meaning |
|-------|---------|---------|
| `look` | `Puff` | `Puff` (smoke, dust), `Spark` (glowing, with a trail), `Flame`, `Chunk` (solid splinter) |
| `count` | `10` | |
| `position` | `(0, 0, 0)` | |
| `radius` | `0` | They appear within this distance of the position |
| `velocity` | `(0, 0, 0)` | m/s |
| `spread` | `0.3` | How much the speed differs, in m/s |
| `lifetime` | `1.5` | Seconds |
| `variation` | `0.3` | How much lifetime and size differ, 0 to 1 |
| `size` | `(0.05, 0.4)` | Half the width at first and in the end |
| `color` | `(0.8, 0.8, 0.8, 0.3)` | Reflected light, and opacity |
| `glow` | `(0, 0, 0)` | Emitted light |
| `gravity` | `0` | Multiplies gravity. Hot smoke rises with a small negative value. |
| `drag` | `1.5` | How quickly the air slows them down |
| `turbulence` | `0` | Swirls in the air, in m/s² |
| `bounce` | none | Speed left after hitting something, 0 to 1. Without it, they pass through everything. |
| `spin` | `0.5` | Fastest rotation in radians per second |

```ron
particles: (rate: 7, burst: (count: 1, velocity: (0, 0.8, 0), lifetime: 3.2, size: (0.1, 0.55), gravity: -0.06))
```

## liquid

Lets a liquid flow out of the entity. Rust: `effects::LiquidEmitter`.

| Field | Default | Meaning |
|-------|---------|---------|
| `liquid` | water | See below |
| `flow` | `0.15` | Liters per second |
| `radius` | `0.008` | Of the opening |
| `velocity` | `(0, -1, 0)` | m/s, relative to the entity's rotation |
| `spread` | `0.05` | How much the speed differs, in m/s |
| `enabled` | `true` | |

Fields of `liquid` (Rust: `render::Liquid`). The defaults are those of water:

| Field | Default | Meaning |
|-------|---------|---------|
| `color` | `(0, 0.004, 0.006)` | Light that comes back where it is deep. Black is clear. |
| `density` | `(3, 0.8, 0.5)` | How quickly it blocks red, green and blue, per meter |
| `viscosity` | `0` | 0 is water, 1 honey |
| `stickiness` | `0.25` | How well it sticks to walls, 0 to 1 |
| `lifetime` | `14` | Seconds until it has dried |
| `stain` | `(0, 0, 0, 0.4)` | Color and opacity of stains |
| `stain_lifetime` | `40` | Seconds |
| `stain_roughness` | `0.5` | Once they are dry |

```ron
liquid: (flow: 0.05, liquid: (viscosity: 0.6, color: (0.2, 0.1, 0.01)))
```

## view_model

Keeps the entity in front of the camera, for a weapon in a first-person game. Its transform is
relative to the camera. It never disappears into walls, and casts no shadow. It has no fields.
Rust: `ViewModel`.

```ron
view_model: ()
```

## animation

Plays a clip of the entity's `model`. Rust: `animation::Animator`.

| Field | Default | Meaning |
|-------|---------|---------|
| `clip` | required | The name of the clip, or `""` for nothing |
| `speed` | `1` | Negative plays backwards |
| `looping` | `true` | |
| `time` | `0` | Seconds from the start of the clip |

```ron
animation: (clip: "idle", time: 1.3)
```

## animation_events

Names moments in clips, in seconds from the start. See
[animation events](characters.md#animation-events). Rust: `animation::AnimationEvents`.

```ron
animation_events: {"walk": [(0, "step"), (0.5, "step")], "reload": [(0.3, "magazine out")]}
```

## foot_placement

Puts the feet of a character on uneven ground. Rust: `animation::FootPlacement`.

| Field | Default | Meaning |
|-------|---------|---------|
| `reach` | `0.4` | How far a foot moves up or down at most |

## ragdoll

A body that reacts to the physics. See [Ragdolls](characters.md#ragdolls).
Rust: `ragdoll::Ragdoll`.

| Field | Default | Meaning |
|-------|---------|---------|
| `strength` | `1` | 1 is a healthy adult, 0.3 can barely stand, 0 cannot move |
| `mass` | `75` | Kilograms |
| `bones` | `{}` | Names of bones for parts of the body, if they are not recognized |
| `steady` | `false` | Never loses the balance. For players. |

```ron
ragdoll: (strength: 0.7, bones: {Head: "Bone_12"})
```

## character

Moves the entity like someone who walks. See [Walking](characters.md#walking).
Rust: `character::CharacterController`.

| Field | Default | Meaning |
|-------|---------|---------|
| `radius` | `0.3` | |
| `height` | `1.8` | |
| `crouched_height` | `1.15` | |
| `step_height` | `0.35` | The highest step that is climbed without jumping |
| `max_slope` | `50` | Degrees |
| `jump_height` | `0.6` | |
| `acceleration` | `30` | On the ground, in m/s² |
| `air_control` | `0.25` | The share of that in the air |
| `mass` | `75` | Decides how well it pushes things |

## navigator

Lets a `character` find its way. See [Navigation](characters.md#navigation).
Rust: `navigation::Navigator`.

| Field | Default | Meaning |
|-------|---------|---------|
| `speed` | `0` | m/s. Set it here or in code; with 0, the character never gets anywhere. |

```ron
navigator: (speed: 1.4)
```

## collider

Makes the entity solid. Rust: `physics::Collider`.

| Field | Default | Meaning |
|-------|---------|---------|
| `shape` | `Cuboid(size: (1, 1, 1))` | See below |
| `offset` | `(0, 0, 0)` | Center of the shape |
| `friction` | `0.5` | 0 is ice, 1 rubber |
| `bounciness` | `0` | Speed left after a bounce, 0 to 1 |
| `density` | `500` | kg/m³. Water has 1000. |
| `sensor` | `false` | Detects others without stopping them |
| `see_through` | `false` | Characters see through it, like glass |
| `absorption` | `0.1` | How much sound it swallows, 0 to 1 |

| Shape | Notes |
|-------|-------|
| `Sphere(radius: 0.5)` | |
| `Cuboid(size: (1, 2, 1))` | Side lengths |
| `Capsule(radius: 0.3, height: 1.8)` | Upright. The height includes the round ends. |
| `ConvexHull("rock.glb")` | Shrink-wrapped around a model |
| `Mesh("level.glb")` | The exact triangles. Not for dynamic bodies. |
| `HalfSpace` | Everything below. Only for things that never move. |

The shape is scaled along with the entity.

```ron
collider: (shape: Capsule(radius: 0.1, height: 0.5), density: 900, bounciness: 0.3)
```

## rigid_body

Lets the entity move. Rust: `physics::RigidBody`.

| Field | Default | Meaning |
|-------|---------|---------|
| `kind` | `Dynamic` | `Dynamic`, or `Kinematic` for what only the game moves |
| `gravity_scale` | `1` | 0 floats |
| `linear_damping` | `0` | How quickly movement dies down |
| `angular_damping` | `0` | How quickly rotation dies down |
| `lock_rotation` | `false` | |
| `continuous` | `false` | For small fast bodies, so that they do not skip past others |

## velocity

How a dynamic body moves at first. Rust: `physics::Velocity`.

| Field | Default | Meaning |
|-------|---------|---------|
| `linear` | `(0, 0, 0)` | m/s |
| `angular` | `(0, 0, 0)` | The axis, with radians per second as its length |

## joint

Connects the entity to something else. See [Joints](physics.md#joints). Rust: `physics::Joint`.

| Field | Default | Meaning |
|-------|---------|---------|
| `to` | `Parent` | `Parent`, or `Named("frame")` |
| `at` | `(0, 0, 0)` | Where the joint is, relative to the entity |
| `kind` | `Fixed` | See below |
| `motor` | none | Moves a hinge or slider |
| `strength` | endless | Newtons after which it breaks |
| `collides` | `false` | Whether both sides can touch each other |

| Kind | Movement |
|------|----------|
| `Fixed` | None |
| `Hinge(axis: (0, 1, 0), range: (-100, 100))` | Turns around an axis. Degrees; a full circle if left out. |
| `Slider(axis: (1, 0, 0), range: (0, 0.5))` | Moves along an axis. Meters; endless if left out. |
| `Ball` | Turns in every direction |

| Field of `motor` | Default | Meaning |
|------------------|---------|---------|
| `goal` | required | `Position(0)` in degrees or meters, or `Speed(90)` per second |
| `force` | required | The strongest push, in N, or in N·m for a hinge |
| `time` | `1` | About how many seconds it takes to get to a position |

```ron
joint: (
    kind: Hinge(axis: (0, 1, 0), range: (-100, 100)),
    motor: (goal: Position(0), force: 12),
)
```

Saved games also contain `rest`, which the physics fill in. Leave it out.

## rope

A rope that begins at the entity. See [Ropes](physics.md#ropes). Rust: `physics::Rope`.

| Field | Default | Meaning |
|-------|---------|---------|
| `at` | `(0, 0, 0)` | Where it begins, relative to the entity |
| `to` | `Loose` | `Loose`, `Point((0, 3, 0))`, or `Body(to: Named("crate"), at: (0, 0.5, 0))` |
| `length` | distance between the ends | Meters. Required for a loose rope. |
| `radius` | `0.012` | |
| `density` | `1000` | kg/m³. Steel cables have 5000. |
| `strength` | endless | Newtons after which it breaks |
| `material` | none | The name of a material. Without one, the rope is invisible. |

```ron
rope: (at: (0, 0.5, 0), to: Point((5, 3, 0)), material: "wood")
```

An entity has only one rope. For more, add children that each have one.

## sound_source

Plays a sound that moves along with the entity. Rust: `SoundSource`.

| Field | Default | Meaning |
|-------|---------|---------|
| `sound` | required | A path |
| `volume` | `1` | |
| `speed` | `1` | 2 is an octave higher |
| `looping` | `true` | |
| `radius` | `1` | Full volume within this distance. Half of it at twice the distance. |
| `range` | `100` | Nothing is heard from farther away |

```ron
sound_source: (sound: "sounds/hum.wav", volume: 0.3, range: 12)
```
