use std::collections::{BTreeMap, HashSet};

use glam::Vec2;
use winit::{
    event::{ElementState, MouseScrollDelta, WindowEvent},
    keyboard::PhysicalKey,
};

pub use winit::{event::MouseButton, keyboard::KeyCode};

use crate::{Binding, Direction, GamepadButton, InputDevice, Stick, gamepad::GamepadEvent};

/// Sticks never return to exactly the center. Closer to it than this, they count as released.
const DEAD_ZONE: f32 = 0.15;
/// Many sticks cannot reach the very edge in every direction.
const EDGE: f32 = 0.95;
/// How far a stick has to be pushed to count as pressed, and to stay so.
const STICK_PRESSED: f32 = 0.5;
const STICK_HELD: f32 = 0.35;

/// Which buttons are down, and which changed this frame.
#[derive(Debug, Default)]
struct Buttons {
    down: HashSet<Binding>,
    pressed: HashSet<Binding>,
    released: HashSet<Binding>,
}

impl Buttons {
    fn set(&mut self, button: Binding, state: ElementState) {
        match state {
            // Only the first of several presses is new.
            ElementState::Pressed => {
                if self.down.insert(button) {
                    self.pressed.insert(button);
                }
            }
            ElementState::Released => {
                if self.down.remove(&button) {
                    self.released.insert(button);
                }
            }
        }
    }

    fn release_all(&mut self) {
        self.released.extend(self.down.drain());
    }

    fn release_gamepad(&mut self) {
        let gamepad = |b: &Binding| b.device() == InputDevice::Gamepad;
        self.released.extend(self.down.extract_if(gamepad));
    }

    fn end_frame(&mut self) {
        self.pressed.clear();
        self.released.clear();
    }
}

/// How far the sticks and triggers of a gamepad are moved, as it says itself.
#[derive(Clone, Copy, Debug, Default)]
struct Positions {
    sticks: [Vec2; 2],
    triggers: [f32; 2],
}

/// What was pressed since a call to [`Input::listen`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Listening {
    #[default]
    No,
    For(InputDevice),
    Heard(Binding),
}

/// Keyboard, mouse and gamepad state.
///
/// To let players choose the keys and buttons, do not ask for them here, but use
/// [`Controls`](crate::controls::Controls).
///
/// Keys are physical positions named after the US layout, so WASD stays in
/// place on other layouts.
///
/// The `just_*` methods, mouse motion and scroll describe the current *frame*.
/// Read them in [`Game::update`](crate::Game::update): a frame can run zero or
/// several fixed updates, which would miss or repeat them.
#[derive(Debug, Default)]
pub struct Input {
    buttons: Buttons,
    mouse_motion: Vec2,
    scroll: f32,
    /// What is left of the scrolling after the last whole line.
    scroll_rest: f32,
    /// By the number of the gamepad.
    gamepads: BTreeMap<usize, Positions>,
    /// Gamepads report to all programs, even if another window is in use.
    unfocused: bool,
    device: InputDevice,
    listening: Listening,
}

impl Input {
    pub fn key_down(&self, key: KeyCode) -> bool {
        self.down(Binding::Key(key))
    }

    pub fn key_just_pressed(&self, key: KeyCode) -> bool {
        self.just_pressed(Binding::Key(key))
    }

    pub fn key_just_released(&self, key: KeyCode) -> bool {
        self.just_released(Binding::Key(key))
    }

    pub fn mouse_down(&self, button: MouseButton) -> bool {
        self.down(Binding::Mouse(button))
    }

    pub fn mouse_just_pressed(&self, button: MouseButton) -> bool {
        self.just_pressed(Binding::Mouse(button))
    }

    pub fn mouse_just_released(&self, button: MouseButton) -> bool {
        self.just_released(Binding::Mouse(button))
    }

    pub fn down(&self, binding: Binding) -> bool {
        self.buttons.down.contains(&binding)
    }

    pub fn just_pressed(&self, binding: Binding) -> bool {
        self.buttons.pressed.contains(&binding)
    }

    pub fn just_released(&self, binding: Binding) -> bool {
        self.buttons.released.contains(&binding)
    }

