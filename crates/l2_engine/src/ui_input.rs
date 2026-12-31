//! Passes window events on to the game's user interface.

use glam::Vec2;
use l2_ui::{Edit, Interface, Motion, Navigation};
use winit::{
    event::{ElementState, Ime, MouseButton, WindowEvent},
    keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey},
};

use crate::{Binding, Direction, GamepadButton, Stick};

/// What has to be remembered about the keyboard from one event to the next.
#[derive(Default)]
pub(crate) struct Keyboard {
    modifiers: ModifiersState,
    /// The latest key that was pressed while the player was writing.
    writing: Option<PhysicalKey>,
    /// An input method shows text that is not finished, and uses the keys itself.
    composing: bool,
}

/// Returns whether the event was meant for the interface, not for the game.
///
/// The pointer is not `free` while the cursor is captured. Presses that something
/// else has `consumed` already are ignored. `clipboard` returns the text in it.
pub(crate) fn window_event(
    interface: &mut Interface,
    event: &WindowEvent,
    keyboard: &mut Keyboard,
    free: bool,
    consumed: bool,
    clipboard: impl FnOnce() -> Option<String>,
) -> bool {
    use ElementState::{Pressed, Released};
    match event {
        WindowEvent::CursorMoved { position, .. } if free => {
            interface.pointer_moved(Vec2::new(position.x as f32, position.y as f32));
        }
        WindowEvent::CursorLeft { .. } => interface.pointer_left(),
        WindowEvent::ModifiersChanged(modifiers) => keyboard.modifiers = modifiers.state(),
        WindowEvent::Focused(false) => {
            // The release will not be reported. Without a pointer, it is no click.
            interface.pointer_left();
            interface.pointer_released();
            keyboard.modifiers = ModifiersState::empty();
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
            } else if !wanted {
                interface.stop_editing();
            }
            return wanted;
        }
        WindowEvent::MouseWheel { .. } if free => return interface.wants_pointer(),
        // The others are keys that were already held when the window got the focus.
        WindowEvent::KeyboardInput {
            event,
            is_synthetic: false,
            ..
        } if event.state == Pressed => {
            let press = Press {
                place: event.physical_key,
                key: &event.logical_key,
                text: event.text.as_deref(),
                repeated: event.repeat,
            };
            return keyboard.press(interface, press, clipboard);
        }
        WindowEvent::Ime(event) if interface.is_editing() => {
            keyboard.composing = matches!(event, Ime::Preedit(text, _) if !text.is_empty());
            match event {
                Ime::Enabled => {}
                Ime::Preedit(text, marked) => interface.edit(Edit::Compose(text.clone(), *marked)),
                Ime::Commit(text) => interface.edit(Edit::Insert(text.clone())),
                Ime::Disabled => interface.edit(Edit::Compose(String::new(), None)),
            }
            return true;
        }
        _ => {}
    }
    false
}

/// A key that went down. Events of winit cannot be made in tests.
struct Press<'a> {
    place: PhysicalKey,
    /// Depends on the layout of the keyboard.
    key: &'a Key,
    text: Option<&'a str>,
    /// The key has been held for a while.
    repeated: bool,
}

impl Keyboard {
    /// Returns whether the key was meant for the interface.
    fn press(
        &mut self,
        interface: &mut Interface,
        press: Press,
        clipboard: impl FnOnce() -> Option<String>,
    ) -> bool {
        let navigation = match press.place {
            PhysicalKey::Code(key) => navigation(key, self.modifiers.shift_key()),
            PhysicalKey::Unidentified(_) => None,
        };
        if !interface.is_editing() {
            self.composing = false;
            self.writing = None;
            // Holding a key moves on, but does not click again and again.
            let ignored = press.repeated && navigation == Some(Navigation::Confirm);
            return navigation.is_some_and(|n| ignored || interface.navigate(n));
        }
        // Games use these for what has nothing to do with writing.
        if is_function_key(press.key) {
            return false;
        }
        if !press.repeated {
            self.writing = Some(press.place);
        }
        // The key that has opened the text field may still be held.
        if self.composing || self.writing != Some(press.place) {
            return true;
        }
        match writing(&press, self.modifiers) {
            Some(Writing::Edit(Edit::Submit | Edit::Cancel)) if press.repeated => {}
            Some(Writing::Edit(edit)) => interface.edit(edit),
            Some(Writing::Paste) => {
                if let Some(text) = clipboard() {
                    interface.edit(Edit::Insert(text));
                }
            }
            None => {
                let leaves = matches!(
                    navigation,
                    Some(
                        Navigation::Up | Navigation::Down | Navigation::Next | Navigation::Previous
                    )
                );
                if let Some(navigation) = navigation.filter(|_| leaves) {
                    interface.navigate(navigation);
                }
            }
        }
        true
    }
}

