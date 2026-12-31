//! Passes window events on to the game's user interface.

use glam::Vec2;
use l2_ui::{Interface, Navigation};
use winit::{
    event::{ElementState, MouseButton, WindowEvent},
    keyboard::{KeyCode, PhysicalKey},
};

use crate::{Binding, Direction, GamepadButton, Stick};

/// Returns whether the event was meant for the interface, not for the game.
///
/// The pointer is not `free` while the cursor is captured. Presses that something
/// else has `consumed` already are ignored.
pub(crate) fn window_event(
    interface: &mut Interface,
    event: &WindowEvent,
    shift: bool,
    free: bool,
    consumed: bool,
) -> bool {
    use ElementState::{Pressed, Released};
    match event {
        WindowEvent::CursorMoved { position, .. } if free => {
            interface.pointer_moved(Vec2::new(position.x as f32, position.y as f32));
        }
        WindowEvent::CursorLeft { .. } => interface.pointer_left(),
        WindowEvent::Focused(false) => {
            // The release will not be reported. Without a pointer, it is no click.
            interface.pointer_left();
            interface.pointer_released();
        }
        WindowEvent::MouseInput {
            state: Released,
            button: MouseButton::Left,
            ..
        } => interface.pointer_released(),
        _ if consumed => {}
        WindowEvent::MouseInput {
            state: Pressed,
            button,
            ..
        } if free => {
            let wanted = interface.wants_pointer();
            if wanted && *button == MouseButton::Left {
                interface.pointer_pressed();
            }
            return wanted;
        }
        WindowEvent::MouseWheel { .. } if free => return interface.wants_pointer(),
        WindowEvent::KeyboardInput { event, .. } if event.state == Pressed => {
            if let PhysicalKey::Code(key) = event.physical_key
                && let Some(navigation) = navigation(key, shift)
            {
                // Holding a key moves on, but does not click again and again.
                let ignored = event.repeat && navigation == Navigation::Confirm;
                return ignored || interface.navigate(navigation);
            }
        }
        _ => {}
    }
    false
}

/// Moves through a menu with a gamepad.
#[derive(Default)]
pub(crate) struct GamepadNavigation {
    /// What is held down, and the seconds until it moves on.
    held: Option<(Binding, Navigation, f32)>,
}

impl GamepadNavigation {
    /// Returns whether a button was meant for the interface, not for the game.
    pub fn button(
        &mut self,
        interface: &mut Interface,
        binding: Binding,
        state: ElementState,
    ) -> bool {
        /// In seconds.
        const PAUSE: f32 = 0.4;
        let direction = match binding {
            Binding::Gamepad(GamepadButton::South) => Navigation::Confirm,
            Binding::Gamepad(GamepadButton::Up) | Binding::Stick(Stick::Left, Direction::Up) => {
                Navigation::Up
            }
            Binding::Gamepad(GamepadButton::Down)
            | Binding::Stick(Stick::Left, Direction::Down) => Navigation::Down,
            Binding::Gamepad(GamepadButton::Left)
            | Binding::Stick(Stick::Left, Direction::Left) => Navigation::Left,
            Binding::Gamepad(GamepadButton::Right)
            | Binding::Stick(Stick::Left, Direction::Right) => Navigation::Right,
            _ => return false,
        };
        if state == ElementState::Released {
            self.held.take_if(|(held, ..)| *held == binding);
            return false;
        }
        let used = interface.navigate(direction);
        if used && direction != Navigation::Confirm {
            self.held = Some((binding, direction, PAUSE));
        }
        used
    }

    /// Moves on if a direction is held for long enough.
    pub fn update(&mut self, interface: &mut Interface, dt: f32) {
        const INTERVAL: f32 = 0.11;
        if let Some((_, direction, remaining)) = &mut self.held {
            *remaining -= dt;
            if *remaining <= 0.0 {
                *remaining = INTERVAL;
                if !interface.navigate(*direction) {
                    self.held = None;
                }
            }
        }
    }

    pub fn stop(&mut self) {
        self.held = None;
    }
}