    /// From 0 to 1. Only sticks and triggers have values in between.
    pub fn strength(&self, binding: Binding) -> f32 {
        let trigger = |i: usize| {
            let pulled = self.positions().map(|gamepad| gamepad.triggers[i]);
            pulled.fold(0.0, f32::max)
        };
        match binding {
            Binding::Stick(stick, direction) => along(self.stick(stick), direction).max(0.0),
            Binding::Gamepad(GamepadButton::LeftTrigger) => trigger(0),
            Binding::Gamepad(GamepadButton::RightTrigger) => trigger(1),
            Binding::WheelUp | Binding::WheelDown => f32::from(self.just_pressed(binding)),
            _ => f32::from(self.down(binding)),
        }
    }

    /// Where a stick of the gamepad is, with +X right and +Y up. The length is at most 1.
    pub fn stick(&self, stick: Stick) -> Vec2 {
        let sticks = self.positions().map(|gamepad| {
            let raw = gamepad.sticks[stick as usize];
            // Without a jump at the edge of the dead zone.
            let length = (raw.length() - DEAD_ZONE) / (EDGE - DEAD_ZONE);
            raw.normalize_or_zero() * length.clamp(0.0, 1.0)
        });
        // The others are not in use.
        let farthest = sticks.max_by(|a, b| a.length().total_cmp(&b.length()));
        farthest.unwrap_or_default()
    }

    fn positions(&self) -> impl Iterator<Item = &Positions> {
        self.gamepads.values().filter(|_| !self.unfocused)
    }

    /// Mouse movement this frame, with +X right and +Y down. This keeps
    /// reporting while the cursor is captured.
    pub fn mouse_motion(&self) -> Vec2 {
        self.mouse_motion
    }

    /// Scroll wheel movement this frame, in lines. Positive is away from the user.
    pub fn scroll(&self) -> f32 {
        self.scroll
    }

    /// 1, -1 or 0 depending on which of two opposing keys is held.
    pub fn axis(&self, negative: KeyCode, positive: KeyCode) -> f32 {
        f32::from(self.key_down(positive)) - f32::from(self.key_down(negative))
    }

    /// What was used last, for example to show the right buttons.
    pub fn device(&self) -> InputDevice {
        self.device
    }

    /// Waits for the player to press something on `device`, to be used in
    /// [`Controls::bind`](crate::controls::Controls::bind). Until then, nothing that is
    /// pressed has any other effect.
    ///
    /// The player can change their mind with Escape, with the Start button, or by using the
    /// other device. These two buttons can therefore not be chosen, so that they are always
    /// there to open a menu.
    pub fn listen(&mut self, device: InputDevice) {
        self.listening = Listening::For(device);
    }

    /// Whether nothing has been pressed yet since [`listen`](Self::listen).
    pub fn is_listening(&self) -> bool {
        matches!(self.listening, Listening::For(_))
    }

    /// What was pressed since [`listen`](Self::listen). Returns it only once.
    pub fn take_heard(&mut self) -> Option<Binding> {
        let Listening::Heard(binding) = self.listening else {
            return None;
        };
        self.listening = Listening::No;
        Some(binding)
    }

    fn hear(&mut self, binding: Binding, device: InputDevice) {
        let cancel = [
            Binding::Key(KeyCode::Escape),
            Binding::Gamepad(GamepadButton::Start),
        ];
        self.listening = if cancel.contains(&binding) || binding.device() != device {
            Listening::No
        } else {
            Listening::Heard(binding)
        };
    }

    /// Presses that are `consumed` by the user interface are left out. Releases are not,
    /// since their press may have come from before that.
    pub(crate) fn set(&mut self, binding: Binding, state: ElementState, consumed: bool) {
        if state == ElementState::Pressed {
            self.device = binding.device();
            if let Listening::For(device) = self.listening {
                self.hear(binding, device);
                return;
            }
            if consumed {
                return;
            }
        }
        self.buttons.set(binding, state);
    }

