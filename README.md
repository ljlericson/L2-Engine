# L2-Engine

A 3D game engine written in Rust on top of [wgpu](https://wgpu.rs).

## Running

```sh
cargo run                 # open the sandbox scene
cargo run -- model.glb    # show your own glTF model in it
cargo test --workspace    # needs a GPU, or a software Vulkan driver like llvmpipe
```

Sandbox controls: WASD to move, Q/E for down/up, Shift to go faster, hold the
right mouse button to look around, Space to throw a crate, left/right arrows to
change the time of day, up/down arrows for more or fewer clouds, Escape to quit.

Set `WGPU_BACKEND=vulkan` or `gl` to force a graphics backend, and `RUST_LOG` to
change log levels.

## Layout

| Path | Contents |
|------|----------|
| `crates/l2_assets` | Loads glTF models and PNG/JPEG textures. |
| `crates/l2_ecs` | Entity component system: worlds, components, queries and commands. |
| `crates/l2_render` | Physically based renderer: materials, sun and soft shadows, sky, volumetric clouds, ambient occlusion, bloom and tone mapping. Independent of windowing. |
| `crates/l2_engine` | Main loop, window, input, timing, the `Game` trait and built-in components. |
| `sandbox` | Small scene for trying out engine features. |
