//! Lets players choose which keys and buttons do what.
//!
//! A game lists what players can do, usually in an enum, and which keys and buttons do
//! that at first. It then asks for actions instead of keys:
//!
//! ```
//! use l2_engine::{Binding, GamepadButton, Input, KeyCode, controls::{Action, Controls}};
//!
//! #[derive(Clone, Copy, PartialEq)]
//! enum Move {
//!     Jump,
//!     Duck,
//! }
//!
//! impl Action for Move {
//!     const ALL: &'static [Self] = &[Self::Jump, Self::Duck];
//!
//!     fn name(self) -> &'static str {
//!         match self {
//!             Self::Jump => "jump",
//!             Self::Duck => "duck",
//!         }
//!     }
//!
//!     fn defaults(self) -> Vec<Binding> {
//!         let (key, button) = match self {
//!             Self::Jump => (KeyCode::Space, GamepadButton::South),
//!             Self::Duck => (KeyCode::KeyC, GamepadButton::East),
//!         };
//!         vec![Binding::Key(key), Binding::Gamepad(button)]
//!     }
//! }
//!
//! let controls = Controls::<Move>::default();
//! let input = Input::default(); // Usually `engine.input`.
//! assert!(!controls.just_pressed(&input, Move::Jump));
//! ```
//!
//! To change a binding, call [`Input::listen`], wait until
//! [`Input::take_heard`] returns what was pressed, and pass that to [`Controls::bind`].
//! `Controls` can be part of what is written to a file with
//! [`settings::save`](crate::settings::save).

use std::{collections::BTreeMap, fmt, marker::PhantomData};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Binding, Input, InputDevice};

/// What players can do by pressing something.
pub trait Action: Copy + PartialEq + 'static {
    /// All of them.
    const ALL: &'static [Self];

    /// Stands for the action in files, so it must be unique and should never change.
    fn name(self) -> &'static str;

    /// The keys and buttons that do this until players choose others.
    fn defaults(self) -> Vec<Binding>;
}

/// The keys and buttons for each [`Action`]. There can be several for the same one.
#[derive(Clone)]
pub struct Controls<A> {
    /// In the order of `A::ALL`.
    bindings: Vec<Vec<Binding>>,
    actions: PhantomData<A>,
}

impl<A: Action> Default for Controls<A> {
    fn default() -> Self {
        Self {
            bindings: A::ALL.iter().map(|action| action.defaults()).collect(),
            actions: PhantomData,
        }
    }
}

impl<A> PartialEq for Controls<A> {
    fn eq(&self, other: &Self) -> bool {
        self.bindings == other.bindings
    }
}

impl<A: Action> fmt::Debug for Controls<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = A::ALL.iter().map(|action| action.name());
        f.debug_map().entries(names.zip(&self.bindings)).finish()
    }
}

impl<A: Action> Controls<A> {
    /// # Panics
    ///
    /// If the action is missing in [`Action::ALL`].
    fn index(action: A) -> usize {
        let index = A::ALL.iter().position(|other| *other == action);
        index.unwrap_or_else(|| panic!("`{}` is missing in `Action::ALL`", action.name()))
    }

    pub fn bindings(&self, action: A) -> &[Binding] {
        &self.bindings[Self::index(action)]
    }

    pub fn down(&self, input: &Input, action: A) -> bool {
        self.bindings(action).iter().any(|b| input.down(*b))
    }

    /// Whether this action began in this frame. Like everything about single frames, this is
    /// for [`Game::update`](crate::Game::update).
    pub fn just_pressed(&self, input: &Input, action: A) -> bool {
        self.bindings(action).iter().any(|b| input.just_pressed(*b))
    }

    pub fn just_released(&self, input: &Input, action: A) -> bool {
        let released = |b: &Binding| input.just_released(*b);
        self.bindings(action).iter().any(released) && !self.down(input, action)
    }

    /// From 0 to 1. Only sticks and triggers have values in between.
    pub fn strength(&self, input: &Input, action: A) -> f32 {
        let strengths = self.bindings(action).iter().map(|b| input.strength(*b));
        strengths.fold(0.0, f32::max)
    }

    /// From -1 to 1, depending on which of two opposite actions is stronger.
    pub fn axis(&self, input: &Input, negative: A, positive: A) -> f32 {
        self.strength(input, positive) - self.strength(input, negative)
    }

    /// Makes `binding` the only one of its [device](Binding::device) for this action. Other
    /// actions lose it.
    pub fn bind(&mut self, action: A, binding: Binding) {
        for bindings in &mut self.bindings {
            bindings.retain(|other| *other != binding);
        }
        let bindings = &mut self.bindings[Self::index(action)];
        bindings.retain(|other| other.device() != binding.device());
        bindings.push(binding);
    }

    /// Goes back to the defaults for one device.
    pub fn reset(&mut self, device: InputDevice) {
        for (bindings, action) in self.bindings.iter_mut().zip(A::ALL) {
            bindings.retain(|binding| binding.device() != device);
            let defaults = action.defaults().into_iter();
            bindings.extend(defaults.filter(|binding| binding.device() == device));
        }
    }
}