    pub(crate) fn window_event(&mut self, event: &WindowEvent, consumed: bool) {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                // Holding a key makes the system send more presses. If the first one was
                // consumed, these must not count either.
                if let PhysicalKey::Code(key) = event.physical_key
                    && !event.repeat
                {
                    self.set(Binding::Key(key), event.state, consumed);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.set(Binding::Mouse(*button), *state, consumed);
            }
            WindowEvent::MouseWheel { delta, .. } if !consumed => {
                self.add_scroll(match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    // Touchpads report pixels; treat 20 of them as a line.
                    MouseScrollDelta::PixelDelta(pixels) => pixels.y as f32 / 20.0,
                });
            }
            // Releases that happen while unfocused are never reported, which
            // would otherwise leave keys stuck down.
            WindowEvent::Focused(focused) => {
                self.unfocused = !focused;
                if self.unfocused {
                    self.buttons.release_all();
                }
            }
            _ => {}
        }
    }

    fn add_scroll(&mut self, lines: f32) {
        self.scroll += lines;
        if self.scroll_rest * lines < 0.0 {
            self.scroll_rest = 0.0;
        }
        self.scroll_rest += lines;
        if self.scroll_rest.abs() >= 1.0 {
            self.scroll_rest = self.scroll_rest.fract();
            let wheel = match lines > 0.0 {
                true => Binding::WheelUp,
                false => Binding::WheelDown,
            };
            self.set(wheel, ElementState::Pressed, false);
            self.set(wheel, ElementState::Released, false);
        }
    }

    /// `used` is told about buttons first, and returns whether the user interface needed them.
    pub(crate) fn gamepad_event(
        &mut self,
        gamepad: usize,
        event: GamepadEvent,
        mut used: impl FnMut(Binding, ElementState) -> bool,
    ) {
        let mut set = |input: &mut Self, binding, state| {
            if input.unfocused && state == ElementState::Pressed {
                return;
            }
            let consumed = !input.is_listening() && used(binding, state);
            input.set(binding, state, consumed);
        };
        match event {
            GamepadEvent::Button(button, state) => set(self, Binding::Gamepad(button), state),
            GamepadEvent::Trigger(button, value) => {
                let i = usize::from(button == GamepadButton::RightTrigger);
                self.gamepads.entry(gamepad).or_default().triggers[i] = value.clamp(0.0, 1.0);
            }
            GamepadEvent::Stick {
                stick,
                vertical,
                value,
            } => {
                let positions = self.gamepads.entry(gamepad).or_default();
                positions.sticks[stick as usize][usize::from(vertical)] = value;
                let position = self.stick(stick);
                for direction in [
                    Direction::Up,
                    Direction::Down,
                    Direction::Left,
                    Direction::Right,
                ] {
                    let binding = Binding::Stick(stick, direction);
                    let pushed = along(position, direction);
                    if pushed >= STICK_PRESSED && !self.down(binding) {
                        set(self, binding, ElementState::Pressed);
                    } else if pushed < STICK_HELD {
                        set(self, binding, ElementState::Released);
                    }
                }
                if position != Vec2::ZERO {
                    self.device = InputDevice::Gamepad;
                }
            }
            GamepadEvent::Disconnected => {
                self.gamepads.remove(&gamepad);
                for binding in self.buttons.down.clone() {
                    if binding.device() == InputDevice::Gamepad {
                        used(binding, ElementState::Released);
                    }
                }
                self.buttons.release_gamepad();
                self.device = InputDevice::KeyboardAndMouse;
            }
        }
    }

    pub(crate) fn add_mouse_motion(&mut self, delta: Vec2) {
        /// In units of the mouse. Someone who bumps into the table does not use the mouse.
        const INTENDED: f32 = 8.0;
        self.mouse_motion += delta;
        if self.mouse_motion.length() > INTENDED && !self.unfocused {
            self.device = InputDevice::KeyboardAndMouse;
        }
    }

    pub(crate) fn end_frame(&mut self) {
        self.buttons.end_frame();
        self.mouse_motion = Vec2::ZERO;
        self.scroll = 0.0;
    }
}

