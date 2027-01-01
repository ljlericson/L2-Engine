# Characters

A character is built from components that work alone and together:

| Component | What it adds |
|-----------|--------------|
| `CharacterController` | Walks, climbs steps, jumps, crouches, pushes things |
| `Navigator` | Finds a way through the world, and controls the walking |
| `Animator` | Plays the model's animations |
| `FootPlacement` | Puts the feet on uneven ground |
| `Ragdoll` | A physical body that staggers, falls and gets up |

Two more modules help with decisions: `senses` for seeing and hearing, and `navigation` for finding
places. In a scene file, a complete character looks like this:

```ron
(
    model: "character.glb",
    animation: (clip: "idle"),
    animation_events: {"walk": [(0, "step"), (0.5, "step")]},
    foot_placement: (),
    ragdoll: (),
    character: (),
    navigator: (speed: 1.4),
)
```

All fields and defaults are in the [component reference](scene-components.md).

## Walking

The `Transform` of a character is where its feet are. The game says where to go, and turns the
character as it likes:

```rust
use l2_engine::{Engine, KeyCode, character::CharacterController, math::Vec3};

// Call this from `Game::update`.
fn control(engine: &mut Engine) {
    for player in engine.world.query::<&mut CharacterController>().iter() {
        let input = &engine.input;
        // In m/s. This stays the same until it is changed.
        player.movement = Vec3::X * input.axis(KeyCode::KeyA, KeyCode::KeyD) * 3.0;
        player.crouch = input.key_down(KeyCode::KeyC);
        if input.key_just_pressed(KeyCode::Space) {
            player.jump();
        }
    }
}
```

| Method | Returns |
|--------|---------|
| `velocity()` | How it really moves |
| `is_grounded()`, `is_crouched()` | It may stay crouched because there is no room to stand up |
| `landing_speed()` | How fast it hit the ground, in the step in which it landed |
| `eye_height(alpha)` | Height of the eyes above the feet, smoothed over steps |
| `offset(alpha)` | Correction to add to the camera in multiplayer |

To the physics, a character is an upright capsule. A `Collider` on the same entity is ignored.
Characters with a `Parent` are not supported and stay where they are.

## Animation

`Animator` finds the clips of the entity's model by name. If the model has no such clip, nothing
moves.

| Method | Effect |
|--------|--------|
| `play(clip, fade)` | Repeats a clip, after blending into it for `fade` seconds. Can be called all the time. |
| `play_once(clip, fade)` | Plays it from the start, and stays in the last pose. `finished()` tells when. |
| `blend(&[(clip, value)], value, fade)` | Mixes clips by speed, so that feet do not slide |
| `play_over(bone, clip, fade)` | Lets a part of the body do something else, for example reload while walking |
| `play_once_over`, `stop_over` | The same once, and the end of it |
| `turn_bone(bone, rotation)` | Turns a bone in addition to the clips, to look or aim somewhere |
| `speed` (field) | Plays faster, slower or backwards |

```rust
use l2_engine::{animation::Animator, character::CharacterController, ecs::World};

// Call this from `Game::fixed_update`.
fn animate(world: &World) {
    for (animator, character) in world.query::<(&mut Animator, &CharacterController)>().iter() {
        // The values are the speeds in m/s that the clips were made for.
        let gaits = [("idle", 0.0), ("walk", 1.4), ("run", 4.0)];
        animator.blend(&gaits, character.velocity().length(), 0.2);
    }
}
```

For `blend`, the same foot should touch the ground at the start of each clip.

### Animation events

`AnimationEvents` name moments in clips. Read them with `Animator::events` in `fixed_update`:

```rust
use l2_engine::{Engine, Transform, animation::Animator, audio::Sound};

fn footsteps(engine: &mut Engine, step: &Sound) {
    let audio = &mut engine.audio;
    for (animator, place) in engine.world.query::<(&Animator, &Transform)>().iter() {
        if animator.events().any(|event| event == "step") {
            audio.play_at(step, place.translation);
        }
    }
}
```

### Things in hands

A child with a `bone` follows that bone of its parent's model. In code, use
`hierarchy::attach_to_bone` to pick something up without moving it, and
`animation::bone_transform` to find out where a bone is.

### Models

