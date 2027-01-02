<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/l2_engine_dark.svg">
    <img src="docs/images/l2_engine_light.svg" alt="L2-Engine" width="460">
  </picture>
</h1>

<p align="center">A 3D game engine written in Rust on top of <a href="https://wgpu.rs">wgpu</a>, by</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/linus_ericson_studios.png">
    <img src="docs/images/linus_ericson_studios_panel.png" alt="Linus Ericson Studios" width="240">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/ljlericson/L2-Engine/actions/workflows/test.yml"><img src="https://github.com/ljlericson/L2-Engine/actions/workflows/test.yml/badge.svg?branch=main" alt="Tests"></a>
  <a href="https://github.com/ljlericson/L2-Engine/actions/workflows/build.yml"><img src="https://github.com/ljlericson/L2-Engine/actions/workflows/build.yml/badge.svg?branch=main" alt="Build"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Fljlericson%2FL2-Engine%2Fmain%2FCargo.toml&amp;query=%24.workspace.package.version&amp;label=version&amp;color=blue" alt="Version"></a>
  <a href="https://wgpu.rs"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Fljlericson%2FL2-Engine%2Fmain%2FCargo.toml&amp;query=%24.workspace.dependencies.wgpu&amp;label=wgpu&amp;color=orange" alt="Version of wgpu"></a>
  <a href="https://doc.rust-lang.org/edition-guide/"><img src="https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Fljlericson%2FL2-Engine%2Fmain%2FCargo.toml&amp;query=%24.workspace.package.edition&amp;label=Rust&amp;color=dea584&amp;logo=rust&amp;prefix=edition%20" alt="Rust edition"></a>
  <a href="#running"><img src="https://img.shields.io/badge/platforms-Linux%20%7C%20Windows-lightgrey" alt="Platforms: Linux and Windows"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green" alt="License: MIT or Apache 2.0"></a>
</p>

![The sandbox in the evening: stained glass, a fire, lamps and a pyramid of crates below the clouds](docs/images/sandbox.jpg)

| | |
|---|---|
| ![Three guards behind walls and crates shoot at the player](docs/images/guards.jpg) Guards who see, hear and take cover | ![Crates fly apart in all directions](docs/images/explosion.jpg) Physics for everything that moves |
| ![People are thrown into the air](docs/images/ragdolls.jpg) People who stagger, fall and get up | ![Another player with a name above them, and a chat](docs/images/multiplayer.jpg) Playing with others |
| ![A table is selected in the editor, with arrows to move it](docs/images/editor.jpg) An editor for the levels | ![Glass, red and golden balls that reflect their surroundings](docs/images/materials.jpg) Physically based materials |

All pictures were taken in the sandbox.

The [documentation](docs/README.md) explains how to make a game with it, and how the engine
works inside. The [changelog](CHANGELOG.md) lists what is new in each version. This page covers the sandbox, which is the example game, and the layout of the
repository.

## Running

On Linux, building needs the development files of ALSA for sound and of libudev for
gamepads: `alsa-lib-devel` and `systemd-devel` on Fedora, or `libasound2-dev` and
`libudev-dev` on Debian and Ubuntu.

```sh
cargo run --release       # open the sandbox scene
cargo run                 # the same, faster to build but slower to play
cargo run -- model.glb    # show your own glTF model in it, with its animations
cargo test --workspace    # needs a GPU, or a software Vulkan driver like llvmpipe
```

The sandbox chooses low quality for graphics that are built into a processor, and high
quality for graphics cards. The menu can change that. If the GPU still cannot keep up with 60
frames per second, the scene is drawn with fewer pixels until it can. F11 switches between
fullscreen and a window.

Sandbox controls: click to look around with the mouse, and Escape to get the cursor
back with the menu. WASD to walk, Shift to run, Space to jump, C to crouch, and V to
fly instead. Left click fires the pistol, right click aims, and R reloads.

A gamepad works as well, and can be plugged in at any time. The left stick walks and the
right one looks around, the right trigger fires and the left one aims, and Start opens the
menu. Press the left stick to run and the B button to crouch, once each. The bar at the
bottom shows the other buttons, or keys, for whatever you used last.

