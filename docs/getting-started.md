# Getting started

## Requirements

- A Rust toolchain that supports the 2024 edition.
- A GPU with a driver that [wgpu](https://wgpu.rs) supports, such as Vulkan on Linux.
- On Linux, the development files of ALSA (sound) and libudev (gamepads):

  | Distribution | Packages |
  |--------------|----------|
  | Fedora | `alsa-lib-devel systemd-devel` |
  | Debian, Ubuntu | `libasound2-dev libudev-dev` |

## Run the sandbox

The sandbox is the example game in this repository, and the workspace's default member.

```sh
cargo run --release       # best performance
cargo run                 # quicker to build, slower to play, reloads changed files
cargo run -p live         # also replaces the game's code when it changes
cargo run -- model.glb    # show your own glTF model in the scene
```

The first build takes a while because dependencies are always optimized, even in debug builds.
The controls are in the [main README](../README.md#running).

While a debug build is running, change something in
[`sandbox/assets/main.scene.ron`](../sandbox/assets/main.scene.ron) and save it. The running game
shows the change. With `cargo run -p live`, the same goes for the
[Rust code](live-reloading.md).

## Write a game

This builds a small first-person game: walk around, jump, and throw crates.

### 1. Create the crate

Make a directory `my_game` next to `sandbox`, and add it to the workspace in the root
[`Cargo.toml`](../Cargo.toml):

```toml
members = ["crates/*", "sandbox", "my_game", "tools/*"]
```

`my_game/Cargo.toml`:

```toml
[package]
name = "my_game"
version.workspace = true
edition.workspace = true
publish.workspace = true

[dependencies]
env_logger.workspace = true
l2_engine.workspace = true
```

Staying in the workspace gives you its build profiles, which matter for debug builds, and lets
[the packaging tool](shipping.md#packaging) find the game.

### 2. Describe the level

`my_game/assets/level.ron`:

```ron
(
    materials: {
        "ground": (base_color: (0.2, 0.3, 0.15), roughness: 0.95),
        "wood": (base_color: (0.3, 0.15, 0.06)),
    },
    prefabs: {
        "crate": (
            mesh: (shape: Cube(size: 0.5), material: "wood"),
            collider: (shape: Cuboid(size: (0.5, 0.5, 0.5))),
            rigid_body: (),
        ),
    },
    entities: [
        (
            transform: (),
            mesh: (shape: Plane(size: (100, 100)), material: "ground"),
            collider: (shape: HalfSpace),
        ),
        (name: "player", transform: (translation: (0, 0, 6)), character: ()),
        (prefab: "crate", transform: (translation: (-0.6, 0.25, 0))),
        (prefab: "crate", transform: (translation: (0, 0.25, 0))),
        (prefab: "crate", transform: (translation: (0.6, 0.25, 0))),
        (prefab: "crate", transform: (translation: (-0.3, 0.75, 0))),
        (prefab: "crate", transform: (translation: (0.3, 0.75, 0))),
        (transform: (translation: (2, 2.5, 1)), light: (color: (20, 11, 5))),
    ],
)
```

`character` makes an entity walk. `mesh`, `collider` and `rigid_body` make a crate visible, solid
and movable. [Scenes](scenes.md) explains the format.

### 3. Write the game

`my_game/src/main.rs`:

```rust
use l2_engine::{
    BoxError, Engine, EngineError, Game, KeyCode, MouseButton, PreviousTransform, Transform,
    WindowConfig,
    character::CharacterController,
    ecs::Entity,
    game_files,
    math::{EulerRot, Quat, Vec3},
    physics::Velocity,
    render::{Camera, Scene},
    scene::{Name, SceneId},
    ui::Ui,
};

struct MyGame {
    level: SceneId,
    player: Entity,
    yaw: f32,
    pitch: f32,
    thrown: u32,
}

impl Game for MyGame {
    fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let level = engine.load_scene(engine.files.asset("level.ron"))?;
        let mut names = engine.world.query::<(Entity, &Name)>();
        let player = names.iter().find(|(_, name)| name.0 == "player");
        let (player, _) = player.ok_or("the level has no player")?;
        Ok(Self {
            level,
            player,
            yaw: 0.0,
            pitch: 0.0,
            thrown: 0,
        })
    }

    fn update(&mut self, engine: &mut Engine) {
        if engine.input.key_just_pressed(KeyCode::Escape) {
            engine.set_cursor_captured(false);
        }
        if engine.input.mouse_just_pressed(MouseButton::Left) {
            if engine.cursor_captured() {
                self.throw_crate(engine);
            } else {
                engine.set_cursor_captured(true);
            }
        }
        if engine.cursor_captured() {
            let motion = engine.input.mouse_motion() * 0.002;
            self.yaw -= motion.x;
            self.pitch = (self.pitch - motion.y).clamp(-1.5, 1.5);
        }

        let input = &engine.input;
        // -Z is forward.
        let way = Vec3::new(
            input.axis(KeyCode::KeyA, KeyCode::KeyD),
            0.0,
            input.axis(KeyCode::KeyW, KeyCode::KeyS),
        );
        if let Some(mut player) = engine.world.get_mut::<CharacterController>(self.player) {
            player.movement = Quat::from_rotation_y(self.yaw) * way.clamp_length_max(1.0) * 4.0;
            if input.key_just_pressed(KeyCode::Space) {
                player.jump();
            }
        }
    }

    fn ui(&mut self, _: &mut Engine, ui: &mut Ui) {
        ui.label(format!("Crates thrown: {}", self.thrown));
    }

    fn render(&self, engine: &Engine, scene: &mut Scene) {
        scene.camera = self.camera(engine);
    }
}

impl MyGame {
    fn camera(&self, engine: &Engine) -> Camera {
        // The screen usually shows a moment between two fixed updates.
        let alpha = engine.time.alpha();
        let world = &engine.world;
        let mut position = Vec3::ZERO;
        if let (Some(now), Some(player)) = (
            world.get::<Transform>(self.player),
            world.get::<CharacterController>(self.player),
        ) {
            let before = world.get::<PreviousTransform>(self.player);
            let feet = before.map_or(*now, |before| before.0.interpolate(&now, alpha));
            position = feet.translation + Vec3::Y * player.eye_height(alpha);
        }
        Camera {
            position,
            rotation: Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0),
            ..Default::default()
        }
    }

    fn throw_crate(&mut self, engine: &mut Engine) {
        let camera = self.camera(engine);
        let forward = camera.rotation * Vec3::NEG_Z;
        let place = Transform::from_translation(camera.position + forward);
        let velocity = Velocity {
            linear: forward * 12.0,
            ..Default::default()
        };
        engine.spawn_prefab(self.level, "crate", (place, velocity));
        self.thrown += 1;
    }
}

fn main() -> Result<(), EngineError> {
    env_logger::init();
    l2_engine::run::<MyGame>(WindowConfig {
        title: "My game".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        files: game_files!("my-game"),
        ..Default::default()
    })
}
```

### 4. Run it

```sh
RUST_LOG=info cargo run -p my_game
```

![The finished game: crates on a green plain, one of them falling](images/tutorial.jpg)

Click to capture the mouse, click again to throw. Now edit `level.ron` while the game runs.

### What happened

- `run` opened the window, created the `Engine`, and called `MyGame::new`.
- `load_scene` spawned the entities. The engine draws, simulates and lights everything that has
  the matching components; `render` only had to place the camera.
- `update` read the input once per frame. The character and the physics advance in fixed steps
  of 1/60 s in between. That is why the camera blends two transforms; see
  [fixed updates](architecture.md#fixed-updates-and-interpolation).
- `game_files!` found `assets` in the crate's directory. In a packaged game, it finds them next
  to the program.

### 5. Change the code while it runs

The level already changes while you play. For the code to do the same, the game has to be a library.

Add this to `my_game/Cargo.toml`, with `l2_live` below the other dependencies:

```toml
l2_live = { workspace = true, optional = true }

[features]
live = ["dep:l2_live"]
```

Rename `src/main.rs` to `src/lib.rs`. In it, write `pub fn main` instead of `fn main`, and add this line
below the imports:

```rust
l2_engine::live!(MyGame, main);
```

The new `src/main.rs` only starts the game:

```rust
fn main() -> Result<(), l2_engine::EngineError> {
    my_game::main()
}
```

Now start it like this. The first time takes several minutes:

```sh
RUST_LOG=info cargo run -p live -- my_game
```

In `throw_crate`, change `12.0` to `30.0`, save, and throw another crate.
[Changing code while playing](live-reloading.md) explains what else can change, and how to keep the state
of the game when it has to start again.

## Where to go next

- Add behavior to entities with [your own components](scenes.md#your-own-components).
- Replace the hard-coded keys with [rebindable controls](input-and-ui.md#rebindable-controls).
- Give the player [something to shoot at](characters.md).
- Read the [sandbox](sandbox.md), which uses nearly every feature.

## Troubleshooting

| Problem | What to try |
|---------|-------------|
| `no suitable graphics adapter found` | Update the graphics driver, or force another backend with `WGPU_BACKEND=vulkan` or `WGPU_BACKEND=gl`. |
| The build cannot find `alsa` or `libudev` | Install the packages listed under [Requirements](#requirements). |
| Low frame rate | Use `--release`. Then lower the [quality](rendering.md#quality), and look at the [profiler](contributing.md#profiling). |
| No sound | The game runs without a sound device and logs why. Set `RUST_LOG=warn` or higher. |
| New code does not show up | The terminal has the errors. Some code [runs only once](live-reloading.md#what-to-know). |
| A scene does not load | The error names the line and column. See [common mistakes](scenes.md#common-mistakes). |
| Something exists but is invisible | It needs a `transform`, and all of its parents have to exist. |
