use std::time::{Duration, Instant};

use gilrs::{
    Axis, Button, EventType, GamepadId, Gilrs, GilrsBuilder,
    ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Repeat, Replay, Ticks},
};
use winit::event::ElementState;

use crate::{Binding, GamepadButton, GamepadStyle, Input, InputDevice, Stick};

/// The connected gamepads. What is pressed on them is part of the [`Input`].
///
/// They can be plugged in at any time. If there are several, all of them control the same
/// player.
pub struct Gamepads {
    /// `None` if this system has no support for them.
    devices: Option<Gilrs>,
    /// The one that was used last.
    current: Option<GamepadId>,
    unplugged: bool,
    /// They stop when they are dropped.
    rumbling: Vec<(Effect, Instant)>,
    /// Multiplies the strength of each [`rumble`](Self::rumble). 1 by default.
    pub rumble_strength: f32,
}

/// Something changed on a gamepad.
#[derive(Clone, Copy, Debug)]
pub(crate) enum GamepadEvent {
    Button(GamepadButton, ElementState),
    /// How far a trigger is pulled, from 0 to 1.
    Trigger(GamepadButton, f32),
    /// The position of a stick along one of its axes, from -1 to 1. Up is positive.
    Stick {
        stick: Stick,
        vertical: bool,
        value: f32,
    },
    Disconnected,
}

impl Gamepads {
    pub(crate) fn new() -> Self {
        // Triggers count as pressed long before they are pulled all the way.
        let devices = GilrsBuilder::new().set_axis_to_btn(0.4, 0.3).build();
        let devices = devices.inspect_err(|e| log::warn!("gamepads do not work: {e}"));
        Self {
            devices: devices.ok(),
            current: None,
            unplugged: false,
            rumbling: Vec::new(),
            rumble_strength: 1.0,
        }
    }

    /// What the connected gamepads are called.
    pub fn names(&self) -> impl Iterator<Item = String> {
        let devices = self.devices.iter();
        devices.flat_map(|devices| {
            devices
                .gamepads()
                .map(|(_, gamepad)| gamepad.name().to_owned())
        })
    }

    /// Whether the gamepad that the player was using has disappeared in this frame, for
    /// example because its battery is empty. It is polite to pause the game then.
    pub fn was_unplugged(&self) -> bool {
        self.unplugged
    }

    /// What is printed on the buttons of the gamepad that was used last, for
    /// [`Binding::label`].
    pub fn style(&self) -> GamepadStyle {
        let gamepad = self.devices.as_ref().zip(self.current);
        let gamepad = gamepad.and_then(|(devices, id)| devices.connected_gamepad(id));
        match gamepad.and_then(|gamepad| gamepad.vendor_id()) {
            Some(0x054c) => GamepadStyle::PlayStation,
            Some(0x057e) => GamepadStyle::Nintendo,
            _ => GamepadStyle::Xbox,
        }
    }

    /// Lets the gamepad shake, if the player uses one. `strong` is the slow, heavy motor and
    /// `weak` the fast one, both from 0 to 1. Several of these at the same time add up.
    pub fn rumble(&mut self, strong: f32, weak: f32, duration: Duration) {
        let (Some(devices), Some(id)) = (&mut self.devices, self.current) else {
            return;
        };
        let gamepad = devices.connected_gamepad(id);
        let supported = gamepad.is_some_and(|gamepad| gamepad.is_ff_supported());
        if !supported || self.rumble_strength <= 0.0 {
            return;
        }
        let ticks = Ticks::from_ms(duration.as_millis().clamp(50, 10_000) as u32);
        let magnitude = |motor: f32| {
            let share = (motor * self.rumble_strength).clamp(0.0, 1.0);
            (share * f32::from(u16::MAX)) as u16
        };
        let kinds = [
            BaseEffectType::Strong {
                magnitude: magnitude(strong),
            },
            BaseEffectType::Weak {
                magnitude: magnitude(weak),
            },
        ];
        let mut effect = EffectBuilder::new();
        for kind in kinds {
            effect.add_effect(BaseEffect {
                kind,
                scheduling: Replay {
                    play_for: ticks,
                    // It would start again before it is stopped.
                    with_delay: ticks + Ticks::from_ms(200),
                    ..Default::default()
                },
                ..Default::default()
            });
        }
        effect.repeat(Repeat::For(ticks)).gamepads(&[id]);
        let effect = effect.finish(devices);
        match effect.and_then(|effect| effect.play().map(|()| effect)) {
            Ok(effect) => {
                // Some more, since they are not started right away.
                let end = Instant::now() + duration + Duration::from_millis(200);
                self.rumbling.push((effect, end));
            }
            Err(error) => log::debug!("the gamepad does not rumble: {error}"),
        }
    }

