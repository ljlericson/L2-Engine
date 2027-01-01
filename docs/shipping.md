# Files, settings and shipping

## Where files are

`GameFiles` knows two places: the game's assets, and what belongs to the player. Set it in the
`WindowConfig`, and find it in `Engine::files`:

```rust
use l2_engine::{Engine, WindowConfig, game_files};

fn config() -> WindowConfig {
    WindowConfig {
        title: "My game".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        files: game_files!("my-game"),
        ..Default::default()
    }
}

fn paths(engine: &Engine) {
    let level = engine.files.asset("level.ron");
    let settings = engine.files.user("settings.ron");
    println!("{} {}", level.display(), settings.display());
}
```

| | During development | Given to a player |
|---|---|---|
| Recognized by | no `assets` near the program | `assets` next to the program, `../Resources/assets` (macOS), or `../share/<name>/assets` |
| `asset(…)` | `assets` in the crate's directory | that directory |
| `user(…)` | `saves` in the crate's directory | see below |
| `is_installed()` | `false` | `true` |

| System | Files of the player |
|--------|---------------------|
| Linux | `$XDG_DATA_HOME/<name>`, usually `~/.local/share/<name>` |
| Windows | `%APPDATA%\<name>` |
| macOS | `~/Library/Application Support/<name>` |

Relative paths start at the current directory, which can be anywhere. So always use `asset` and `user`.

## Loading

| Method of `Engine` | Files |
|--------------------|-------|
| `load_model` | `.glb`, `.gltf` |
| `load_geometry` | The same, as triangles for a collider |
| `load_texture` | PNG, JPEG |
| `load_sound`, `load_music` | WAV, Ogg Vorbis, FLAC, MP3 |
| `load_font` | TrueType, OpenType |
| `load_scene` | [Scene files](scenes.md) |

Loading a model, texture or sound again returns the same one, so there is no need to pass handles
around. All of these block the game until they are done.

### Loading in the background

`Engine::preload` reads files on other threads. Loading them in the usual way is quick after that.

```rust
use l2_engine::{BoxError, Engine, Preload, scene::SceneId, ui::Ui, math::Vec4};

enum State {
    Loading(Preload),
    Playing(SceneId),
}

fn new(engine: &mut Engine) -> State {
    let level = engine.files.asset("level.ron");
    let sounds = engine.files.asset("sounds");
    State::Loading(engine.preload([level, sounds]))
}

fn update(state: &mut State, engine: &mut Engine) -> Result<(), BoxError> {
    if let State::Loading(preload) = state
        && preload.is_finished()
    {
        let level = engine.load_scene(engine.files.asset("level.ron"))?;
        // This drops the `Preload`, which frees memory that is not needed anymore.
        *state = State::Playing(level);
    }
    Ok(())
}

fn ui(state: &State, ui: &mut Ui) {
    if let State::Loading(preload) = state {
        ui.progress(preload.progress(), Vec4::ONE);
    }
}
```

Paths can be files, directories, and scenes, whose own files are loaded. Missing or broken files do not
cause an error here, but when they are loaded for real. Keep the `Preload` until then: dropping it
earlier cancels the rest.

## Settings

The settings are any type that serde can read and write:

```rust
use l2_engine::{Engine, settings};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    volume: f32,
    fullscreen: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { volume: 1.0, fullscreen: false }
    }
}

fn load(engine: &mut Engine) -> Preferences {
    let loaded = settings::load(engine.files.user("settings.ron"));
    let preferences: Preferences = loaded.ok().flatten().unwrap_or_default();
    engine.audio.set_master_volume(preferences.volume);
    engine.set_fullscreen(preferences.fullscreen);
    preferences
}

fn save(engine: &Engine, preferences: &Preferences) {
    if let Err(error) = settings::save(engine.files.user("settings.ron"), preferences) {
        println!("{error}");
    }
}
```

`#[serde(default)]` lets a new version of the game read old files. A file that cannot be understood is
also copied to one that ends in `.old`. [`Controls`](input-and-ui.md#rebindable-controls) and `Quality`
can be fields of your settings.

## Crash reports

If the game panics or ends with an error, the engine writes a report to `crashes` in the directory of
the player's files. If the system had to kill the game, the report appears at the next start.

A report says what went wrong and where, the functions that were running, the system, the GPU, and the
last 100 log messages. It leaves out the player's home directory. **Nothing is sent to anyone.** The
latest 10 reports are kept.

To make the reports useful:

- Set `version` in the `WindowConfig`.
- Install the logger with `crash::record`, or the reports have no log messages:

  ```rust
  use l2_engine::crash;

  fn start_log() {
      let default = env_logger::Env::default().default_filter_or("warn,l2_engine=info");
      let logger = env_logger::Builder::from_env(default).build();
      let level = logger.filter();
      let _ = crash::record(logger, level);
  }
  ```

- Add facts with `crash::note("Level", "yard")`.
- At the next start, offer the player the reports from `crash::unseen(&engine.files)`, and call
  `dismiss` on those they have seen. [`crash_menu.rs`](../sandbox/src/crash_menu.rs) does this.

## Packaging

```sh
cargo run -p package -- sandbox               # directory and archive
cargo run -p package -- sandbox --no-archive  # only the directory
```

The name is that of the game's package, which must be in this workspace and have a directory `assets`.
The result is in `dist/<name>-<version>-<system>-<architecture>`, with an archive next to it (`.zip` on
Windows, `.tar.gz` elsewhere):

| File | Contents |
|------|----------|
| the program | Built for release, without the paths of your computer |
| `assets/` | A copy. Files whose names start with a dot are left out. |
| `LICENSES.txt` | The licenses of all libraries, which have to be passed on |

Before you give it to others:

- Make the package on the kind of system that it is for. There is no cross-compilation.
- On Linux, players need a C library that is at least as new as yours. The tool prints which one. To
  support older systems, run the tool on one of those.
- If the tool lists libraries without a license text, look at them.
- Start the package from another directory, and check that it saves its settings.
- On Windows, add `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` at the top of
  `main.rs`. Otherwise, a terminal opens with the game.

In release builds, live reloading is off, for files and for [code](live-reloading.md). The sandbox does not offer the editor once it is packaged; do
the same with `engine.files.is_installed()`.

## Environment variables

| Variable | Effect |
|----------|--------|
| `RUST_LOG` | Log levels, if the game uses `env_logger`. For example `warn,l2_engine=info`. |
| `WGPU_BACKEND` | Forces a graphics backend: `vulkan`, `gl` |
| `XDG_DATA_HOME` | Linux: where the player's files of packaged games go |
| `L2_PACKAGED` | Set by the packaging tool while building. Leaves the path of the source code out of the program. |
