# Architecture

## Crates

```
sandbox, your game
        │
    l2_engine ──────────── main loop, window, input, scenes, physics, characters, multiplayer
        │
        ├── l2_ui ─────────┐
        ├── l2_assets ─────┼── l2_render        GPU, no window needed
        │       └── l2_animation                skeletons and clips, only math
        ├── l2_audio                            mixer and decoders
        ├── l2_ecs                              worlds, queries, commands
        ├── l2_navigation                       path finding, no physics needed
        └── l2_net                              UDP connections and a binary format
```

Only `l2_engine` knows all the others. The libraries below it can be used and tested on their own:
the renderer draws into any texture, navigation asks an abstract `Space` where floors are, and the
network code gets the time from its caller.

`l2_live` is all of `l2_engine` as one shared library. Only the tool for
[changing code while playing](live-reloading.md) uses it.

Three external libraries do heavy lifting that is hidden behind the engine's own types:
[rapier](https://rapier.rs) simulates rigid bodies, [wgpu](https://wgpu.rs) talks to the GPU
(re-exported as `l2_engine::render::wgpu`), and [winit](https://github.com/rust-windowing/winit)
handles the window.

## The Game trait

A game is a type that implements `Game`. Only `new` and `render` are required.

| Method | When it runs | What belongs there |
|--------|--------------|--------------------|
| `register(&mut Engine)` | Before `new`, and again for [new code](live-reloading.md) | Register components. |
| `new(&mut Engine)` | Once, after the window is open | Load files, create the initial state. |
| `fixed_update(&mut Engine)` | 0 or more times per frame, 60 times per second on average | Game rules, forces, everything that must not depend on the frame rate. |
| `update(&mut Engine)` | Once per frame | Read input, move the camera, open menus. |
| `ui(&mut Engine, &mut Ui)` | Once per frame, after `update` | Menus and on-screen information. |
| `debug_ui(&mut Engine, &mut egui::Ui)` | Usually once per frame; egui may repeat it | Development windows. |
| `render(&Engine, &mut Scene)` | Once per drawn frame | Camera, sun, sky, exposure, and anything else to draw. |
| `keep(&mut Engine)` | Before the game starts again with new code | [Save](live-reloading.md#going-on-after-a-restart) what is going on. |

`run::<G>(WindowConfig)` runs the game until `Engine::exit` or `Engine::fail` is called, or the
window is closed.

## The Engine struct

Every method gets the `Engine`, whose public fields are the services:

| Field | Purpose | Guide |
|-------|---------|-------|
| `world` | All entities and components | [Entities](ecs.md) |
| `physics` | Raycasts, collisions, impulses | [Physics](physics.md) |
| `navigation`, `noises` | Path finding, and what characters hear | [Characters](characters.md) |
| `input`, `gamepads` | What the player presses | [Input](input-and-ui.md) |
| `time` | Frame time, pausing | below |
| `renderer`, `auto_resolution` | Meshes, materials, quality | [Rendering](rendering.md) |
| `effects` | Particles and liquids | [Rendering](rendering.md#particles-liquids-and-decals) |
| `audio`, `acoustics` | Sounds, and how surroundings change them | [Audio](audio.md) |
| `multiplayer` | Playing with others | [Multiplayer](multiplayer.md) |
| `profiler` | Where the time goes | [Profiling](contributing.md#profiling) |
| `files` | Paths of assets and user files | [Files](shipping.md) |
| `ui_scale` | Enlarges the user interface | [UI](input-and-ui.md) |

Because these are separate fields, Rust lets you borrow several at once:
`let Engine { world, physics, .. } = engine;`.

## One frame

```
measure time, read gamepads
finish loading files (up to 5 ms), reload changed files
replace the code of the game, if there is a new version
receive multiplayer messages
┌─ repeated for each 1/60 s that has passed ─────────────────────┐
│  remember transforms (PreviousTransform)                       │
│  Game::fixed_update                                            │
│  despawn entities whose parent is gone                         │
│  navigation → animation → foot placement → physics             │
│  host: share the new state with guests                         │
└────────────────────────────────────────────────────────────────┘
Game::update
Game::ui
Game::debug_ui
clear single-frame input (`just_pressed`, mouse motion, …)
sound sources and acoustics
collect entities to draw → Game::render → draw view models and effects
render and present
```

Consequences worth remembering:

- `Physics::collisions` describes the latest physics step. Read it in `fixed_update`; reading it
  in `update` misses steps or sees them twice.
- Single-frame input is the opposite: read `just_pressed` and mouse motion in `update`, because a
  frame can have no fixed update, or several.
- An impulse applied in `fixed_update` takes effect in the step right after it.
- When `render` runs, entities are already in the `Scene`. View models (weapons in front of the
  camera) follow afterwards, because they need the camera that `render` sets.

## Fixed updates and interpolation

The simulation runs at a fixed 60 steps per second, whatever the frame rate. That keeps physics
stable, and gives game rules the same speed everywhere. The screen usually shows a moment *between*
two steps, so the engine blends:

- Entities with a `PreviousTransform` are drawn between their previous and current `Transform`.
  Bodies and characters get this component automatically. Add it yourself to anything else that you
  move in `fixed_update`.
- To teleport something without a visible slide, set both `Transform` and `PreviousTransform`.
- To do the same for your own values, such as a camera, blend by `engine.time.alpha()`.

| `Time` method | Returns |
|---------------|---------|
| `delta()` | Seconds since the previous frame, even if paused. |
| `fixed_delta()` | Seconds per fixed update. |
| `alpha()` | How far the frame is between two fixed updates, 0 to 1. |
| `elapsed()` | Time since the start, without pauses. |
| `set_paused(bool)` | Stops fixed updates, physics and sound effects. `update` and `ui` go on. |

A frame that took longer than 250 ms counts as 250 ms, so the game continues after a stall instead
of fast-forwarding.

## Conventions

| Topic | Convention |
|-------|------------|
| Axes | Right-handed, +Y up, -Z forward. |
| Model files | glTF models face +Z, which is *backwards* here. Turn them by 180° if they should look forward. |
| Units | Meters, kilograms, seconds. Liters for liquids. |
| Angles | Radians in Rust, degrees in scene files, joints, `max_slope` and `Vision::angle`. |
| Colors | Linear, not sRGB, and may exceed 1. `ui::srgb(0xff8800)` converts. |
| Texture coordinates | Start at the top left. |
| Screen positions | Pixels from the top left on the `Canvas`; points in the UI. |

## Errors

- Loading returns `Result<_, LoadError>` with the path and the reason. For scenes, the reason
  includes line and column. A failed load changes nothing.
- Return an error from `Game::new`, or call `Engine::fail`, to end the game with that error.
- Wrong use of the API, such as conflicting borrows of a component or registering a name twice,
  panics. The panics are listed under "Panics" in the API reference.
- Panics and errors become [crash reports](shipping.md#crash-reports).

## Threads

The game runs on the main thread. Others exist for preloading files, watching files for changes,
decoding music, the sound device's mixer, and translating a part of each frame's commands for the GPU. None of them call into your code.
