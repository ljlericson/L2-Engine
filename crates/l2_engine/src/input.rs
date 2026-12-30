use std::{collections::HashSet, hash::Hash};

use glam::Vec2;
use winit::{
    event::{ElementState, MouseScrollDelta, WindowEvent},
    keyboard::PhysicalKey,
};

pub use winit::{event::MouseButton, keyboard::KeyCode};

/// Which buttons are down, and which changed this frame.
#[derive(Debug)]
struct Buttons<T> {
    down: HashSet<T>,
    pressed: HashSet<T>,
    released: HashSet<T>,
}

impl<T> Default for Buttons<T> {
    fn default() -> Self {
        Self {
            down: HashSet::new(),
            pressed: HashSet::new(),
            released: HashSet::new(),
        }
    }
}

impl<T: Copy + Eq + Hash> Buttons<T> {
    fn set(&mut self, button: T, state: ElementState) {
        match state {
            // Key repeat sends further presses, which `insert` reports as not new.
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

    fn end_frame(&mut self) {
        self.pressed.clear();
        self.released.clear();
    }
}

/// Keyboard and mouse state.
///
/// Keys are physical positions named after the US layout, so WASD stays in
/// place on other layouts.
///
/// The `just_*` methods, mouse motion and scroll describe the current *frame*.
/// Read them in [`Game::update`](crate::Game::update): a frame can run zero or
/// several fixed updates, which would miss or repeat them.
#[derive(Debug, Default)]
pub struct Input {
    keys: Buttons<KeyCode>,
    mouse: Buttons<MouseButton>,
    mouse_motion: Vec2,
    scroll: f32,
}

impl Input {
    pub fn key_down(&self, key: KeyCode) -> bool {
        self.keys.down.contains(&key)
    }

    pub fn key_just_pressed(&self, key: KeyCode) -> bool {
        self.keys.pressed.contains(&key)
    }

    pub fn key_just_released(&self, key: KeyCode) -> bool {
        self.keys.released.contains(&key)
    }

    pub fn mouse_down(&self, button: MouseButton) -> bool {
        self.mouse.down.contains(&button)
    }

    pub fn mouse_just_pressed(&self, button: MouseButton) -> bool {
        self.mouse.pressed.contains(&button)
    }

    pub fn mouse_just_released(&self, button: MouseButton) -> bool {
        self.mouse.released.contains(&button)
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

    /// Presses and scrolling that are `consumed` by the user interface are left
    /// out. Releases are not, since their press may have come from before that.
    pub(crate) fn window_event(&mut self, event: &WindowEvent, consumed: bool) {
        let ignored = |state| consumed && state == ElementState::Pressed;
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(key) = event.physical_key
                    && !ignored(event.state)
                {
                    self.keys.set(key, event.state);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if !ignored(*state) {
                    self.mouse.set(*button, *state);
                }
            }
            WindowEvent::MouseWheel { delta, .. } if !consumed => {
                self.scroll += match delta {
                    MouseScrollDelta::LineDelta(_, y) => *y,
                    // Touchpads report pixels; treat 20 of them as a line.
                    MouseScrollDelta::PixelDelta(pixels) => pixels.y as f32 / 20.0,
                };
            }
            // Releases that happen while unfocused are never reported, which
            // would otherwise leave keys stuck down.
            WindowEvent::Focused(false) => {
                self.keys.release_all();
                self.mouse.release_all();
            }
            _ => {}
        }
    }

    pub(crate) fn add_mouse_motion(&mut self, delta: Vec2) {
        self.mouse_motion += delta;
    }

    pub(crate) fn end_frame(&mut self) {
        self.keys.end_frame();
        self.mouse.end_frame();
        self.mouse_motion = Vec2::ZERO;
        self.scroll = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use winit::event::{DeviceId, TouchPhase};

    use super::*;

    #[test]
    fn key_repeat_is_not_a_new_press() {
        let mut keys = Buttons::default();
        keys.set(KeyCode::KeyW, ElementState::Pressed);
        assert!(keys.pressed.contains(&KeyCode::KeyW));
        keys.end_frame();
        keys.set(KeyCode::KeyW, ElementState::Pressed);
        assert!(keys.down.contains(&KeyCode::KeyW));
        assert!(!keys.pressed.contains(&KeyCode::KeyW));
    }

    #[test]
    fn tap_within_one_frame_is_seen() {
        let mut keys = Buttons::default();
        keys.set(KeyCode::Space, ElementState::Pressed);
        keys.set(KeyCode::Space, ElementState::Released);
        assert!(keys.pressed.contains(&KeyCode::Space));
        assert!(keys.released.contains(&KeyCode::Space));
        assert!(!keys.down.contains(&KeyCode::Space));
    }

    #[test]
    fn losing_focus_releases_held_keys() {
        let mut input = Input::default();
        input.keys.set(KeyCode::KeyW, ElementState::Pressed);
        input.end_frame();
        input.window_event(&WindowEvent::Focused(false), false);
        assert!(!input.key_down(KeyCode::KeyW));
        assert!(input.key_just_released(KeyCode::KeyW));
    }

    #[test]
    fn consumed_presses_are_ignored_but_releases_are_not() {
        let mut input = Input::default();
        let click = |state| WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button: MouseButton::Left,
        };
        input.window_event(&click(ElementState::Pressed), true);
        input.window_event(&click(ElementState::Released), false);
        assert!(!input.mouse_just_pressed(MouseButton::Left));
        assert!(!input.mouse_just_released(MouseButton::Left));

        // Pressed in the game, then released above a window.
        input.window_event(&click(ElementState::Pressed), false);
        assert!(input.mouse_down(MouseButton::Left));
        input.window_event(&click(ElementState::Released), true);
        assert!(!input.mouse_down(MouseButton::Left));
        assert!(input.mouse_just_released(MouseButton::Left));

        let scroll = WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta: MouseScrollDelta::LineDelta(0.0, 1.0),
            phase: TouchPhase::Moved,
        };
        input.window_event(&scroll, true);
        assert_eq!(input.scroll(), 0.0);
        input.window_event(&scroll, false);
        assert_eq!(input.scroll(), 1.0);
    }
}