`FootPlacement` and `Ragdoll` need the model of a person who stands upright while not animated.
Bones are recognized by common names, such as those of Mixamo or Blender: `LeftUpLeg`, `up_leg.L`,
`upperarm_l`. Otherwise, name them in `Ragdoll::bones`. The arms and the neck must be attached to the
same bone, and there must be at least one bone between the pelvis and the chest. glTF models face
+Z, which is backwards in this engine; see [conventions](architecture.md#conventions).

## Ragdolls

![An explosion lifts three people off their feet](images/ragdolls.jpg)

A `Ragdoll` follows the animation exactly until something hits it, or until it is pushed. Then the
physics take over: muscles pull the body toward the animation, the person takes steps to keep their
balance, leans on walls, falls, and gets up again.

```rust
use l2_engine::{Engine, ecs::Entity, math::Vec3, ragdoll::Ragdoll};

fn hit(engine: &mut Engine, person: Entity, direction: Vec3, point: Vec3) {
    engine.physics.apply_impulse_at(person, direction * 40.0, point);
    if let Some(mut body) = engine.world.get_mut::<Ragdoll>(person) {
        body.strength *= 0.8;
        if body.strength < 0.2 {
            body.knock_out(f32::INFINITY);
        }
    }
}
```

| State | Meaning |
|-------|---------|
| `Animated` | Follows the animation |
| `Balancing` | Was hit, and tries to stay on its feet |
| `Falling`, `Down`, `GettingUp` | |
| `Returning` | Goes back to the animation |

While `in_control()` is true, the physics move the entity. The game should not do that then, except
to teleport it. The controller and the navigator respect this by themselves.

Set `steady` for characters that are controlled by a player: the body is solid and can be hit, but
never loses its balance.

Raycasts report the `BodyPart` they hit, and `Physics::bone(entity, part)` names its bone, for
example to attach a wound.

## Navigation

![Points show where characters can walk, and labels what the guards are doing](images/navigation.jpg)

The settings window of the sandbox (F1) can show this.

A `Navigator` needs a `CharacterController`. Tell it where to go:

```rust
use l2_engine::{Engine, ecs::Entity, math::Vec3};
use l2_engine::navigation::{Navigator, NavigatorState};

fn patrol(engine: &mut Engine, guard: Entity, goal: Vec3) -> bool {
    let Some(mut navigator) = engine.world.get_mut::<Navigator>(guard) else {
        return false;
    };
    navigator.speed = 1.4;
    navigator.go_to(goal); // Can be called all the time.
    navigator.state() == NavigatorState::Arrived
}
```

The character walks around walls, up stairs, past other people and around things in the way. The game
still decides where it looks, and plays the animations. While the state is `Idle`, the game can set
`movement` itself.

`Blocked` means that it is as close as it could get, or gave up.

### Finding places

`Engine::navigation` knows where people can walk. It finds this out by itself from all colliders,
within 24 m of each navigator.

| Method | Purpose |
|--------|---------|
| `find_path(from, to)` | The shortest way. Check `complete`: otherwise it only leads as close as possible. |
| `nearest(point, max_distance)` | The closest place to stand |
| `can_walk(from, to)` | Whether a straight line is free |
| `explore(from, max_distance, visit)` | All reachable places, the nearest first. Good for finding cover. |
| `prepare(center, radius)` | Builds the surroundings at once, for loading screens |
| `knows(point)` | Whether the surroundings of a point are known |

Everyone shares the same `NavigationSettings`: the size of a person, the highest step (0.35 m), the
steepest slope (45°) and the precision (0.2 m). To use others, replace `engine.navigation` with
`Navigation::new(settings)`. Keep them in line with your `CharacterController`.

## Senses

`Vision` is a cone in which someone sees. Walls block it; people and `see_through` colliders do not.

```rust
use l2_engine::{Engine, ecs::Entity, math::Vec3, senses::{Noise, Vision}};

fn notices(engine: &Engine, eyes: Vec3, forward: Vec3, target: Vec3) -> bool {
    let vision = Vision { range: 20.0, angle: 130.0 };
    vision.sees(&engine.physics, eyes, forward, target)
}

fn fire(engine: &mut Engine, shooter: Entity, position: Vec3) {
    engine.noises.make(Noise { position, range: 40.0, source: Some(shooter) });
}

// Call this from `Game::fixed_update`.
fn hears(engine: &Engine, own: Entity, ears: Vec3) -> Option<Vec3> {
    let mut heard = engine.noises.heard(&engine.physics, ears);
    heard.find(|noise| noise.source != Some(own)).map(|noise| noise.position)
}
```

A noise lasts for the next `fixed_update`. Behind walls, it reaches half as far. Noises have nothing to
do with sounds: play a [sound](audio.md) for the player, and make a noise for the characters.

A full example, with guards who patrol, search and take cover, is
[`enemies.rs`](../sandbox/src/enemies.rs).