The menu has a page where you can choose other keys and buttons. These and the other
choices in the menu are kept in `sandbox/saves/settings.ron`; delete that file to start
with the defaults again. The arrow keys, F1, F2, F5, F9 and F11 always stay the same.

E shoves what is in the center of the view, G lets it explode, T throws a crate, F a
glowing ball, and H pours water. The left/right arrows change the time of day, up/down
the clouds. F1 shows the settings window, which can also heal everyone. At its top, it
shows how long frames take, and what the processor and the graphics card spend it on.

The people in the sandbox react to all of this: they stagger, take steps to keep
their balance, lean on walls, fall, and get up again. Shots push them where they hit,
and the wounds bleed and weaken them. The settings window changes how
strong they are. Their feet stand on whatever is below them: look at the two on the steps
and on the ramp, left of the start, and at the one who walks over slabs with a lantern.

The yard in the east, to the right of where you start, has guards with red armbands who
shoot at you. They notice you when they see you for long enough, sooner if you are close
and later if you crouch. They also come to see what made a noise: a shot, running
feet, or a crate that lands somewhere. In a fight, they call each other, take cover, and
search for you when they lose sight of you. You recover if you are not hit for a while. The settings
window can show what they think, and where people can walk.

Panes of glass break when a bullet, a thrown crate or an explosion hits them: the colored
screen to the right of the start, and the window of the guardhouse in the yard. Guards see
you through a window, and hear it break.

The guardhouse has doors that close on their own. Walk against them, or shove them with
E. To the left of the start, a swing, a crate and a loose rope hang from a frame, and in the
guardhouse, a lamp hangs from the ceiling. Bullets cut ropes.

Sound needs time to travel, which makes whatever approaches sound higher, and lower once
it has passed: stand next to the drone that flies laps in the north, behind the ring of
blocks where you start. Walls muffle what is behind them, unless the sound finds a way
around. Rooms reverberate, and distant walls echo: fire a shot in the tunnel that the
drone flies through, in the guardhouse, and outside in front of the tunnel. The settings
window shows what the engine found out about the surroundings.

The sandbox's world is in [main.scene.ron](sandbox/assets/main.scene.ron). Change that
file, or a texture, model or sound next to it, while the sandbox is running, and it
shows the new version. F5 saves the game to `sandbox/saves` and F9 loads it; the menu
has a page with more of them, where you can give them names.

## Playing with others

Open "Play with others" in the menu. One player hosts their current game, up to seven others
join it. Games in the same network appear in the list; everyone else enters the address of the
host. To try it alone, start the sandbox twice and let the second one join the first.

- Others start next to where the host was, and everyone sees the same guards, crates, broken
  glass and bodies. Enter opens the chat.
- Players can shoot each other, unless the host switches that off. Whoever dies can go on right
  away, while the level stays the way it is.
- Only the host can load another game or level, and everyone comes along. Nobody can save, fly
  as a guest, or use the editor. After leaving, your own game goes on where it was.

Over the internet, the host has to let UDP port 47620 through their router. There is no server
that would do this for them. Nothing is encrypted, so only play with people you trust: do not
write anything secret into the chat. Everyone needs the same version of the game.

## Changing the level

F2 pauses the game and opens the editor, which shows the level as it is in its file.

- Hold the right mouse button to look around, and fly with WASD, Q and E. Shift is faster,
  and the wheel changes the speed.
- Click something to select it. Click again for the part that you hit, and again for what
  is behind it. The list on the left has everything.
- Drag the arrows to move it, or press E for rings that turn it and R for boxes that scale
  it. W brings the arrows back. Hold Ctrl to do so in steps.
- The window on the right has the components, with all of their values.
- Add in the bar at the top has the prefabs of the level. Ctrl+D copies, Delete removes,
  F flies there, Ctrl+Z undoes, and Ctrl+S saves.

F2 leaves it. After changes, the level starts from the beginning; otherwise the game goes on
where it was. The editor only touches the values that you change, so comments and the order
of things in the file stay. Materials and prefabs can be changed in the file itself, even
while the editor is open.

## Changing the code while playing

```sh
cargo run -p live -- sandbox
```

