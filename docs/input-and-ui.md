# Input and user interface

## Reading input

`Engine::input` has the state of the keyboard, the mouse and gamepads.

| Method | Meaning |
|--------|---------|
| `key_down`, `mouse_down`, `down(binding)` | Is held |
| `key_just_pressed`, `mouse_just_pressed`, `just_pressed(binding)` | Went down in this frame |
| `key_just_released`, `mouse_just_released`, `just_released(binding)` | |
| `axis(negative, positive)` | -1, 0 or 1 from two keys |
| `strength(binding)` | 0 to 1, for sticks and triggers |
| `stick(Stick::Left)` | +X is right, +Y up |
| `mouse_motion()` | Movement in this frame. +X is right, +Y down. |
| `scroll()` | Lines, positive away from the user |
| `device()` | What was used last: `KeyboardAndMouse` or `Gamepad` |

- Read everything about single frames in `Game::update`, not in `fixed_update`.
- Keys are places on the keyboard, named after the US layout. WASD stays where it is on others.
- Keys and clicks that a menu or debug window uses do not show up here.
- `Engine::set_cursor_captured(true)` hides the cursor and keeps it in the window, for looking around.

## Rebindable controls

![The page of the menu where players choose other keys](images/menu.jpg)

List what players can do, and ask for actions instead of keys:

```rust
use l2_engine::{
    Binding, Direction, Engine, GamepadButton, InputDevice, KeyCode, Stick,
    controls::{Action, Controls},
};

#[derive(Clone, Copy, PartialEq)]
enum Move {
    Left,
    Right,
    Jump,
}

impl Action for Move {
    const ALL: &'static [Self] = &[Self::Left, Self::Right, Self::Jump];

    // Used in files, so it should never change.
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Jump => "jump",
        }
    }

    fn defaults(self) -> Vec<Binding> {
        let stick = |direction| Binding::Stick(Stick::Left, direction);
        match self {
            Self::Left => vec![Binding::Key(KeyCode::KeyA), stick(Direction::Left)],
            Self::Right => vec![Binding::Key(KeyCode::KeyD), stick(Direction::Right)],
            Self::Jump => vec![
                Binding::Key(KeyCode::Space),
                Binding::Gamepad(GamepadButton::South),
            ],
        }
    }
}

fn update(engine: &mut Engine, controls: &Controls<Move>) {
    let sideways = controls.axis(&engine.input, Move::Left, Move::Right);
    if controls.just_pressed(&engine.input, Move::Jump) {
        println!("jump at {sideways}");
    }
}

/// When the player clicks on "change" in a menu.
fn start_to_rebind(engine: &mut Engine) {
    engine.input.listen(InputDevice::KeyboardAndMouse);
}

/// In every frame after that.
fn finish_rebinding(engine: &mut Engine, controls: &mut Controls<Move>, action: Move) {
    if let Some(binding) = engine.input.take_heard() {
        controls.bind(action, binding);
    }
}
```

- While the engine is listening, nothing that is pressed has any other effect. Escape, the Start button
  or the other device cancel it, so these two buttons cannot be bound.
- `Controls` can be saved as part of the [settings](shipping.md#settings).
- `binding.label(engine.gamepads.style())` is a short name to show to players.
- `controls.reset(device)` goes back to the defaults.

[`controls_menu.rs`](../sandbox/src/controls_menu.rs) is a complete menu page.

## Gamepads

Gamepads can be plugged in at any time. If there are several, all of them control the same player.

| `Engine::gamepads` | |
|--------------------|---|
| `rumble(strong, weak, duration)` | Only if the player uses a gamepad |
| `rumble_strength` | A setting for players |
| `was_unplugged()` | In this frame. It is polite to pause the game. |
| `style()` | Xbox, PlayStation or Nintendo labels |

## User interface

The interface is described again in every frame in `Game::ui`. There are no objects to keep up to
date: what is not described is gone.

```rust
use l2_engine::{Engine, ui::{Anchor, Style, Ui}};

struct Menu {
    open: bool,
    volume: f32,
    fullscreen: bool,
    name: String,
}

impl Menu {
    fn show(&mut self, engine: &mut Engine, ui: &mut Ui) {
        if !self.open {
            return;
        }
        let style = Style { anchor: Some(Anchor::CENTER), ..ui.theme.panel };
        ui.modal(style, |ui| {
            ui.label("Volume");
            if ui.slider("volume", &mut self.volume, 0.0..=1.0) {
                engine.audio.set_master_volume(self.volume * self.volume);
            }
            if ui.checkbox("Fullscreen", &mut self.fullscreen) {
                engine.set_fullscreen(self.fullscreen);
            }
            if ui.text_field("name", &mut self.name).submitted {
                println!("Hello, {}", self.name);
            }
            if ui.button("Resume") {
                self.open = false;
                engine.time.set_paused(false);
            }
        });
    }
}
```

| Element | Notes |
|---------|-------|
| `label(text)`, `text(text, style)` | |
| `button(label)` | Returns whether it was clicked. The label is also its key. |
| `button_with_key(key, label)` | For labels that change |
| `checkbox`, `slider` | Return whether the value was changed |
| `text_field(key, &mut text)` | `editing`, `changed`, `submitted`, `cancelled` |
| `progress(fraction, color)` | A bar |
| `image(texture, tint, style)` | |
| `container(style, …)` | Groups elements |
| `modal(style, …)` | A menu. It covers everything, and can be used with a keyboard or a gamepad. |
| `interactive`, `adjustable` | For your own widgets. See [`widgets.rs`](../crates/l2_ui/src/widgets.rs). |

### Keys

An element is recognized by its key from one frame to the next. Wrap each entry of a list that can
change in `ui.scope(key, …)`, so that equal labels are told apart.

### Layout

`Style` works like flexbox: `axis`, `align`, `justify`, `gap`, `padding`, `margin`, `grow` and `wrap`.
`Style::row(gap)` and `Style::column(gap)` are good starting points. `anchor` places an element on top of
its parent instead of next to its siblings. Sizes are `Length::Auto`, `Points` or `Fraction`.

Lengths are in points: one pixel on ordinary screens, and more on dense ones. `Engine::ui_scale` makes
everything larger.

### Look

`ui.theme` changes the widgets that follow, and `Engine::set_ui_theme` all of them. Colors are linear;
`srgb(0xff8800)` converts those from image editors. `Engine::load_font` adds fonts; the default is
Open Sans.

For shapes that are not widgets, such as a crosshair, draw on
[the canvas](rendering.md#the-canvas).

## Debug windows

`Game::debug_ui` uses [egui](https://www.egui.rs), for tools that players do not see:

```rust
use l2_engine::{Engine, egui};

fn debug_ui(engine: &mut Engine, ui: &mut egui::Ui) {
    egui::Window::new("Rendering").show(ui.ctx(), |ui| {
        let mut quality = engine.renderer.quality();
        let slider = egui::Slider::new(&mut quality.resolution, 0.25..=1.0);
        if ui.add(slider.text("resolution")).changed() {
            engine.renderer.set_quality(quality);
        }
        engine.show_profiler(ui);
    });
}
```