impl<A: Action> Serialize for Controls<A> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let names = A::ALL.iter().map(|action| action.name());
        serializer.collect_map(names.zip(&self.bindings))
    }
}

/// Unknown keys and actions are left out, so that files from other versions of the game still
/// work. Actions that are missing have their defaults, except for what is in use already.
impl<'de, A: Action> Deserialize<'de> for Controls<A> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut saved = BTreeMap::<String, Vec<String>>::deserialize(deserializer)?;
        let read = A::ALL.iter().map(|action| {
            let texts = saved.remove(action.name())?;
            let parsed = texts.iter().filter_map(|text| {
                let result = text.parse::<Binding>();
                let result = result.inspect_err(|error| log::warn!("{}: {error}", action.name()));
                result.ok()
            });
            Some(parsed.collect::<Vec<_>>())
        });
        let read: Vec<_> = read.collect();
        let used: Vec<_> = read.iter().flatten().flatten().copied().collect();
        let bindings = read.into_iter().zip(A::ALL).map(|(bindings, action)| {
            bindings.unwrap_or_else(|| {
                let mut defaults = action.defaults();
                defaults.retain(|binding| !used.contains(binding));
                defaults
            })
        });
        Ok(Self {
            bindings: bindings.collect(),
            actions: PhantomData,
        })
    }
}

#[cfg(test)]
mod tests {
    use winit::{event::ElementState::*, keyboard::KeyCode};

    use super::*;
    use crate::{Direction, GamepadButton, Stick, gamepad::GamepadEvent};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Test {
        Left,
        Right,
        Jump,
    }

    const SPACE: Binding = Binding::Key(KeyCode::Space);
    const ENTER: Binding = Binding::Key(KeyCode::Enter);
    const SOUTH: Binding = Binding::Gamepad(GamepadButton::South);

    impl Action for Test {
        const ALL: &'static [Self] = &[Self::Left, Self::Right, Self::Jump];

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
                Self::Jump => vec![SPACE, ENTER, SOUTH],
            }
        }
    }

    #[test]
    fn any_binding_does_the_action() {
        let controls = Controls::<Test>::default();
        let mut input = Input::default();
        input.set(ENTER, Pressed, false);
        assert!(controls.just_pressed(&input, Test::Jump));
        input.end_frame();
        input.set(SPACE, Pressed, false);
        input.set(ENTER, Released, false);
        // The other one is still held.
        assert!(controls.down(&input, Test::Jump));
        assert!(!controls.just_released(&input, Test::Jump));
        input.set(SPACE, Released, false);
        assert!(controls.just_released(&input, Test::Jump));
    }

    #[test]
    fn sticks_give_values_in_between_and_keys_do_not() {
        let controls = Controls::<Test>::default();
        let mut input = Input::default();
        let push = |value| GamepadEvent::Stick {
            stick: Stick::Left,
            vertical: false,
            value,
        };
        input.gamepad_event(0, push(-0.5), |_, _| false);
        let axis = controls.axis(&input, Test::Left, Test::Right);
        assert!(axis < -0.3 && axis > -0.6, "{axis}");
        input.set(Binding::Key(KeyCode::KeyA), Pressed, false);
        assert_eq!(controls.axis(&input, Test::Left, Test::Right), -1.0);
    }

    #[test]
    fn a_new_binding_replaces_those_of_its_device_and_is_taken_from_others() {
        let mut controls = Controls::<Test>::default();
        let a = Binding::Key(KeyCode::KeyA);
        controls.bind(Test::Jump, a);
        assert_eq!(controls.bindings(Test::Jump), [SOUTH, a]);
        assert_eq!(controls.bindings(Test::Left).len(), 1);
        controls.bind(Test::Jump, a);
        assert_eq!(controls.bindings(Test::Jump), [SOUTH, a]);
        controls.reset(InputDevice::Gamepad);
        assert!(controls.bindings(Test::Jump).contains(&a));
        controls.reset(InputDevice::KeyboardAndMouse);
        assert!(!controls.bindings(Test::Jump).contains(&a));
        assert!(controls.bindings(Test::Left).contains(&a));
    }

    #[test]
    fn files_from_other_versions_still_work() {
        let mut controls = Controls::<Test>::default();
        controls.bind(Test::Left, Binding::WheelUp);
        let text = ron::to_string(&controls).unwrap();
        assert!(ron::from_str::<Controls<Test>>(&text).unwrap() == controls);

        let text = r#"{"left": ["Space", "NoSuchKey"], "fly": ["KeyF"], "right": []}"#;
        let controls: Controls<Test> = ron::from_str(text).unwrap();
        assert_eq!(controls.bindings(Test::Left), [SPACE]);
        assert_eq!(controls.bindings(Test::Right), []);
        // This is new, and one of its defaults is in use.
        assert_eq!(controls.bindings(Test::Jump), [ENTER, SOUTH]);
    }
}
