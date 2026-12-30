# L2-Engine

A 3D game engine written in Rust on top of [wgpu](https://wgpu.rs).

## Running

On Linux, building needs the development files of ALSA: `alsa-lib-devel` on Fedora,
or `libasound2-dev` on Debian and Ubuntu.

```sh
cargo run                 # open the sandbox scene
cargo run -- model.glb    # show your own glTF model in it, with its animations
cargo test --workspace    # needs a GPU, or a software Vulkan driver like llvmpipe
```

Sandbox controls: WASD to move, Q/E for down/up, Shift to go faster, hold the
right mouse button to look around, Space to throw a crate, F to throw a
glowing ball, left click to shove what is in the center of the view, G to let it
explode, left/right arrows to change the time of day, up/down arrows for more or
fewer clouds, F1 to show or hide the settings window, Escape for the menu, which
also works with the arrow keys, Tab and Enter.

The people in the sandbox react to all of this: they stagger, take steps to keep
their balance, lean on walls, fall, and get up again. The settings window changes how
strong they are.

The sandbox's world is in [main.scene.ron](sandbox/assets/main.scene.ron). Change that
file, or a texture, model or sound next to it, while the sandbox is running, and it
shows the new version. F5 saves the current state to `sandbox/saves` and F9 loads it.

Set `WGPU_BACKEND=vulkan` or `gl` to force a graphics backend, and `RUST_LOG` to
change log levels.

## Layout

| Path | Contents |
|------|----------|
| `crates/l2_animation` | Skeletons and animation clips: sampling and blending. |
| `crates/l2_assets` | Loads glTF models, including their skeletons and animations, and PNG/JPEG textures. |
| `crates/l2_audio` | Sound: a mixer with positional effects for headphones and stereo speakers, and streamed music. Uses [cpal](https://github.com/RustAudio/cpal) for the device and [symphonia](https://github.com/pdeljanov/Symphonia) to decode WAV, Ogg Vorbis, FLAC and MP3. |
| `crates/l2_ecs` | Entity component system: worlds, components, queries and commands. |
| `crates/l2_render` | Physically based renderer: materials, sun and point lights with soft shadows, sky, volumetric clouds, ambient occlusion, bloom, tone mapping and a 2D canvas on top. Moves the surfaces of characters on the GPU. Independent of windowing. |
| `crates/l2_ui` | User interface for games: layout (using [taffy](https://github.com/DioxusLabs/taffy)), text (using [cosmic-text](https://github.com/pop-os/cosmic-text)), buttons, sliders and menus. Includes the font Open Sans under the [Apache License](crates/l2_ui/fonts/LICENSE-OpenSans.txt). |
| `crates/l2_engine` | Main loop, window, input, timing, parent and child entities, animated characters and their physical bodies (ragdolls that keep their balance), scene files (using [RON](https://github.com/ron-rs/ron)) and live reloading, physics (using [rapier](https://rapier.rs)), debug windows (using [egui](https://www.egui.rs)), the `Game` trait and built-in components. |
| `sandbox` | Small scene for trying out engine features. |