This starts the sandbox, and builds it again whenever you save one of its source files. The
first time takes a few minutes, because the engine is built in another way for this.

- If only the insides of functions have changed, or there are new functions, the new code takes
  over in the middle of the game, and everything stays where it is. For example, change
  `THROW_SPEED` in [lib.rs](sandbox/src/lib.rs) and throw another crate.
- If types have changed, or the engine, the game saves itself, starts again, and goes on from
  there. It waits with that while you play with others, while the editor is open, or if you were
  shot.
- If something is wrong with the code, the game goes on and shows the errors. The terminal has
  them in full.

Code that only runs at the start, such as the one that loads sounds, does not run again. Close
the window to stop. [The guide](docs/live-reloading.md) describes what a game of your own
needs for this, and what else to know. So far, this was only tried on Linux.

## Giving it to others

```sh
cargo run -p package -- sandbox
```

This puts the program, its files and the licenses of all libraries into
`dist/sandbox-1.0.0-linux-x86_64`, and into an archive next to it. It runs from any
directory, without the source code and without the editor, and keeps saved games and settings
where the system wants them, on Linux in `~/.local/share/l2-sandbox`. A package is for the
kind of system that it was made on, so make one for Windows on Windows. On Linux, others
need a C library that is at least as new as yours; the tool tells which one. To support
older systems, run it on one of those.

If the game crashes, it writes a report into `crashes` next to the saved games: what went
wrong and where, the latest messages, the system and the graphics card. The game shows a
message, and the next start offers to copy the report or to show the file. This also works if
the system had to end the game. The report leaves out the player's home directory, and nothing
is sent to anyone. "Crash on purpose" in the settings window (F1) tries it out.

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
| `crates/l2_net` | Connections between computers over UDP: messages that arrive for certain and in order, others that are only worth sending once, a compact format, a search for games in the local network, and a simulated bad network for tests. |
| `crates/l2_render` | Physically based renderer: materials, glass that tints, bends and blurs what is behind it, sun and point lights with soft shadows, sky, volumetric clouds, ambient occlusion, bloom, tone mapping, smooth edges and a 2D canvas on top. On the GPU, it also moves the surfaces of characters, particles such as smoke, sparks and fire, and liquids that flow, form pools and leave stains. Leaves out what cannot be seen, shows simpler versions of distant meshes, has settings from low to high quality, and measures how long the GPU takes. Independent of windowing. |
| `crates/l2_ui` | User interface for games: layout (using [taffy](https://github.com/DioxusLabs/taffy)), text (using [cosmic-text](https://github.com/pop-os/cosmic-text)), buttons, sliders, text fields and menus that work with a mouse, a keyboard or a gamepad. Includes the font Open Sans under the [Apache License](crates/l2_ui/fonts/LICENSE-OpenSans.txt). |
| `crates/l2_engine` | Main loop, window, keyboard, mouse and gamepads (using [gilrs](https://gitlab.com/gilrs-project/gilrs)), controls that players can change, settings that are kept in a file, timing, parent and child entities, animated characters whose movements blend and whose feet find the ground, their physical bodies (ragdolls that keep their balance), a character controller, characters that find their way, see and hear, acoustics that follow from the surroundings, emitters for particles and liquids, scene files (using [RON](https://github.com/ron-rs/ron)) with live reloading, saved games, an editor for them, loading in the background, playing with others, crash reports, a profiler, a resolution that adapts to the speed of the GPU, physics (using [rapier](https://rapier.rs)) with doors, wheels and other joints, motors, and ropes that can be cut, debug windows (using [egui](https://www.egui.rs)), the `Game` trait and built-in components. |
| `crates/l2_live` | The engine as a shared library, for changing the code while playing. |
| `sandbox` | Small scene for trying out engine features. |
| `tools/live` | Runs a game and replaces its code when that changes. |
| `tools/package` | Packs a game with everything it needs, to give it to others. |

## License

Use it under the [MIT license](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), whichever you
prefer. Games made with it can have any license, and can be sold.

- The font Open Sans has [its own license](crates/l2_ui/fonts/LICENSE-OpenSans.txt).
- The names and logos of L2-Engine and Linus Ericson Studios are not included.

What you contribute is under the same two licenses, unless you say otherwise.