/// How far a stick is pushed in a direction.
fn along(stick: Vec2, direction: Direction) -> f32 {
    match direction {
        Direction::Up => stick.y,
        Direction::Down => -stick.y,
        Direction::Left => -stick.x,
        Direction::Right => stick.x,
    }
}

#[cfg(test)]
mod tests {
    use winit::event::{DeviceId, ElementState::*, TouchPhase};

    use super::*;

    const W: Binding = Binding::Key(KeyCode::KeyW);
    const SOUTH: Binding = Binding::Gamepad(GamepadButton::South);
    const PUSHED_UP: Binding = Binding::Stick(Stick::Left, Direction::Up);

    fn push(input: &mut Input, gamepad: usize, to: Vec2) {
        for (vertical, value) in [(false, to.x), (true, to.y)] {
            let event = GamepadEvent::Stick {
                stick: Stick::Left,
                vertical,
                value,
            };
            input.gamepad_event(gamepad, event, |_, _| false);
        }
    }

    fn press(input: &mut Input, button: GamepadButton, state: ElementState) {
        input.gamepad_event(0, GamepadEvent::Button(button, state), |_, _| false);
    }

    #[test]
    fn a_held_key_is_pressed_only_once() {
        let mut input = Input::default();
        input.set(W, Pressed, false);
        assert!(input.key_just_pressed(KeyCode::KeyW));
        input.end_frame();
        input.set(W, Pressed, false);
        assert!(input.key_down(KeyCode::KeyW));
        assert!(!input.key_just_pressed(KeyCode::KeyW));
    }

    #[test]
    fn tap_within_one_frame_is_seen() {
        let mut input = Input::default();
        input.set(SOUTH, Pressed, false);
        input.set(SOUTH, Released, false);
        assert!(input.just_pressed(SOUTH));
        assert!(input.just_released(SOUTH));
        assert!(!input.down(SOUTH));
    }

    #[test]
    fn losing_focus_releases_everything_until_it_is_back() {
        let mut input = Input::default();
        input.set(W, Pressed, false);
        push(&mut input, 0, Vec2::Y);
        input.end_frame();
        input.window_event(&WindowEvent::Focused(false), false);
        assert!(!input.key_down(KeyCode::KeyW));
        assert!(input.key_just_released(KeyCode::KeyW));
        assert!(input.just_released(PUSHED_UP));
        assert_eq!(input.stick(Stick::Left), Vec2::ZERO);
        input.end_frame();
        press(&mut input, GamepadButton::South, Pressed);
        push(&mut input, 0, Vec2::Y * 0.99);
        assert!(!input.just_pressed(SOUTH) && !input.just_pressed(PUSHED_UP));
        input.window_event(&WindowEvent::Focused(true), false);
        assert!(input.stick(Stick::Left).abs_diff_eq(Vec2::Y, 1e-5));
    }

    #[test]
    fn sticks_have_a_dead_zone_and_reach_their_full_strength() {
        let mut input = Input::default();
        push(&mut input, 0, Vec2::new(0.1, -0.1));
        assert_eq!(input.stick(Stick::Left), Vec2::ZERO);
        assert_eq!(input.device(), InputDevice::KeyboardAndMouse);
        // Just outside of it, they start slowly.
        push(&mut input, 0, Vec2::new(0.17, 0.0));
        let slow = input.stick(Stick::Left).x;
        assert!(slow > 0.0 && slow < 0.05, "{slow}");
        assert_eq!(input.device(), InputDevice::Gamepad);
        push(&mut input, 0, Vec2::splat(0.96));
        assert!((input.stick(Stick::Left).length() - 1.0).abs() < 1e-5);
        assert_eq!(input.stick(Stick::Right), Vec2::ZERO);
        // A second gamepad that nobody touches does not matter.
        push(&mut input, 1, Vec2::ZERO);
        assert!(input.stick(Stick::Left).length() > 0.9);
    }

