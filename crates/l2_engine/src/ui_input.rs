//! Passes window events on to the game's user interface.

use glam::Vec2;
use l2_ui::{Interface, Navigation};
use winit::{
    event::{ElementState, MouseButton, WindowEvent},
    keyboard::{KeyCode, PhysicalKey},
};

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
}