/// What a key does in a text field.
#[derive(Debug, PartialEq)]
enum Writing {
    Edit(Edit),
    Paste,
}

fn writing(press: &Press, modifiers: ModifiersState) -> Option<Writing> {
    const MAC: bool = cfg!(target_os = "macos");
    // With both of them, some keyboards on Windows write special characters.
    let command = match MAC {
        true => modifiers.super_key(),
        false => modifiers.control_key() && !modifiers.alt_key(),
    };
    let by_word = if MAC { modifiers.alt_key() } else { command };
    let shift = modifiers.shift_key();
    let edit = match press.key {
        Key::Named(named) => {
            let (left, right) = match by_word {
                true => (Motion::WordLeft, Motion::WordRight),
                false if command => (Motion::Start, Motion::End),
                false => (Motion::Left, Motion::Right),
            };
            match named {
                NamedKey::ArrowLeft => Some(Edit::Move(left, shift)),
                NamedKey::ArrowRight => Some(Edit::Move(right, shift)),
                NamedKey::Home => Some(Edit::Move(Motion::Start, shift)),
                NamedKey::End => Some(Edit::Move(Motion::End, shift)),
                NamedKey::Backspace => Some(Edit::Delete(left)),
                NamedKey::Delete if shift => Some(Edit::Cut),
                NamedKey::Delete => Some(Edit::Delete(right)),
                NamedKey::Insert if shift => return Some(Writing::Paste),
                NamedKey::Insert if command => Some(Edit::Copy),
                NamedKey::Enter => Some(Edit::Submit),
                NamedKey::Escape => Some(Edit::Cancel),
                _ => None,
            }
        }
        _ => None,
    };
    if let Some(edit) = edit {
        return Some(Writing::Edit(edit));
    }
    if command {
        return Some(match shortcut(press)? {
            'a' => Writing::Edit(Edit::SelectAll),
            'c' => Writing::Edit(Edit::Copy),
            'x' => Writing::Edit(Edit::Cut),
            'v' => Writing::Paste,
            _ => return None,
        });
    }
    if modifiers.super_key() {
        return None;
    }
    // Other keys have control characters as their text.
    let text = press.text.filter(|t| !t.chars().any(char::is_control))?;
    Some(Writing::Edit(Edit::Insert(text.to_owned())))
}

/// The letter of a shortcut. Keyboards without Latin letters are used as if they had them.
fn shortcut(press: &Press) -> Option<char> {
    if let Key::Character(text) = press.key
        && let Some(letter) = text.chars().next().filter(char::is_ascii)
    {
        return Some(letter.to_ascii_lowercase());
    }
    match press.place {
        PhysicalKey::Code(KeyCode::KeyA) => Some('a'),
        PhysicalKey::Code(KeyCode::KeyC) => Some('c'),
        PhysicalKey::Code(KeyCode::KeyX) => Some('x'),
        PhysicalKey::Code(KeyCode::KeyV) => Some('v'),
        _ => None,
    }
}

