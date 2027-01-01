# Sandbox tour

The sandbox is a small first-person game that uses nearly every feature of the engine. It is the best
place to look for working code. How to play it is in the [main README](../README.md#running).

![The yard with its guards, seen by the player](images/guards.jpg)

## Where to look

| File in [`sandbox/src`](../sandbox/src) | What it shows |
|------|---------------|
| [`main.rs`](../sandbox/src/main.rs) | Only starts the library, so that the [code can change while playing](live-reloading.md) |
| [`lib.rs`](../sandbox/src/lib.rs) | The `Game` trait, a loading screen, the time of day, a crosshair on the canvas, logging |
| [`systems.rs`](../sandbox/src/systems.rs) | Registering components, small systems, impact sounds and footsteps |
| [`player.rs`](../sandbox/src/player.rs) | A first-person camera with a `CharacterController`, and flying |
| [`pistol.rs`](../sandbox/src/pistol.rs) | A view model with hands, recoil, aiming and reloading |
| [`bullets.rs`](../sandbox/src/bullets.rs) | Raycasts, bullet holes as decals, wounds that bleed, cutting ropes |
| [`glass.rs`](../sandbox/src/glass.rs) | Meshes and colliders made at run time, and how to save them |
| [`people.rs`](../sandbox/src/people.rs) | Animating someone who aims while walking |
| [`enemies.rs`](../sandbox/src/enemies.rs) | Guards with vision, hearing, navigation, cover and teamwork |
| [`health.rs`](../sandbox/src/health.rs) | Damage, recovery, and marks at the edge of the screen |
| [`actions.rs`](../sandbox/src/actions.rs), [`controls_menu.rs`](../sandbox/src/controls_menu.rs) | Rebindable controls |
| [`game_ui.rs`](../sandbox/src/game_ui.rs) | The menu and the information on the screen |
| [`preferences.rs`](../sandbox/src/preferences.rs) | Settings that last |
| [`saves.rs`](../sandbox/src/saves.rs) | Levels, saved games with names, loading in the background, going on after a restart with new code |
| [`online.rs`](../sandbox/src/online.rs), [`online_menu.rs`](../sandbox/src/online_menu.rs) | Multiplayer messages, the list of games, names and chat |
| [`editing.rs`](../sandbox/src/editing.rs) | Opening the [editor](editor.md) and going back to the game |
| [`crash_menu.rs`](../sandbox/src/crash_menu.rs) | Showing [crash reports](shipping.md#crash-reports) |
| [`debug_panel.rs`](../sandbox/src/debug_panel.rs) | The settings window (F1), made with egui |

## How it is put together

`App` implements `Game`. It is either `Loading`, with a `Preload`, or `Playing`, with the `Sandbox`.
The `Sandbox` owns everything that is not a component: the player, the pistol, the enemies' shared
state, the menu, and the settings.

In every fixed update, the host or a single player runs the rules of the game. Guests only do what does
not matter to others. A guest sends a `Wish`, and the host answers everyone with `News`; both are enums
in `online.rs`.

## Components in its level

[`main.scene.ron`](../sandbox/assets/main.scene.ron) uses the
[components of the engine](scene-components.md) and these:

| Name | Value | Effect |
|------|-------|--------|
| `lamp` | `(color, radius, hum)` | A lamp that the settings window controls |
| `impact_sound` | `(sound, volume: 1, speed: 1)` | Plays when something hits the entity |
| `spin` | `(x, y, z)` | Turns, in radians per second |
| `lifetime` | seconds | Despawns the entity after that |
| `stroll` | `(center, radius, speed)` | Walks in circles, and waves at visitors |
| `flight` | `(center, radius: (x, z), speed)` | Flies in an ellipse |
| `enemy` | `(patrol: [points])` | A guard. Needs `ragdoll`, `character`, `navigator`, and a child called `pistol`. |
| `surface` | `Stone`, `Wood`, `Metal` or `Glass` | What bullets do to it |
| `pane` | `(strength: 5)` | Glass that breaks |
| `health` | `(amount, rest)` | How well a player is |

`mark`, `wound`, `shard` and `stuck` are made by the game, and only occur in saved games.

The game looks for some entities by name: `player`, where the player starts, and `exhibit`, which shows
the model from the command line.

## Files that it writes

During development, they are in `sandbox/saves`, which git ignores. In a package, they are in the
[directory for the player's files](shipping.md#where-files-are), under `l2-sandbox`.

| File | Contents |
|------|----------|
| `settings.ron` | Everything that was chosen in the menu. Delete it to start with the defaults. |
| `quick.scene.ron` | The quick save (F5, F9) |
| `game_1.scene.ron` and so on | Saved games from the menu |
| `before_editing.scene.ron` | The game that goes on after the editor |
| `crashes/` | Crash reports |
| `log.txt` | The log, only in a package |
