# L2-Engine

A 3D game engine written in Rust on top of [wgpu](https://wgpu.rs).

## Running

On Linux, building needs the development files of ALSA: `alsa-lib-devel` on Fedora,
or `libasound2-dev` on Debian and Ubuntu.

```sh
cargo run --release       # open the sandbox scene
cargo run                 # the same, faster to build but slower to play
cargo run -- model.glb    # show your own glTF model in it, with its animations
cargo test --workspace    # needs a GPU, or a software Vulkan driver like llvmpipe
```

The sandbox chooses low quality for graphics that are built into a processor, and high
quality for graphics cards. The menu can change that. If the GPU still cannot keep up with 60
frames per second, the scene is drawn with fewer pixels until it can.

Sandbox controls: click to look around with the mouse, and Escape to get the cursor
back with the menu. WASD to walk, Shift to run, Space to jump, C to crouch, and V to
fly instead. Left click fires the pistol, right click aims, and R reloads.

E shoves what is in the center of the view, G lets it explode, T throws a crate, F a
glowing ball, and H pours water. The left/right arrows change the time of day, up/down
the clouds. F1 shows the settings window, which can also heal everyone. At its top, it
shows how long frames take, and what the processor and the graphics card spend it on.

The people in the sandbox react to all of this: they stagger, take steps to keep
their balance, lean on walls, fall, and get up again. Shots push them where they hit,
and the wounds bleed and weaken them. The settings window changes how
strong they are.

The yard in the east, to the right of where you start, has guards with red armbands who
shoot at you. They notice you when they see you for long enough, sooner if you are close
and later if you crouch. They also come to see what made a noise: a shot, running
feet, or a crate that lands somewhere. In a fight, they call each other, take cover, and
search for you when they lose sight of you. You recover if you are not hit for a while. The settings
window can show what they think, and where people can walk.

Panes of glass break when a bullet, a thrown crate or an explosion hits them: the colored
screen to the right of the start, and the window of the guardhouse in the yard. Guards see
you through a window, and hear it break.

Sound needs time to travel, which makes whatever approaches sound higher, and lower once
it has passed: stand next to the drone that flies laps in the north, behind the ring of
blocks where you start. Walls muffle what is behind them, unless the sound finds a way
around. Rooms reverberate, and distant walls echo: fire a shot in the tunnel that the
drone flies through, in the guardhouse, and outside in front of the tunnel. The settings
window shows what the engine found out about the surroundings.

The sandbox's world is in [main.scene.ron](sandbox/assets/main.scene.ron). Change that
file, or a texture, model or sound next to it, while the sandbox is running, and it
shows the new version. F5 saves the current state to `sandbox/saves` and F9 loads it.

Set `WGPU_BACKEND=vulkan` or `gl` to force a graphics backend, and `RUST_LOG` to
change log levels.

## Layout

| Path | Contents |
|------|----------|
| `crates/l2_animation` | Skeletons and animation clips: sampling and blending. |
| `crates/l2_assets` | Loads glTF models, including their skeletons, animations and glass, and PNG/JPEG textures. |
| `crates/l2_audio` | Sound: a mixer with positional effects for headphones and stereo speakers, sound that takes time to arrive (Doppler effect), echoes and reverberation, and streamed music. Uses [cpal](https://github.com/RustAudio/cpal) for the device and [symphonia](https://github.com/pdeljanov/Symphonia) to decode WAV, Ogg Vorbis, FLAC and MP3. |
| `crates/l2_ecs` | Entity component system: worlds, components, queries and commands. |
| `crates/l2_navigation` | Finds ways for people through a world with several floors. Independent of physics. |
| `crates/l2_render` | Physically based renderer: materials, glass that tints, bends and blurs what is behind it, sun and point lights with soft shadows, sky, volumetric clouds, ambient occlusion, bloom, tone mapping and a 2D canvas on top. On the GPU, it also moves the surfaces of characters, particles such as smoke, sparks and fire, and liquids that flow, form pools and leave stains. Leaves out what cannot be seen, shows simpler versions of distant meshes, has settings from low to high quality, and measures how long the GPU takes. Independent of windowing. |
| `crates/l2_ui` | User interface for games: layout (using [taffy](https://github.com/DioxusLabs/taffy)), text (using [cosmic-text](https://github.com/pop-os/cosmic-text)), buttons, sliders and menus. Includes the font Open Sans under the [Apache License](crates/l2_ui/fonts/LICENSE-OpenSans.txt). |
| `crates/l2_engine` | Main loop, window, input, timing, parent and child entities, animated characters and their physical bodies (ragdolls that keep their balance), a character controller, characters that find their way, see and hear, acoustics that follow from the surroundings, emitters for particles and liquids, scene files (using [RON](https://github.com/ron-rs/ron)) and live reloading, a profiler, a resolution that adapts to the speed of the GPU, physics (using [rapier](https://rapier.rs)), debug windows (using [egui](https://www.egui.rs)), the `Game` trait and built-in components. |
| `sandbox` | Small scene for trying out engine features. |