fn is_function_key(key: &Key) -> bool {
    use NamedKey::*;
    matches!(
        key,
        Key::Named(F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12)
    )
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

    fn send(interface: &mut Interface, event: WindowEvent, free: bool, consumed: bool) -> bool {
        let keyboard = &mut Keyboard::default();
        window_event(interface, &event, keyboard, free, consumed, || None)
    }

    use ElementState::{Pressed, Released};
    use MouseButton::{Left, Right};

    #[test]
    fn clicks_go_to_the_interface_only_if_it_is_there() {
        let mut harness = Harness::new();
        let mut send = |event| send(&mut harness.interface, event, true, false);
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
            send(&mut harness.interface, moved(10.0, 10.0), true, false);
            for state in [Pressed, Released] {
                let event = mouse(Left, state);
                assert!(!send(&mut harness.interface, event, free, consumed));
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
            send(&mut harness.interface, event, true, false);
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

    /// Presses keys in a text field.
    struct Writer {
        harness: Harness,
        keyboard: Keyboard,
        text: String,
    }

    impl Writer {
        fn new() -> Self {
            let mut writer = Self {
                harness: Harness::new(),
                keyboard: Keyboard::default(),
                text: String::new(),
            };
            writer.frame(false);
            writer
        }

        fn frame(&mut self, edit: bool) -> l2_ui::FieldResponse {
            let interface = &mut self.harness.interface;
            let mut ui = interface.start(Vec2::splat(200.0), 1.0);
            let response = ui.text_field("field", &mut self.text);
            if edit {
                ui.edit(response.id);
            }
            interface.finish(ui, &mut self.harness.renderer);
            response
        }

        fn press(&mut self, place: KeyCode, key: Key, repeated: bool) -> bool {
            let text = match &key {
                Key::Character(text) => Some(text.to_string()),
                Key::Named(NamedKey::Enter) => Some("\r".into()),
                Key::Named(NamedKey::Space) => Some(" ".into()),
                _ => None,
            };
            let press = Press {
                place: PhysicalKey::Code(place),
                key: &key,
                text: text.as_deref(),
                repeated,
            };
            let clipboard = || Some("pasted".to_owned());
            self.keyboard
                .press(&mut self.harness.interface, press, clipboard)
        }

        fn letter(&mut self, place: KeyCode, letter: &str) -> bool {
            self.press(place, Key::Character(letter.into()), false)
        }

        fn named(&mut self, place: KeyCode, key: NamedKey) -> bool {
            self.press(place, Key::Named(key), false)
        }
    }

    #[test]
    fn while_writing_no_key_reaches_the_game_except_function_keys() {
        let mut writer = Writer::new();
        assert!(!writer.letter(KeyCode::KeyW, "w"));
        assert!(!writer.named(KeyCode::Space, NamedKey::Space));
        writer.frame(true);
        assert!(writer.letter(KeyCode::KeyW, "w"));
        assert!(writer.named(KeyCode::Space, NamedKey::Space));
        assert!(writer.letter(KeyCode::KeyA, "Ä"));
        assert!(writer.named(KeyCode::ShiftLeft, NamedKey::Shift));
        assert!(writer.named(KeyCode::Tab, NamedKey::Tab));
        assert!(!writer.named(KeyCode::F5, NamedKey::F5));
        writer.frame(false);
        assert_eq!(writer.text, "w Ä");

        assert!(writer.named(KeyCode::Enter, NamedKey::Enter));
        assert!(!writer.letter(KeyCode::KeyW, "w"));
        assert!(writer.frame(false).submitted);
        assert_eq!(writer.text, "w Ä");
    }

    #[test]
    fn the_key_that_opened_a_field_does_not_write_into_it() {
        let mut writer = Writer::new();
        writer.letter(KeyCode::KeyT, "t");
        writer.frame(true);
        let held = Key::Character("t".into());
        assert!(writer.press(KeyCode::KeyT, held.clone(), true));
        writer.press(KeyCode::Enter, Key::Named(NamedKey::Enter), true);
        assert!(!writer.frame(false).submitted);
        assert_eq!(writer.text, "");
        // From now on, it is like any other key.
        writer.letter(KeyCode::KeyT, "t");
        writer.press(KeyCode::KeyT, held, true);
        writer.frame(false);
        assert_eq!(writer.text, "tt");
    }

    #[test]
    fn shortcuts_follow_the_layout_of_the_keyboard() {
        let command = match cfg!(target_os = "macos") {
            true => ModifiersState::SUPER,
            false => ModifiersState::CONTROL,
        };
        let mut writer = Writer::new();
        writer.text = "old".into();
        writer.frame(true);
        writer.keyboard.modifiers = command;
        // A is where Q is on an English keyboard, and a Russian one has other letters.
        assert!(writer.letter(KeyCode::KeyQ, "a"));
        writer.letter(KeyCode::KeyV, "м");
        // Others do nothing, not even write.
        assert!(writer.letter(KeyCode::KeyS, "s"));
        writer.frame(false);
        assert_eq!(writer.text, "pasted");
        writer.letter(KeyCode::KeyA, "a");
        writer.letter(KeyCode::KeyX, "x");
        writer.frame(false);
        assert_eq!(writer.text, "");
        let copied = writer.harness.interface.take_copied();
        assert_eq!(copied.as_deref(), Some("pasted"));

        writer.keyboard.modifiers = ModifiersState::CONTROL | ModifiersState::ALT;
        writer.letter(KeyCode::KeyQ, "@");
        writer.frame(false);
        assert_eq!(writer.text, "@");
    }

    #[test]
    fn an_input_method_uses_the_keys_until_it_is_finished() {
        let mut writer = Writer::new();
        writer.frame(true);
        let ime = |writer: &mut Writer, event| {
            window_event(
                &mut writer.harness.interface,
                &WindowEvent::Ime(event),
                &mut writer.keyboard,
                true,
                false,
                || None,
            )
        };
        assert!(ime(&mut writer, Ime::Preedit("n".into(), Some((1, 1)))));
        assert!(writer.named(KeyCode::Enter, NamedKey::Enter));
        assert!(writer.letter(KeyCode::KeyA, "a"));
        ime(&mut writer, Ime::Preedit(String::new(), None));
        ime(&mut writer, Ime::Commit("な".into()));
        writer.letter(KeyCode::KeyB, "b");
        assert!(!writer.frame(false).submitted);
        assert_eq!(writer.text, "なb");
        writer.harness.interface.stop_editing();
        assert!(!ime(&mut writer, Ime::Commit("な".into())));
    }
}