fn navigation(key: KeyCode, shift: bool) -> Option<Navigation> {
    Some(match key {
        KeyCode::ArrowUp => Navigation::Up,
        KeyCode::ArrowDown => Navigation::Down,
        KeyCode::ArrowLeft => Navigation::Left,
        KeyCode::ArrowRight => Navigation::Right,
        KeyCode::Tab if shift => Navigation::Previous,
        KeyCode::Tab => Navigation::Next,
        KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => Navigation::Confirm,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use l2_render::{GpuContext, Renderer, wgpu};
    use l2_ui::Ui;
    use winit::{dpi::PhysicalPosition, event::DeviceId};

    use super::*;

    struct Harness {
        interface: Interface,
        renderer: Renderer,
    }

    impl Harness {
        fn new() -> Self {
            let gpu = GpuContext::headless().expect("these tests need a graphics adapter");
            let mut harness = Self {
                interface: Interface::new(),
                renderer: Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb),
            };
            harness.button();
            harness
        }

        /// Shows a button at the top left and returns whether it was clicked.
        fn button(&mut self) -> bool {
            let mut ui: Ui = self.interface.start(Vec2::splat(200.0), 1.0);
            let clicked = ui.button("Button");
            self.interface.finish(ui, &mut self.renderer);
            clicked
        }
    }

    fn moved(x: f64, y: f64) -> WindowEvent {
        WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        }
    }

    fn mouse(button: MouseButton, state: ElementState) -> WindowEvent {
        WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button,
        }
    }

    use ElementState::{Pressed, Released};
    use MouseButton::{Left, Right};

    #[test]
    fn clicks_go_to_the_interface_only_if_it_is_there() {
        let mut harness = Harness::new();
        let mut send = |event| window_event(&mut harness.interface, &event, false, true, false);
        assert!(!send(moved(150.0, 150.0)));
        assert!(!send(mouse(Left, Pressed)));
        assert!(!send(mouse(Left, Released)));
        send(moved(10.0, 10.0));
        assert!(send(mouse(Right, Pressed)));
        assert!(send(mouse(Left, Pressed)));
        send(mouse(Left, Released));
        assert!(harness.button());
        assert!(!harness.button());
    }

    #[test]
    fn a_captured_cursor_or_a_debug_window_keeps_clicks_away() {
        for (free, consumed) in [(false, false), (true, true)] {
            let mut harness = Harness::new();
            window_event(
                &mut harness.interface,
                &moved(10.0, 10.0),
                false,
                true,
                false,
            );
            for state in [Pressed, Released] {
                let event = mouse(Left, state);
                assert!(!window_event(
                    &mut harness.interface,
                    &event,
                    false,
                    free,
                    consumed
                ));
            }
            assert!(!harness.button());
        }
    }

    #[test]
    fn leaving_the_window_while_pressing_is_no_click() {
        let mut harness = Harness::new();
        for event in [
            moved(10.0, 10.0),
            mouse(Left, Pressed),
            WindowEvent::Focused(false),
        ] {
            window_event(&mut harness.interface, &event, false, true, false);
        }
        assert!(!harness.button());
        assert!(!harness.interface.wants_pointer());
    }

    /// Shows three buttons in a menu, and returns the number of the one that was clicked.
    fn menu(harness: &mut Harness) -> Option<usize> {
        let mut ui = harness.interface.start(Vec2::splat(200.0), 1.0);
        let mut clicked = None;
        ui.modal(l2_ui::Style::default(), |ui| {
            for i in 0..3 {
                if ui.button_with_key(i, "Button") {
                    clicked = Some(i);
                }
            }
        });
        harness.interface.finish(ui, &mut harness.renderer);
        clicked
    }

    #[test]
    fn a_gamepad_moves_through_menus_and_nowhere_else() {
        let mut harness = Harness::new();
        let mut pad = GamepadNavigation::default();
        let down = Binding::Stick(Stick::Left, Direction::Down);
        let south = Binding::Gamepad(GamepadButton::South);
        assert!(!pad.button(&mut harness.interface, south, Pressed));
        harness.interface.select_any();
        assert!(!harness.button());

        menu(&mut harness);
        harness.interface.select_any();
        harness.interface.select_any();
        assert!(pad.button(&mut harness.interface, south, Pressed));
        assert_eq!(menu(&mut harness), Some(0));
        assert!(pad.button(&mut harness.interface, down, Pressed));
        // Holding it moves on after a while.
        for _ in 0..30 {
            pad.update(&mut harness.interface, 1.0 / 60.0);
        }
        assert!(!pad.button(&mut harness.interface, down, Released));
        for _ in 0..60 {
            pad.update(&mut harness.interface, 1.0 / 60.0);
        }
        pad.button(&mut harness.interface, south, Pressed);
        assert_eq!(menu(&mut harness), Some(2));
        let start = Binding::Gamepad(GamepadButton::Start);
        assert!(!pad.button(&mut harness.interface, start, Pressed));
    }
}
