# Contributing

## Building and testing

```sh
cargo run                        # the sandbox, reloads changed files
cargo run -p live                # the sandbox, also replaces its code when that changes
cargo test --workspace           # all tests
cargo test -p l2_ecs             # one crate
cargo clippy --workspace --all-targets
cargo fmt --all
cargo doc --workspace --no-deps --open
```

Tests of the renderer, the user interface and the scenes need a GPU. A software Vulkan driver such as
llvmpipe (part of Mesa) is enough. No test opens a window.

GitHub builds the engine on Linux and Windows, and runs the tests on Linux with llvmpipe, for `main` and
every pull request. The [workflows](../.github/workflows) describe how.

The root [`Cargo.toml`](../Cargo.toml) sets the build profiles: in debug builds, dependencies and the
crates for audio, animation and navigation are fully optimized, and everything else a little. A new crate
with heavy inner loops may need an entry there.

## Where things are

| Crate | Start reading at |
|-------|------------------|
| `l2_engine` | `app.rs`: the main loop, `Engine` and `Game` |
| `l2_ecs` | `world.rs`, then `query.rs` |
| `l2_render` | `renderer.rs`: `Renderer::render` has all passes in order |
| `l2_audio` | `audio.rs` for the game's side, `mixer.rs` for the device's thread |
| `l2_ui` | `ui.rs` for describing, `interface.rs` for layout and input |
| `l2_net` | `endpoint.rs`, then `connection.rs` |
| `l2_navigation` | `grid.rs`, then `search.rs` |
| `l2_animation`, `l2_assets` | `lib.rs` |
| `tools/live` | `main.rs`, then `live.rs` in `l2_engine` for the side of the game |

[Architecture](architecture.md) has the dependencies between them and the order of a frame.

## Rules that the code relies on

- **Dependencies point down.** Libraries never depend on `l2_engine`. The renderer does not know about
  windows, and navigation does not know about physics.
- **The mixer never waits.** It runs on the sound device's thread. It must not lock, allocate or free
  memory. The game talks to it through messages.
- **Structures in shaders have a twin in Rust.** A change to one needs the same change to the other.
  Comments that start with "Mirrors" name the twin.
- **Same input, same result.** Network code and navigation count steps instead of looking at the
  clock, so that tests and computers agree.
- **Data from others is hostile.** Whatever comes from the network or a file must give an error, not a
  panic.
- **`l2_ecs` has no unsafe code**, which `#![forbid(unsafe_code)]` enforces.

Doc comments say what something means to its user, in plain words, with units. Tests are named after
the behavior that they check: `lights_shine_from_where_their_entity_is_drawn`.

## Common changes

### Add a component to the engine

1. Define it in the module it belongs to, and implement `Component`.
2. If scene files should contain it, derive `Clone`, `Serialize` and `Deserialize`, or implement
   `SceneComponent` in `scene/built_in.rs` if it refers to files.
3. Add it to `component_types` in `scene/built_in.rs`. Files are saved in that order.
4. Test loading and saving in `scene/tests.rs`.
5. Add it to the list in the docs of `scene.rs`, and to the
   [component reference](scene-components.md).

### Add a step to the main loop

`Running::run_frame` and `Running::fixed_update` in `app.rs` have the order. Wrap the step in a
`profiler::scope`, and update [One frame](architecture.md#one-frame).

### Add a render pass

1. Put the shader into `crates/l2_render/src/shaders`. Modules are assembled from several files; include
   `common.wgsl` for the data of the frame.
2. Create pipelines once, and textures that depend on the size of the window together with the other
   targets.
3. Record the pass in `Renderer::render`, and call `end_part` after it, so that it shows up in the
   profiler.
4. If it can be expensive, add a field to `Quality` with a value for each preset.
5. Test the pixels in `tests/offscreen.rs`.

### Change the network protocol

- If `l2_net` can no longer talk to older versions of itself, change the last byte of `MAGIC` in
  `endpoint.rs`.
- If the engine's own messages change, change the number in `Multiplayer::protocol`.

### Make a release

All crates share the version in the root [`Cargo.toml`](../Cargo.toml). With `1.2.3` as an example:

- The last number goes up for fixes, the middle one for additions, and the first one if games have to
  change their code or files.
- The sandbox uses this version, too. Only players with the same version can play together.

1. Describe the changes in the [changelog](../CHANGELOG.md), with the version and the date.
2. Change `version` in `Cargo.toml`, and run `cargo check --workspace` to update `Cargo.lock`.
3. Run the tests, clippy and `cargo fmt --all --check`.
4. Commit, and mark the commit with `git tag -a v1.2.3 -m "L2-Engine 1.2.3"`.

## Profiling

Set `engine.profiler.enabled = true`, and call `engine.show_profiler(ui)` in `debug_ui`. In the sandbox,
that is F1. It shows the time of each part of the frame on the processor and the GPU.

![The settings window of the sandbox, with the profiler at the top](images/profiler.jpg)

To see parts of your own code, wrap them in a scope:

```rust
use l2_engine::profiler;

fn think() {
    let _scope = profiler::scope("thinking");
    // Everything until the end of this function is measured.
}
```

Scopes can be nested. Only the thread that runs the game is measured, and some GPUs cannot measure their
time.

To see what a change to the renderer costs, run its
[benchmark](rendering.md#many-different-objects) before and after. With `-- --save some/directory`, it
writes pictures instead, which should stay the same.

Measure release builds. If the GPU is the limit, start with
[`Quality::resolution`](rendering.md#quality).
