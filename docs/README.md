<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/l2_engine_dark.svg">
    <img src="images/l2_engine_light.svg" alt="L2-Engine" width="400">
  </picture>
</p>

# L2-Engine documentation

L2-Engine is a 3D game engine in Rust: a renderer, physics, audio, animation, UI, networking and
a scene format, tied together by one crate, `l2_engine`. A game depends on that crate, implements
the `Game` trait, and describes its levels in text files.

## Start here

| Page | What it covers |
|------|----------------|
| [Getting started](getting-started.md) | Build the engine, run the sandbox, and write a small first-person game from scratch. |
| [Architecture](architecture.md) | The crates, what happens in each frame, fixed updates and interpolation, and the conventions used everywhere. |

## Guides

| Page | What it covers |
|------|----------------|
| [Entities and components](ecs.md) | Worlds, queries, commands, borrowing rules, parents and children. |
| [Scenes](scenes.md) | The scene file format, prefabs, your own components, saved games, reloading changed files. |
| [Scene component reference](scene-components.md) | Every built-in component, with all fields and defaults. |
| [The editor](editor.md) | Changing scene files visually, and adding the editor to your game. |
| [Rendering](rendering.md) | Camera, sun, sky, materials, lights, meshes, effects, quality settings, the canvas. |
| [Physics](physics.md) | Colliders, bodies, collisions, raycasts, joints, ropes. |
| [Characters](characters.md) | Walking, animation, foot placement, ragdolls, navigation, sight and hearing. |
| [Audio](audio.md) | Sounds, music, volume groups, acoustics. |
| [Input and user interface](input-and-ui.md) | Keyboard, mouse, gamepads, rebindable controls, menus, debug windows. |
| [Changing code while playing](live-reloading.md) | Replacing the Rust code of a running game, and preparing your own game for it. |
| [Multiplayer](multiplayer.md) | Hosting, joining, messages, what is synchronized, security. |
| [Files, settings and shipping](shipping.md) | Asset loading, where files live, settings, crash reports, packaging. |

## Working on the engine

| Page | What it covers |
|------|----------------|
| [Sandbox tour](sandbox.md) | How the example game is put together, and where to look for working code. |
| [Contributing](contributing.md) | Building, testing, profiling, and how to extend the engine. |

## API reference

These pages explain how the parts fit together. The exact signatures are in the doc comments,
which `cargo doc` turns into a browsable reference:

```sh
cargo doc --workspace --no-deps --open
```

`l2_engine` re-exports the other crates, so a game needs no direct dependency on them:

| Path | Crate |
|------|-------|
| `l2_engine::ecs` | `l2_ecs` |
| `l2_engine::render` | `l2_render` |
| `l2_engine::audio` | `l2_audio` |
| `l2_engine::assets` | `l2_assets` |
| `l2_engine::ui` | `l2_ui` |
| `l2_engine::math` | `glam` |
| `l2_engine::egui` | `egui` |

---

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/linus_ericson_studios.png">
    <img src="images/linus_ericson_studios_panel.png" alt="Linus Ericson Studios" width="220">
  </picture>
</p>
