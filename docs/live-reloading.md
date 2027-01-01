# Changing code while playing

Change the Rust code of a game, save it, and the running game goes on with the new code. The player
stays where they are, and so does everything else.

```sh
cargo run -p live -- sandbox               # the sandbox
cargo run -p live -- my_game               # another game in this workspace
cargo run -p live -- sandbox model.glb     # with arguments for the game
```

The first build takes several minutes, because the engine is built in another way for this. The results
are in `target/live`, and need a few gigabytes. Close the window to stop.

Files such as scenes and sounds do not need this tool. They are
[reloaded in every debug build](scenes.md#live-reloading).

## What happens after saving

| Change | Effect |
|--------|--------|
| The insides of functions, new functions, the values of most constants | The new code takes over between two frames. |
| Types, traits or macros | The game starts again, and can [go on where it was](#going-on-after-a-restart). |
| The engine, or another library | The same, but building takes longer. |
| Code with errors | The game goes on with the old code, and the errors are in `Engine::reload_errors`. The terminal has them in full. |

If the game crashes, the tool waits, and starts it again when the code changes. The game then begins from
the start.

## Preparing your game

The game has to be a library, with a small program that calls it. The
[tutorial](getting-started.md#5-change-the-code-while-it-runs) does this step by step.

1. Add a feature called `live` to its `Cargo.toml`:

   ```toml
   [features]
   live = ["dep:l2_live"]

   [dependencies]
   l2_engine.workspace = true
   l2_live = { workspace = true, optional = true }
   ```

2. Move the code from `src/main.rs` to `src/lib.rs`. Make `main` public, and name it and the type that
   implements `Game`:

   ```rust
   l2_engine::live!(MyGame, main);
   ```

3. Call it in the new `src/main.rs`:

   ```rust
   fn main() -> Result<(), l2_engine::EngineError> {
       my_game::main()
   }
   ```

4. Register your components in `Game::register` instead of `Game::new`. It runs before `new`, and again
   for new code.

`cargo run` and [packages](shipping.md#packaging) work as before. Without the feature, `live!` adds nothing
to the game.

## Going on after a restart

Before a restart, the engine calls `Game::keep`. Save there what is going on. In the next `Game::new`,
`Engine::continues` tells whether to load it:

```rust
fn new(engine: &mut Engine) -> Result<Self, BoxError> {
    let level = match engine.continues() {
        true => engine.files.user("kept.scene.ron"),
        false => engine.files.asset("level.ron"),
    };
    let level = engine.load_scene(level)?;
    // ..
}

fn keep(&mut self, engine: &mut Engine) -> Result<(), BoxError> {
    engine.save_scene(self.level, engine.files.user("kept.scene.ron"))?;
    Ok(())
}
```

- This keeps what is in the scene. For anything else, such as a score, use `save_game`; see
  [saved games](scenes.md#saved-games).
- If this is a bad moment, return an error. The game shows it, goes on with the old code, and the engine
  asks again a moment later. The sandbox does this while others are playing, or while the editor is open.
- The new code may not understand what the old code has saved, for example if a component has changed.
  [`saves.rs`](../sandbox/src/saves.rs) then starts from the beginning.
- Without `keep`, the game starts from the beginning after a restart.

## Showing what is going on

| Method of `Engine` | Purpose |
|--------------------|---------|
| `is_building()` | Whether new code is being built |
| `has_new_code()` | Whether the code was replaced in this frame, for example to compute something again |
| `reload_errors()` | Errors in the code, and in files that are reloaded |
| `continues()` | Whether the game has started again after `keep` |

[`game_ui.rs`](../sandbox/src/game_ui.rs) shows the first and the third on the screen.

## What to know

- Code that runs only once, such as `Game::new`, does not run again when new code takes over.
- What the old code has made still calls the old code: stored functions and closures, `dyn` objects, and
  threads.
- Every version of the code has its own `static` variables, which start from the beginning.
- A debugger shows lines, but not variables.
- So far, this was only tried on Linux.
