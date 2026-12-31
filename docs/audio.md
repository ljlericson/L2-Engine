# Audio

`Engine::audio` plays sounds and music, for headphones or two speakers.

```rust
use l2_engine::{BoxError, Engine, math::Vec3};
use l2_engine::audio::{Group, Place, Playback};

fn examples(engine: &mut Engine) -> Result<(), BoxError> {
    let music = engine.load_music(engine.files.asset("music.ogg"))?;
    engine.audio.play_music(&music, 3.0); // Fades in for 3 seconds.

    let click = engine.load_sound(engine.files.asset("sounds/click.wav"))?;
    engine.audio.play_with(&click, Playback { group: Group::Interface, ..Default::default() });

    let shot = engine.load_sound(engine.files.asset("sounds/shot.wav"))?;
    let position = Vec3::new(3.0, 1.0, -10.0);
    engine.audio.play_at(&shot, position);
    engine.audio.play_with(&shot, Playback {
        volume: 0.8,
        speed: 0.9,
        place: Some(Place { radius: 4.0, range: 300.0, ..Place::new(position) }),
        ..Default::default()
    });
    Ok(())
}
```

| Type | Use it for | Memory |
|------|------------|--------|
| `Sound` | Effects. Loading the same file again returns the same sound. | Uncompressed, about 0.4 MB per second |
| `Music` | Long recordings that repeat | Decoded while it plays |

Both read WAV, Ogg Vorbis, FLAC and MP3. Prefer Ogg Vorbis or FLAC for music: MP3 files have a short
silence at both ends.

For something that hums or rattles as long as it exists, give the entity a `SoundSource`
([reference](scene-components.md#sound_source)). It follows the entity, and its volume and speed can
change at any time.

## Controlling a sound

`play`, `play_at` and `play_with` return a `Voice`:

| Method | Effect |
|--------|--------|
| `stop(voice)`, `is_playing(voice)` | |
| `set_volume`, `set_speed` | |
| `set_position(voice, position)` | Moves a sound that was started with a place |

At most 64 sounds play at once. Beyond that, the quietest one ends.

## Volume

Every sound belongs to a group:

| Group | Contents |
|-------|----------|
| `Effects` | Sounds of the world. They pause together with the game. |
| `Music` | |
| `Interface` | Sounds of menus |

`set_master_volume` and `set_group_volume` change the volume, and `set_group_paused` holds a group.
Hearing is not linear, so use the square of a slider's value.

## Listener

Sounds are heard from where the camera is. The engine takes care of that.

Sound takes time to travel, which also causes the Doppler effect. `set_speed_of_sound` changes how
fast it is: lower values exaggerate, and `f32::INFINITY` switches this off, together with echoes.

If something moves more than 10 m at once, it counts as teleported and does not whoosh.

## Acoustics

The engine sends out rays to find out what the surroundings are like, and uses the colliders for that:

- **Rooms** reverberate, depending on their size and on the `absorption` of the walls.
- **Echoes** come from walls that are at least 8 m away.
- **Muffling** dampens sounds behind walls, unless they find a way around.

`Engine::acoustics` has two switches: `rooms` and `muffling`. With `rooms` off, the game can describe the
surroundings itself with `Audio::set_room`. `Playback::echo` sets how much a single sound takes part.

People are ignored, and so are things without a collider.

## Without a sound device

Everything still works, but is silent. If a device gets lost, for example because headphones were
unplugged, the engine tries to get one back every five seconds.
