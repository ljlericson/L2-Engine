use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize, de::IntoDeserializer};
use winit::{event::MouseButton, keyboard::KeyCode};

/// The buttons that nearly all gamepads have, named after where they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GamepadButton {
    /// A on Xbox gamepads, and the cross on those for PlayStation.
    South,
    East,
    North,
    West,
    LeftShoulder,
    RightShoulder,
    /// Triggers also have a [strength](crate::Input::strength) between 0 and 1.
    LeftTrigger,
    RightTrigger,
    /// Pressing the stick itself.
    LeftStick,
    RightStick,
    Select,
    Start,
    /// Up on the directional pad.
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Stick {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// Anything that can be pressed, or moved in a direction.
///
/// As text, for example in files, this is the name of a [`KeyCode`] such as `KeyW`, or
/// something like `MouseLeft`, `Mouse6`, `WheelUp`, `PadSouth` and `PadLeftStickUp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Binding {
    Key(KeyCode),
    Mouse(MouseButton),
    /// Turning the mouse wheel away from the user. It is never held down.
    WheelUp,
    WheelDown,
    Gamepad(GamepadButton),
    /// Pushing a stick at least about halfway.
    Stick(Stick, Direction),
}

/// What someone plays with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputDevice {
    #[default]
    KeyboardAndMouse,
    Gamepad,
}

/// What is printed on the buttons of a gamepad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GamepadStyle {
    #[default]
    Xbox,
    PlayStation,
    Nintendo,
}

/// The text does not name a [`Binding`].
#[derive(Debug, thiserror::Error)]
#[error("there is no key or button called `{0}`")]
pub struct UnknownBinding(String);

impl Binding {
    pub fn device(self) -> InputDevice {
        match self {
            Self::Key(_) | Self::Mouse(_) | Self::WheelUp | Self::WheelDown => {
                InputDevice::KeyboardAndMouse
            }
            Self::Gamepad(_) | Self::Stick(..) => InputDevice::Gamepad,
        }
    }

    /// A short name to show to players. Keys are named after the US layout.
    pub fn label(self, style: GamepadStyle) -> String {
        match self {
            Self::Key(key) => key_label(key),
            Self::Mouse(button) => match button {
                MouseButton::Left => "Left click".into(),
                MouseButton::Right => "Right click".into(),
                MouseButton::Middle => "Middle click".into(),
                MouseButton::Back => "Mouse back".into(),
                MouseButton::Forward => "Mouse forward".into(),
                MouseButton::Other(number) => format!("Mouse {number}"),
            },
            Self::WheelUp => "Wheel up".into(),
            Self::WheelDown => "Wheel down".into(),
            Self::Gamepad(button) => button_label(button, style).into(),
            Self::Stick(stick, direction) => {
                format!(
                    "{stick:?} stick {}",
                    format!("{direction:?}").to_lowercase()
                )
            }
        }
    }
}

fn button_label(button: GamepadButton, style: GamepadStyle) -> &'static str {
    use GamepadButton as B;
    let names = match button {
        B::South => ["A", "Cross", "B"],
        B::East => ["B", "Circle", "A"],
        B::North => ["Y", "Triangle", "X"],
        B::West => ["X", "Square", "Y"],
        B::LeftShoulder => ["LB", "L1", "L"],
        B::RightShoulder => ["RB", "R1", "R"],
        B::LeftTrigger => ["LT", "L2", "ZL"],
        B::RightTrigger => ["RT", "R2", "ZR"],
        B::LeftStick => ["LS", "L3", "Left stick"],
        B::RightStick => ["RS", "R3", "Right stick"],
        B::Select => ["View", "Create", "Minus"],
        B::Start => ["Menu", "Options", "Plus"],
        B::Up => ["D-pad up"; 3],
        B::Down => ["D-pad down"; 3],
        B::Left => ["D-pad left"; 3],
        B::Right => ["D-pad right"; 3],
    };
    names[style as usize]
}

fn key_label(key: KeyCode) -> String {
    let short = match key {
        KeyCode::Escape => "Esc",
        KeyCode::ControlLeft => "Left Ctrl",
        KeyCode::ControlRight => "Right Ctrl",
        KeyCode::SuperLeft => "Left Super",
        KeyCode::SuperRight => "Right Super",
        KeyCode::Backquote => "`",
        KeyCode::Backslash => "\\",
        KeyCode::BracketLeft => "[",
        KeyCode::BracketRight => "]",
        KeyCode::Comma => ",",
        KeyCode::Equal => "=",
        KeyCode::Minus => "-",
        KeyCode::Period => ".",
        KeyCode::Quote => "'",
        KeyCode::Semicolon => ";",
        KeyCode::Slash => "/",
        KeyCode::IntlBackslash => "<",
        _ => "",
    };
    if !short.is_empty() {
        return short.into();
    }
    let name = format!("{key:?}");
    for prefix in ["Key", "Digit"] {
        if let Some(rest) = name.strip_prefix(prefix)
            && rest.len() == 1
        {
            return rest.into();
        }
    }
    for side in ["Left", "Right"] {
        if let Some(rest) = name.strip_suffix(side)
            && ["Shift", "Alt"].contains(&rest)
        {
            return format!("{side} {rest}");
        }
    }
    let name = name.strip_prefix("Arrow").unwrap_or(&name);
    // `PageUp` becomes `Page up`.
    let mut label = String::new();
    for (i, letter) in name.char_indices() {
        if i > 0 && letter.is_uppercase() {
            label.push(' ');
            label.extend(letter.to_lowercase());
        } else {
            label.push(letter);
        }
    }
    label
}

