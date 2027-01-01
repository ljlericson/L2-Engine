# Multiplayer

One player is the *host*. Their computer decides about everything that happens. The others are
*guests*, and see what the host tells them. By default, up to eight can play together.

![A guest called Robin in front of the host, with the chat on the left](images/multiplayer.jpg)

The engine keeps these in sync:

- The scene, as it is when a guest joins, and everything that appears or disappears later.
- The place of every entity in it, and the poses of characters and ragdolls.
- One character per player. Guests move theirs at once, without waiting for the host. If something
  was in the way, it is corrected.

The game has to do the rest, with messages.

## Hosting and joining

```rust
use l2_engine::{BoxError, Engine, scene::SceneId};
use l2_engine::multiplayer::{HostOptions, MultiplayerEvent};

/// The scene goes on as before.
fn host(engine: &mut Engine, level: SceneId) -> Result<u16, BoxError> {
    engine.host_game(level, HostOptions { name: "Ann".into(), ..Default::default() })
}

fn join(engine: &mut Engine) {
    // An event tells whether it has worked.
    engine.join_game("192.168.1.7", "Ben");
}

// Call this from `Game::update`.
fn update(engine: &mut Engine, level: &mut SceneId) {
    for event in engine.multiplayer.take_events() {
        match event {
            MultiplayerEvent::Joined(player) if !engine.multiplayer.is_guest() => {
                let character = engine.spawn_prefab(*level, "player", ());
                engine.multiplayer.set_character(player, character);
            }
            MultiplayerEvent::Joined(_) => {}
            MultiplayerEvent::Left(player, name) => println!("{name} ({player:?}) has left"),
            // Only guests get this.
            MultiplayerEvent::SceneLoaded(scene) => {
                engine.unload_scene(*level);
                *level = scene;
            }
            MultiplayerEvent::Disconnected(reason) => println!("{reason}"),
        }
    }
}
```

| Call | Purpose |
|------|---------|
| `Engine::host_game(scene, options)` | Returns the port |
| `Engine::join_game(address, name)` | The address can have a port: `example.com:47620` |
| `Engine::share_scene(scene)` | Everyone goes to another scene. Call it before unloading the old one. |
| `Engine::leave_game()` | If the host leaves, the game ends for everyone |
| `Multiplayer::search()`, `found()`, `stop_search()` | Games in the local network |
| `Multiplayer::address()` | What others in the same network have to enter |
| `Multiplayer::kick(player, reason)` | Only for the host |

Only computers with the same title and version in the `WindowConfig` can play together. The files that
the scene uses, such as models, must already be there; they are not sent.

## Who decides

Run the rules of the game only on the host:

```rust
use l2_engine::Engine;

fn fixed_update(engine: &mut Engine) {
    if !engine.multiplayer.is_guest() {
        // Enemies, doors, scores. This also runs when someone plays alone.
    }
    // Effects and sounds that everyone can work out alone.
}
```

On guests, entities of the host have a `Mirrored` component. Changes to them get lost.

- `scene::Local` keeps an entity from being shared, for what everyone can have for themselves, such as
  the casings of a pistol.
- Keep `Multiplayer::look` up to date with where the player looks. The host turns the characters of
  others with it.
- Add `CharacterController::offset` to the position of the camera, to hide corrections.

## Messages

Use one type for all messages, usually an enum. What guests want is a wish: send it to the host, who
decides. What everyone should see or hear comes from the host.

```rust
use l2_engine::{Engine, math::Vec3, multiplayer::{NetId, To}};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
enum Message {
    // From guests
    WantsToOpen(NetId),
    // From the host
    Explosion(Vec3),
}

fn receive(engine: &mut Engine) {
    for message in engine.multiplayer.receive::<Message>() {
        match message.contents {
            Message::WantsToOpen(id) if engine.multiplayer.is_host() => {
                // Check whether they are close enough before believing it.
                if let Some(door) = engine.multiplayer.entity(id) {
                    println!("player {} opens {door:?}", message.from.number());
                }
            }
            Message::Explosion(position) if engine.multiplayer.is_guest() => {
                println!("boom at {position}");
            }
            _ => {} // Nonsense.
        }
    }
}

fn explode(engine: &mut Engine, position: Vec3) {
    engine.multiplayer.send(To::Guests, &Message::Explosion(position));
}
```

- Messages arrive for certain and in order.
- Entities have other ids on other computers. Send their `NetId`: `net_id(entity)` and `entity(id)`
  convert. New entities get one at the end of the fixed update.
- The binary format does not support `#[serde(untagged)]`, `flatten` and `skip_serializing_if` in
  messages.

### Components

Only position and pose are kept up to date. For other components, call `mirror_component` with the
name they have in scene files:

```rust
use l2_engine::Engine;

fn new(engine: &mut Engine) {
    // After `register_component::<Health>("health")`.
    engine.multiplayer.mirror_component("health");
}
```

Changes take up to a tenth of a second. Do not use this for what changes all the time.

## Shooting at what you see

Guests see everything about a tenth of a second late. When a guest fires, the host uses the `delay` of
the message to look at where people were for them:

```rust
use l2_engine::{Engine, ecs::Entity, math::Vec3, physics::RayHit};

fn guest_fires(
    engine: &Engine,
    shooter: Entity,
    from: Vec3,
    direction: Vec3,
    delay: f32, // `Message::delay`
) -> Option<RayHit> {
    let others = |entity| entity != shooter;
    engine.physics.raycast_delayed(from, direction, 100.0, delay, others)
}
```

This remembers half a second, and only for people with a `Ragdoll`.

## Over the internet

Games use UDP port 47620, or one of the next three if it is taken. In a local network, nothing has to be
set up. Over the internet, the host has to open the port in their router; there is no server that helps
players to find each other.

## Security

- **Nothing is encrypted.** Whoever is between the players can read and change everything. Do not send
  passwords, and tell players not to write anything secret into a chat.
- The host checks that a guest is really at its address before it remembers anything or sends much.
- Scenes from a host can only refer to files inside the game's assets.
- Treat every wish of a guest as if it came from a cheater: check distances, ammunition and rates.

## The network library

`l2_net` can be used without the engine. `Host` and `Guest` exchange messages, which arrive for certain
and in order, and datagrams, which arrive at once or not at all.

| Limit | Value |
|-------|-------|
| Datagram | 1150 bytes (`MAX_DATAGRAM`) |
| Message | 8 MiB (`MAX_MESSAGE`) |

`SimulatedNetwork` is a network inside the program with latency, jitter and loss, for tests. The caller
says what time it is, so tests have the same result in every run. `wire` turns any serde type into
compact bytes. It accepts any input: bytes that make no sense are an error.

The sandbox's messages are in [`online.rs`](../sandbox/src/online.rs).
