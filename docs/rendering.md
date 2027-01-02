# Rendering

The renderer is physically based: describe surfaces and lights by their real properties, and the
picture follows. Every frame, the engine collects all entities that can be drawn into a `Scene`, and
`Game::render` completes it.

![Sunset in the sandbox, with a fire, lamps and stained glass](images/sunset.jpg)

```rust
use l2_engine::{Engine, math::Vec3};
use l2_engine::render::{Atmosphere, Camera, Clouds, Scene, Sky};

fn render(_: &Engine, scene: &mut Scene) {
    scene.camera = Camera {
        position: Vec3::new(0.0, 1.7, 8.0),
        fov_y: 70_f32.to_radians(),
        ..Default::default()
    };
    scene.sun.direction = Vec3::new(-0.4, -1.0, -0.6); // The way the light travels.
    scene.sky = Sky::Atmosphere(Atmosphere { haze: 1.5, ..Default::default() });
    scene.clouds = Some(Clouds { coverage: 0.3, ..Default::default() });
    scene.exposure = 1.0;
}
```

These values stay the same until they are changed. What is drawn, such as instances and lights, is
cleared in every frame.

| Field of `Scene` | Default | Meaning |
|------------------|---------|---------|
| `camera` | at the origin, 60° | Position, rotation, vertical `fov_y` in radians, `near` |
| `sun` | color 6 | Direction, color above the atmosphere, and size |
| `sky` | `Atmosphere` | A realistic sky that follows from the sun, or one `Uniform` color |
| `clouds` | none | Volumetric clouds, which also cast shadows. The camera should stay below them. |
| `fog` | none | Hides what is far away. See [Fog](#fog). |
| `shadow_distance` | 100 m | Shorter distances give sharper shadows of the sun |
| `exposure` | 1 | Brightness of the picture |
| `tone_mapping` | `Filmic` | `None` shows values from 0 to 1 unchanged |
| `bloom` | 0.04 | How strongly bright areas glow |

For a time of day, only turn the sun: the colors of the sky and the light follow.

### Fog

Fog hides distant land, and blends it with the sky at the horizon:

```rust
use l2_engine::{math::Vec3, render::{Fog, Scene}};

fn add_fog(scene: &mut Scene) {
    scene.fog = Some(Fog {
        color: Vec3::new(0.6, 0.7, 0.8), // Close to that of the sky at the horizon.
        start: 50.0,
        end: 500.0,
        density: 1.0,
        falloff: 0.02,
    });
}
```

| Field of `Fog` | Default | Meaning |
|----------------|---------|---------|
| `color` | pale blue | Linear, and as bright as it should look before `exposure` |
| `start` | 50 m | Everything closer is clear |
| `end` | 500 m | From here on, it gets no denser |
| `density` | 1 | How much it hides at most. 1 hides distant land completely. |
| `falloff` | 0.02 | The fraction of it that is lost with each meter above the camera |

- `falloff` keeps the sky and clouds higher up clear. With a larger value, the fog lies closer to the
  horizon. With 0, it hides the whole sky.
- The sky counts as farther away than `end`, so nothing stands out from the sky behind it.
- Surfaces, glass, particles, liquids and the sky are in the fog. Light, shadows and mirror images are
  not, and the color does not follow the sun by itself.

## Drawing things

Usually, entities have a [`mesh`](scene-components.md#mesh), [`model`](scene-components.md#model) or
[`light`](scene-components.md#light), and nothing else is needed. For meshes made in code, upload them
once and use the handle:

```rust
use l2_engine::{BoxError, Engine, MeshRenderer, Transform, math::{Vec2, Vec3}};
use l2_engine::render::{ColorSpace, Material, MeshData, Sampling};

fn spawn_floor(engine: &mut Engine) -> Result<(), BoxError> {
    let path = engine.files.asset("ground.png");
    let texture = engine.load_texture(path, ColorSpace::Srgb, Sampling::default())?;
    let mesh = engine.renderer.add_mesh(&MeshData::plane(Vec2::splat(50.0)));
    let material = engine.renderer.add_material(&Material {
        roughness: 0.9,
        ..Material::textured(texture)
    });
    engine.world.spawn((Transform::from_translation(Vec3::ZERO), MeshRenderer { mesh, material }));
    Ok(())
}
```

- `MeshData` has `vertices`, `indices` and an optional `skin`. Front faces are counter-clockwise.
- `replace_mesh` and `update_material` change everything that uses a handle.
- `Scene::draw` adds something for one frame, without an entity.
- Meshes with many triangles automatically get simpler versions for the distance. Making them takes a
  while; [preloading](shipping.md#loading-in-the-background) does it on other threads.

## Materials

![Balls of clear and frosted glass, plastic and gold](images/materials.jpg)

This is the metallic-roughness model of glTF. In scene files, textures are paths.

| Field | Default | Meaning |
|-------|---------|---------|
| `base_color` | white | Linear color, with an optional alpha |
| `base_color_texture` | | sRGB |
| `metallic` | 0 | 1 for bare metal, 0 for everything else |
| `roughness` | 0.6 | 0 is a mirror, 1 is matte |
| `metallic_roughness_texture` | | Roughness in green, metallic in blue. Linear. |
| `normal_texture`, `normal_strength` | 1 | Small bumps. Y is up. Linear. |
| `occlusion_texture`, `occlusion_strength` | 1 | Dark crevices, in red. Linear. |
| `emissive`, `emissive_texture` | black | Light that the surface gives off. It does not light other things. |
| `alpha_cutoff` | none | Leaves holes where alpha is lower |
| `blend` | false | Fades out where alpha is below 1, for gauze and soft edges |
| `transmission` | 0 | 1 for glass and water |
| `refractive_index` | 1.5 | Water has 1.33, diamond 2.4 |
| `thickness` | 0 | 0 is a thin pane. Thicker glass bends light. |
| `double_sided` | false | For leaves and cloth |

Use `transmission` for glass, and `blend` only for things that are partly not there. Rough glass blurs
what is behind it, and `base_color` tints it.

```ron
(
    materials: {
        "gold": (base_color: (1, 0.77, 0.34), metallic: 1, roughness: 0.2),
        "red glass": (base_color: (0.85, 0.05, 0.04), transmission: 1, roughness: 0),
        "neon": (base_color: (0, 0, 0), emissive: (60, 3, 2)),
    },
)
```

## Models

`Engine::load_model` and the `model` component read glTF 2.0 (`.glb` and `.gltf`).

| Supported | Not supported (logs a warning) |
|-----------|-------------------------------|
| Triangle meshes, all core material properties | Points and lines |
| Skeletons and animations, up to four bones per vertex | Morph targets, more than four bones |
| Glass: transmission, volume, index of refraction | Textures for transmission and thickness |
| Emissive strength | Vertex colors, more than one set of texture coordinates per material, other extensions |

## Lights

A `Light` shines in all directions. Its `color` is the brightness at a distance of one meter, so that a
lamp has something like 20 where the sun has 6.

- Up to 256 lights in view are drawn. Up to 8 cast shadows at the same time, depending on the quality.
  In both cases, the most important ones are chosen.
- A smaller `range` is faster.
- A lamp should be as bright as its light: for a sphere, the emissive color is `color / (π · radius²)`.

## Particles, liquids and decals

What happens once is a call. The GPU simulates it from then on:

```rust
use l2_engine::{Engine, math::Vec3};
use l2_engine::render::{Liquid, LiquidBurst, ParticleBurst, ParticleLook};

fn hit_barrel(engine: &mut Engine, position: Vec3, normal: Vec3) {
    engine.effects.particles(ParticleBurst {
        look: ParticleLook::Spark,
        count: 30,
        position,
        velocity: normal * 3.0,
        spread: 2.0,
        lifetime: 0.6,
        size: (0.004, 0.002),
        glow: Vec3::new(40.0, 15.0, 3.0),
        gravity: 1.0,
        bounce: Some(0.4),
        ..Default::default()
    });
    engine.effects.liquid(LiquidBurst {
        liquid: Liquid::water(),
        amount: 0.5, // Liters.
        position,
        velocity: normal * 2.0,
        spread: 0.5,
        ..Default::default()
    });
}
```

What goes on for longer is a component: [`particles`](scene-components.md#particles),
[`liquid`](scene-components.md#liquid) and [`decal`](scene-components.md#decal).

- Effects are only for the eye. The game cannot find out where a drop landed.
- They collide with simplified colliders: convex hulls are boxes to them, and they fall through a
  `Shape::Mesh`. If your level is one, add some invisible boxes where it matters.
- Call `Renderer::prepare_liquids` while loading. Otherwise, the game stands still for a moment when
  the first liquid appears.
- All particles share 16384 places. After that, new ones replace the oldest.

## Weapons and the player's body

- `ViewModel` keeps an entity in front of the camera, without disappearing into walls.
- `Hidden` hides an entity and its children, such as the body of someone through whose eyes the player
  looks.

## The canvas

`Scene::canvas` draws flat shapes on top of everything, in pixels from the top left:

```rust
use l2_engine::{Engine, math::{Vec2, Vec4}, render::{Rect, Scene}};

fn draw_crosshair(engine: &Engine, scene: &mut Scene) {
    let center = (engine.window_size() / 2.0).floor();
    let size = Vec2::splat(4.0 * engine.scale_factor());
    scene.canvas.rounded_rect(Rect::centered(center, size), size.x / 2.0, Vec4::ONE);
}
```

It also has `rect`, `rounded_border`, `image` and `triangles`. For menus, use the
[user interface](input-and-ui.md#user-interface).

## Quality

The engine starts with a preset that suits the GPU: `HIGH` for graphics cards and `LOW` for graphics
that are built into a processor. Change it at any time with `Renderer::set_quality`.

| Field of `Quality` | `LOW` | `MEDIUM` | `HIGH` |
|--------------------|-------|----------|--------|
| `resolution` (share of the width and height) | 0.7 | 0.85 | 1 |
| `smooth_edges` | yes | yes | yes |
| `sun_shadow_size` | 1024 | 1536 | 2048 |
| `lamp_shadow_size` | 256 | 384 | 512 |
| `lamp_shadows` | 2 | 4 | 8 |
| `shadow_samples` | 10 | 16 | 32 |
| `ambient_occlusion` | no | yes | yes |
| `cloud_steps` | 32 | 48 | 72 |
| `glass_layers` | 1 | 2 | 5 |
| `mesh_error` (pixels) | 1.5 | 0.8 | 0.4 |

`resolution` has the largest effect. The interface always has the full resolution.

If frames come too late because of the GPU, `Engine::auto_resolution` lowers the resolution further. Its
`frame_rate` (60) is the goal, `lowest` (0.5) the limit, and `enabled` switches it off. GPUs that cannot
measure their time keep the resolution.

## How a frame is drawn

These are the parts that the [profiler](contributing.md#profiling) shows, in order:

1. Moving characters (skinning), then liquids and particles, on the GPU
2. Light of the sky, only if it has changed
3. Shadows of the sun (four cascades), and of lamps where something has changed
4. Depth
5. Ambient occlusion
6. Stains and decals
7. Clouds
8. Surfaces and sky, with four samples per pixel
9. Liquids, glass, particles
10. Bloom and tone mapping
11. Canvas

`Renderer::stats` tells how many objects, draw calls and triangles there were. `Renderer::cpu_times`
tells how long each part of the last `render` took on the processor.

## Many different objects

Every command to the GPU costs time on the processor, so the renderer needs few of them, however many
meshes and materials there are:

- **Shared buffers.** All meshes that do not bend, with their simpler versions, are in a few large
  buffers (`mesh_buffers.rs`). Removed meshes leave room for others, and full buffers grow. Vertices
  that follow bones have a buffer for each mesh.
- **A table of materials.** Each object has the number of its material, and shaders look up the rest.
  Textures are in one array for all materials (`materials.rs`).
- **Lists of draws.** What has the same pipeline is drawn with a single command (`draws.rs`). The same
  mesh with different materials is a single draw. Glass is drawn one by one, from far to near.
- **Two threads.** Most of the work is in checking and translating recorded commands. Another thread
  does that for the shadows and everything before them (`encoding.rs`).

GPUs that cannot do all of this draw the same picture with more commands:

| Missing feature of `wgpu` | What happens instead |
|---------------------------|----------------------|
| `MULTI_DRAW_INDIRECT_COUNT` | Lists without a count, which `wgpu` checks draw by draw |
| `INDIRECT_FIRST_INSTANCE` | One command for each draw |
| `PARTIALLY_BOUND_BINDING_ARRAY` | Shorter arrays of textures, filled up with a white one |
| `TEXTURE_BINDING_ARRAY` or non-uniform indexing | Textures are bound for each material |

`FrameStats::draw_calls` counts the draws in the lists, not the commands. It is the number of different
things to draw, in all passes.

The [benchmark](../crates/l2_render/examples/benchmark.rs) draws 4000 objects made of 500 meshes and 200
materials, and prints the time of each part:

```sh
cargo run --release -p l2_render --example benchmark
```

On a Ryzen 7 250 with an RTX 5060 Laptop, `render` takes 2.5 ms of the processor's time, of which 0.8 ms
are for finishing commands. Before these measures, it was 9 ms and 5.5 ms.

## Using the renderer alone

`l2_render` does not need a window. `GpuContext::headless` opens a GPU, and `Renderer::render` draws a
`Scene` into any texture view. The [offscreen tests](../crates/l2_render/tests/offscreen.rs) show how.

`WGPU_BACKEND=vulkan` or `gl` forces a graphics backend.