/// Reads the name of a variant without data.
fn parse<'de, T: Deserialize<'de>>(name: &'de str) -> Option<T> {
    let name: serde::de::value::StrDeserializer<serde::de::value::Error> = name.into_deserializer();
    T::deserialize(name).ok()
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(key) => write!(f, "{key:?}"),
            Self::Mouse(MouseButton::Other(number)) => write!(f, "Mouse{number}"),
            Self::Mouse(button) => write!(f, "Mouse{button:?}"),
            Self::WheelUp => write!(f, "WheelUp"),
            Self::WheelDown => write!(f, "WheelDown"),
            Self::Gamepad(button) => write!(f, "Pad{button:?}"),
            Self::Stick(stick, direction) => write!(f, "Pad{stick:?}Stick{direction:?}"),
        }
    }
}

impl FromStr for Binding {
    type Err = UnknownBinding;

    fn from_str(text: &str) -> Result<Self, UnknownBinding> {
        let stick = |rest: &str| {
            let (stick, direction) = rest.split_once("Stick")?;
            Some(Self::Stick(parse(stick)?, parse(direction)?))
        };
        let binding = if let Some(rest) = text.strip_prefix("Pad") {
            parse(rest).map(Self::Gamepad).or_else(|| stick(rest))
        } else if let Some(rest) = text.strip_prefix("Mouse") {
            let button = match rest {
                "Left" => Some(MouseButton::Left),
                "Right" => Some(MouseButton::Right),
                "Middle" => Some(MouseButton::Middle),
                "Back" => Some(MouseButton::Back),
                "Forward" => Some(MouseButton::Forward),
                number => number.parse().ok().map(MouseButton::Other),
            };
            button.map(Self::Mouse)
        } else {
            match text {
                "WheelUp" => Some(Self::WheelUp),
                "WheelDown" => Some(Self::WheelDown),
                key => parse(key).map(Self::Key),
            }
        };
        binding.ok_or_else(|| UnknownBinding(text.to_owned()))
    }
}

impl TryFrom<String> for Binding {
    type Error = UnknownBinding;

    fn try_from(text: String) -> Result<Self, UnknownBinding> {
        text.parse()
    }
}

impl From<Binding> for String {
    fn from(binding: Binding) -> Self {
        binding.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_are_written_and_read_as_text() {
        for (binding, text) in [
            (Binding::Key(KeyCode::KeyW), "KeyW"),
            (Binding::Key(KeyCode::ShiftLeft), "ShiftLeft"),
            (Binding::Mouse(MouseButton::Left), "MouseLeft"),
            (Binding::Mouse(MouseButton::Other(6)), "Mouse6"),
            (Binding::WheelDown, "WheelDown"),
            (Binding::Gamepad(GamepadButton::South), "PadSouth"),
            (Binding::Gamepad(GamepadButton::Left), "PadLeft"),
            (Binding::Gamepad(GamepadButton::LeftStick), "PadLeftStick"),
            (Binding::Stick(Stick::Left, Direction::Up), "PadLeftStickUp"),
        ] {
            assert_eq!(binding.to_string(), text);
            assert_eq!(text.parse::<Binding>().unwrap(), binding);
        }
        for wrong in ["", "Pad", "PadUpStickUp", "Mouse", "MouseBlue", "keyw", "W"] {
            assert!(wrong.parse::<Binding>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn labels_are_what_players_know() {
        let label = |text: &str, style| text.parse::<Binding>().unwrap().label(style);
        for (text, expected) in [
            ("KeyW", "W"),
            ("Digit1", "1"),
            ("ShiftLeft", "Left Shift"),
            ("ArrowUp", "Up"),
            ("PageDown", "Page down"),
            ("F11", "F11"),
            ("Space", "Space"),
            ("Slash", "/"),
            ("MouseRight", "Right click"),
            ("PadRightStickLeft", "Right stick left"),
            ("PadSouth", "A"),
        ] {
            assert_eq!(label(text, GamepadStyle::Xbox), expected);
        }
        assert_eq!(label("PadSouth", GamepadStyle::PlayStation), "Cross");
        assert_eq!(label("PadStart", GamepadStyle::Nintendo), "Plus");
    }
}