    /// Passes on what has happened since the last frame. `used` is told about buttons first,
    /// and returns whether the user interface needed them.
    pub(crate) fn update(
        &mut self,
        input: &mut Input,
        mut used: impl FnMut(Binding, ElementState) -> bool,
    ) {
        let now = Instant::now();
        self.rumbling.retain(|(_, end)| *end > now);
        self.unplugged = false;
        let Some(devices) = &mut self.devices else {
            return;
        };
        while let Some(event) = devices.next_event() {
            match event.event {
                EventType::Connected => {
                    log::info!("gamepad connected: {}", devices.gamepad(event.id).name());
                }
                EventType::Disconnected => {
                    log::info!("gamepad disconnected: {}", devices.gamepad(event.id).name());
                    self.unplugged |= self.current == Some(event.id);
                }
                _ => {}
            }
            if let Some(change) = translate(event.event) {
                input.gamepad_event(event.id.into(), change, &mut used);
                if input.device() == InputDevice::Gamepad {
                    self.current = Some(event.id);
                }
            }
        }
        if input.device() != InputDevice::Gamepad {
            // It may be lying on a table.
            self.current = None;
        }
    }
}

/// Returns `None` for what most gamepads do not have.
fn translate(event: EventType) -> Option<GamepadEvent> {
    Some(match event {
        EventType::ButtonPressed(button, _) => {
            GamepadEvent::Button(known(button)?, ElementState::Pressed)
        }
        EventType::ButtonReleased(button, _) => {
            GamepadEvent::Button(known(button)?, ElementState::Released)
        }
        EventType::ButtonChanged(button, value, _) => match known(button)? {
            trigger @ (GamepadButton::LeftTrigger | GamepadButton::RightTrigger) => {
                GamepadEvent::Trigger(trigger, value)
            }
            _ => return None,
        },
        EventType::AxisChanged(axis, value, _) => {
            let (stick, vertical) = match axis {
                Axis::LeftStickX => (Stick::Left, false),
                Axis::LeftStickY => (Stick::Left, true),
                Axis::RightStickX => (Stick::Right, false),
                Axis::RightStickY => (Stick::Right, true),
                _ => return None,
            };
            GamepadEvent::Stick {
                stick,
                vertical,
                value,
            }
        }
        EventType::Disconnected => GamepadEvent::Disconnected,
        _ => return None,
    })
}

fn known(button: Button) -> Option<GamepadButton> {
    Some(match button {
        Button::South => GamepadButton::South,
        Button::East => GamepadButton::East,
        Button::North => GamepadButton::North,
        Button::West => GamepadButton::West,
        Button::LeftTrigger => GamepadButton::LeftShoulder,
        Button::RightTrigger => GamepadButton::RightShoulder,
        Button::LeftTrigger2 => GamepadButton::LeftTrigger,
        Button::RightTrigger2 => GamepadButton::RightTrigger,
        Button::LeftThumb => GamepadButton::LeftStick,
        Button::RightThumb => GamepadButton::RightStick,
        Button::Select => GamepadButton::Select,
        Button::Start => GamepadButton::Start,
        Button::DPadUp => GamepadButton::Up,
        Button::DPadDown => GamepadButton::Down,
        Button::DPadLeft => GamepadButton::Left,
        Button::DPadRight => GamepadButton::Right,
        _ => return None,
    })
}