    #[test]
    fn a_pushed_stick_is_like_a_button_that_does_not_flicker() {
        let mut input = Input::default();
        let up = |input: &mut Input, y| {
            input.end_frame();
            push(input, 0, Vec2::Y * y);
            (input.just_pressed(PUSHED_UP), input.down(PUSHED_UP))
        };
        assert_eq!(up(&mut input, 0.4), (false, false));
        assert_eq!(up(&mut input, 0.6), (true, true));
        assert_eq!(up(&mut input, 0.5), (false, true));
        assert_eq!(up(&mut input, 0.6), (false, true));
        assert_eq!(up(&mut input, 0.3), (false, false));
    }

    #[test]
    fn triggers_say_how_far_they_are_pulled() {
        let mut input = Input::default();
        let event = GamepadEvent::Trigger(GamepadButton::RightTrigger, 0.25);
        input.gamepad_event(0, event, |_, _| false);
        let trigger = |button| input.strength(Binding::Gamepad(button));
        assert_eq!(trigger(GamepadButton::RightTrigger), 0.25);
        assert_eq!(trigger(GamepadButton::LeftTrigger), 0.0);
    }

    #[test]
    fn unplugging_a_gamepad_lets_go_of_it() {
        let mut input = Input::default();
        input.set(W, Pressed, false);
        press(&mut input, GamepadButton::South, Pressed);
        push(&mut input, 0, Vec2::Y);
        let mut released = Vec::new();
        input.gamepad_event(0, GamepadEvent::Disconnected, |binding, _| {
            released.push(binding);
            false
        });
        assert_eq!(released.len(), 2);
        assert!(!input.down(SOUTH) && !input.down(PUSHED_UP) && input.down(W));
        assert_eq!(input.stick(Stick::Left), Vec2::ZERO);
    }

    #[test]
    fn listening_catches_the_next_press_and_nothing_else_sees_it() {
        let mut input = Input::default();
        input.listen(InputDevice::Gamepad);
        assert!(input.is_listening() && input.take_heard().is_none());
        let event = GamepadEvent::Button(GamepadButton::South, Pressed);
        input.gamepad_event(0, event, |_, _| panic!("the menu must not react"));
        assert!(!input.is_listening() && !input.just_pressed(SOUTH));
        assert_eq!(input.take_heard(), Some(SOUTH));
        assert_eq!(input.take_heard(), None);

        // Escape, Start and the other device cancel it.
        let start = Binding::Gamepad(GamepadButton::Start);
        for binding in [Binding::Key(KeyCode::Escape), start, W] {
            input.listen(InputDevice::Gamepad);
            input.set(binding, Pressed, false);
            assert!(!input.is_listening() && !input.just_pressed(binding));
            assert_eq!(input.take_heard(), None);
        }
    }

    #[test]
    fn consumed_presses_are_ignored_but_releases_are_not() {
        let mut input = Input::default();
        let click = |state| WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button: MouseButton::Left,
        };
        input.window_event(&click(Pressed), true);
        input.window_event(&click(Released), false);
        assert!(!input.mouse_just_pressed(MouseButton::Left));
        assert!(!input.mouse_just_released(MouseButton::Left));

        // Pressed in the game, then released above a window.
        input.window_event(&click(Pressed), false);
        assert!(input.mouse_down(MouseButton::Left));
        input.window_event(&click(Released), true);
        assert!(!input.mouse_down(MouseButton::Left));
        assert!(input.mouse_just_released(MouseButton::Left));
    }

    #[test]
    fn whole_lines_of_scrolling_are_presses_of_the_wheel() {
        let mut input = Input::default();
        let scroll = |lines| WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(0.0, lines),
            phase: TouchPhase::Moved,
        };
        input.window_event(&scroll(1.0), true);
        assert_eq!(input.scroll(), 0.0);
        input.window_event(&scroll(0.75), false);
        assert_eq!(input.scroll(), 0.75);
        assert!(!input.just_pressed(Binding::WheelUp));
        input.window_event(&scroll(0.75), false);
        assert!(input.just_pressed(Binding::WheelUp));
        assert_eq!(input.strength(Binding::WheelUp), 1.0);
        input.end_frame();
        assert_eq!(input.strength(Binding::WheelUp), 0.0);
        input.window_event(&scroll(-1.0), false);
        assert!(input.just_pressed(Binding::WheelDown) && !input.down(Binding::WheelDown));
    }
}
