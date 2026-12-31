//! The page of the menu where players choose their keys and buttons.

use l2_engine::{
    Engine, GamepadStyle, InputDevice,
    controls::{Action, Controls},
    ui::{Align, Edges, Justify, Length, Style, TextStyle, Ui, srgb},
};

use crate::{
    Sandbox,
    actions::PlayerAction,
    game_ui::{MenuPage, menu_styles, muted, percent, setting, wide_button},
};

/// So many that the menu fits on a small screen, even if it is enlarged.
const COLUMNS: usize = 3;
const DEVICES: [(InputDevice, &str); 2] = [
    (InputDevice::KeyboardAndMouse, "Keyboard and mouse"),
    (InputDevice::Gamepad, "Gamepad"),
];

impl Sandbox {
    pub fn show_controls(&mut self, engine: &mut Engine, ui: &mut Ui) {
        let Some(MenuPage::Controls { device, changing }) = self.menu else {
            return;
        };
        let (mut device, mut changing) = (device, changing);
        if let Some(action) = changing {
            if let Some(binding) = engine.input.take_heard() {
                self.controls.bind(action, binding);
                changing = None;
                self.play_click(engine);
            } else if !engine.input.is_listening() {
                changing = None;
            }
        }
        let mut back = false;
        let mut clicked = false;
        let (shade, mut panel) = menu_styles(ui, 860.0);
        panel.max_width = Length::Fraction(0.95);
        panel.padding = Edges::symmetric(24.0, 18.0);
        let title = TextStyle {
            size: 28.0,
            weight: 600,
            ..ui.theme.text
        };
        ui.modal(shade, |ui| {
            ui.container(panel, |ui| {
                ui.container(Style::row(10.0), |ui| {
                    ui.text("Controls", title);
                    for (other, name) in DEVICES {
                        let name = match other == device {
                            true => format!("• {name}"),
                            false => name.to_owned(),
                        };
                        if ui.button_with_key(other, &name) {
                            device = other;
                            clicked = true;
                        }
                    }
                });
                let style = engine.gamepads.style();
                if let Some(action) = show_bindings(ui, &self.controls, device, style, changing) {
                    engine.input.listen(device);
                    changing = Some(action);
                    clicked = true;
                }
                ui.text(note(engine, device, changing), muted(ui));
                ui.container(Style::row(24.0), |ui| {
                    clicked |= self.view_settings(ui, engine, device);
                });
                ui.container(Style::row(8.0), |ui| {
                    if wide_button(ui, "Back", 2) {
                        back = true;
                        clicked = true;
                    }
                    if wide_button(ui, "Restore defaults", 2) {
                        self.controls.reset(device);
                        clicked = true;
                    }
                });
            });
        });
        self.menu = Some(match back {
            true => MenuPage::Main,
            false => MenuPage::Controls { device, changing },
        });
        if clicked {
            self.play_click(engine);
        }
    }

    /// Returns whether something was clicked.
    fn view_settings(&mut self, ui: &mut Ui, engine: &mut Engine, device: InputDevice) -> bool {
        let view = &mut self.view;
        let gamepad = device == InputDevice::Gamepad;
        let (name, speed) = match gamepad {
            true => ("Speed of the stick", &mut view.stick_speed),
            false => ("Speed of the mouse", &mut view.mouse_speed),
        };
        setting(ui, name, percent(*speed), |ui| {
            // One slider for each device, so that neither is still held for the other.
            ui.slider(name, speed, 0.2..=3.0);
        });
        let mut clicked = false;
        let options = Style {
            width: Length::Fraction(0.5),
            ..Style::row(24.0)
        };
        ui.container(options, |ui| {
            clicked |= ui.checkbox("Up is down", &mut view.inverted);
            if gamepad {
                let mut rumble = engine.gamepads.rumble_strength > 0.0;
                if ui.checkbox("Rumble", &mut rumble) {
                    engine.gamepads.rumble_strength = f32::from(rumble);
                    clicked = true;
                }
            }
        });
        clicked
    }
}

fn note(engine: &Engine, device: InputDevice, changing: Option<PlayerAction>) -> String {
    let gamepad = device == InputDevice::Gamepad;
    match changing {
        Some(action) if gamepad => {
            let action = action.name();
            format!("Press a button or push a stick to {action}. Esc or Start cancels.")
        }
        Some(action) => format!(
            "Press a key or mouse button to {}. Esc cancels.",
            action.name()
        ),
        None if gamepad => {
            let names: Vec<_> = engine.gamepads.names().collect();
            match names.is_empty() {
                true => "No gamepad is connected.".into(),
                false => format!("Connected: {}", names.join(", ")),
            }
        }
        None => "Choose an action to change its key.".into(),
    }
}

/// Returns the action whose binding should be changed.
fn show_bindings(
    ui: &mut Ui,
    controls: &Controls<PlayerAction>,
    device: InputDevice,
    style: GamepadStyle,
    changing: Option<PlayerAction>,
) -> Option<PlayerAction> {
    let shown = PlayerAction::ALL.iter().copied();
    let shown = shown.filter(|action| device == InputDevice::Gamepad || !action.is_look());
    let shown: Vec<_> = shown.collect();
    let column = Style {
        width: Length::Fraction(1.0 / COLUMNS as f32),
        ..Style::column(4.0)
    };
    let mut chosen = None;
    let row = Style {
        align: Align::Start,
        ..Style::row(20.0)
    };
    ui.container(row, |ui| {
        for actions in shown.chunks(shown.len().div_ceil(COLUMNS)) {
            ui.container(column, |ui| {
                for action in actions {
                    let bindings = controls.bindings(*action).iter();
                    let bindings = bindings.filter(|binding| binding.device() == device);
                    let labels: Vec<_> = bindings.map(|binding| binding.label(style)).collect();
                    let label = match labels.is_empty() {
                        _ if changing == Some(*action) => "…".into(),
                        true => "none".into(),
                        false => labels.join(", "),
                    };
                    if binding_button(ui, *action, &label, labels.is_empty()) {
                        chosen = Some(*action);
                    }
                }
            });
        }
    });
    chosen
}

/// A row with the name of an action and what it is bound to. Returns whether it was clicked.
fn binding_button(ui: &mut Ui, action: PlayerAction, label: &str, missing: bool) -> bool {
    let id = ui.id(action);
    let response = ui.response(id);
    let row = Style {
        width: Length::Fraction(1.0),
        height: 28.0.into(),
        padding: Edges::symmetric(10.0, 0.0),
        justify: Justify::SpaceBetween,
        background: match () {
            _ if response.held => ui.theme.held,
            _ if response.hovered || response.focused => ui.theme.hovered,
            _ => ui.theme.idle.truncate().extend(0.45),
        },
        corner_radius: 5.0,
        border_color: ui.theme.focus,
        border_width: if response.focused { 2.0 } else { 0.0 },
        ..Style::row(8.0)
    };
    let mut name = action.name().to_owned();
    name[..1].make_ascii_uppercase();
    let small = TextStyle {
        size: 15.0,
        ..ui.theme.text
    };
    let key = TextStyle {
        weight: 600,
        color: match missing {
            true => srgb(0xff9d8a),
            false => small.color,
        },
        ..small
    };
    ui.interactive(id, row, |ui| {
        ui.text(name, small);
        ui.text(label, key);
    });
    response.clicked
}
