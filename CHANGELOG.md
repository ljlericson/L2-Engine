# Changelog

All crates of the engine have the same version, which follows [semantic versioning](https://semver.org).
[Contributing](docs/contributing.md#make-a-release) describes how to make a release.

## 1.0.0 - 2027-01-02

The first release. The [documentation](docs/README.md) describes everything that the engine can do.

New since the last commit before it:

- The engine has a license: MIT or Apache 2.0, whichever you prefer.
- `Scene::fog` hides distant land and blends it with the sky at the horizon.
- Scenes with many different meshes and materials take much less time on the processor. Meshes share
  buffers, materials are in a table, and many draws need only one command. GPUs that cannot do this
  still draw the same picture.
- `Renderer::cpu_times` tells how long each part of a frame takes on the processor.
- A benchmark of the renderer: `cargo run --release -p l2_render --example benchmark`.

Changed:

- `FrameStats::draw_calls` counts the draws inside of lists, not the commands. The same mesh with
  different materials can be a single draw.

Known problems:

- `WGPU_BACKEND=gl` does not work on every computer: the shaders that read depth textures may fail to
  compile.
- On Windows, `l2_net::resolve` returns an address for empty text instead of an error, so its test
  `addresses_can_have_a_port` fails there.
- In debug builds on Windows, the validation layer of Vulkan can crash when the tests of the renderer
  run at the same time. `WGPU_VALIDATION=0` switches it off.
