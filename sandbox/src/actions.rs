//! What the player can do, and with which keys and buttons at first.

use l2_engine::{
    Binding, Direction, GamepadButton as Pad, KeyCode, MouseButton, Stick, controls::Action,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlayerAction {
    Forward,
    Back,
    Left,
    Right,
    Run,
    Jump,
    Crouch,
    Fire,
    Aim,
    Reload,
    Shove,
    Blast,
    Water,
    ThrowCrate,
    ThrowBall,
    Fly,
    /// The mouse does this as well, but it is not a key.
    LookUp,
    LookDown,
    LookLeft,
    LookRight,
}

impl Action for PlayerAction {
    const ALL: &'static [Self] = &[
        Self::Forward,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Run,
        Self::Jump,
        Self::Crouch,
        Self::Fire,
        Self::Aim,
        Self::Reload,
        Self::Shove,
        Self::Blast,
        Self::Water,
        Self::ThrowCrate,
        Self::ThrowBall,
        Self::Fly,
        Self::LookUp,
        Self::LookDown,
        Self::LookLeft,
        Self::LookRight,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Back => "back",
            Self::Left => "left",
            Self::Right => "right",
            Self::Run => "run",
            Self::Jump => "jump",
            Self::Crouch => "crouch",
            Self::Fire => "fire",
            Self::Aim => "aim",
            Self::Reload => "reload",
            Self::Shove => "shove",
            Self::Blast => "blast",
            Self::Water => "water",
            Self::ThrowCrate => "throw crate",
            Self::ThrowBall => "throw ball",
            Self::Fly => "fly",
            Self::LookUp => "look up",
            Self::LookDown => "look down",
            Self::LookLeft => "look left",
            Self::LookRight => "look right",
        }
    }

    fn defaults(self) -> Vec<Binding> {
        let key = Binding::Key;
        let pad = Binding::Gamepad;
        let walk = |direction| Binding::Stick(Stick::Left, direction);
        let look = |direction| Binding::Stick(Stick::Right, direction);
        match self {
            Self::Forward => vec![key(KeyCode::KeyW), walk(Direction::Up)],
            Self::Back => vec![key(KeyCode::KeyS), walk(Direction::Down)],
            Self::Left => vec![key(KeyCode::KeyA), walk(Direction::Left)],
            Self::Right => vec![key(KeyCode::KeyD), walk(Direction::Right)],
            Self::Run => vec![key(KeyCode::ShiftLeft), pad(Pad::LeftStick)],
            Self::Jump => vec![key(KeyCode::Space), pad(Pad::South)],
            Self::Crouch => vec![
                key(KeyCode::KeyC),
                key(KeyCode::ControlLeft),
                pad(Pad::East),
            ],
            Self::Fire => vec![Binding::Mouse(MouseButton::Left), pad(Pad::RightTrigger)],
            Self::Aim => vec![Binding::Mouse(MouseButton::Right), pad(Pad::LeftTrigger)],
            Self::Reload => vec![key(KeyCode::KeyR), pad(Pad::West)],
            Self::Shove => vec![key(KeyCode::KeyE), pad(Pad::North)],
            Self::Blast => vec![key(KeyCode::KeyG), pad(Pad::RightShoulder)],
            Self::Water => vec![key(KeyCode::KeyH), pad(Pad::Up)],
            Self::ThrowCrate => vec![key(KeyCode::KeyT), pad(Pad::Down)],
            Self::ThrowBall => vec![key(KeyCode::KeyF), pad(Pad::LeftShoulder)],
            Self::Fly => vec![key(KeyCode::KeyV), pad(Pad::Select)],
            Self::LookUp => vec![look(Direction::Up)],
            Self::LookDown => vec![look(Direction::Down)],
            Self::LookLeft => vec![look(Direction::Left)],
            Self::LookRight => vec![look(Direction::Right)],
        }
    }
}

impl PlayerAction {
    /// Whether only a gamepad needs buttons for it.
    pub fn is_look(self) -> bool {
        matches!(
            self,
            Self::LookUp | Self::LookDown | Self::LookLeft | Self::LookRight
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn nothing_does_two_things_at_once() {
        let bindings = || PlayerAction::ALL.iter().flat_map(|a| a.defaults());
        assert_eq!(bindings().collect::<HashSet<_>>().len(), bindings().count());
        let names = PlayerAction::ALL.iter().map(|action| action.name());
        assert_eq!(names.collect::<HashSet<_>>().len(), PlayerAction::ALL.len());
    }
}
