//! The menu and the information on top of the scene.

use l2_engine::{
    Engine,
    audio::{Audio, Group, Playback},
    math::Vec4,
    ui::{Align, Anchor, Edges, Justify, Length, Style, TextStyle, Ui, srgb},
};

use crate::{
    BALLS, Sandbox,
    debug_panel::{PRESETS, clock},
    enemies::is_fight,
    health::Health,
    pistol::MAGAZINE,
};

const HINTS: [(&str, &str); 11] = [
    ("WASD", "walk"),
    ("Shift", "run"),
    ("Space", "jump"),
    ("C", "crouch"),
    ("Mouse", "aim, fire"),
    ("R", "reload"),
    ("E", "shove"),
    ("G", "blast"),
    ("H", "water"),
    ("T", "throw crate"),
    ("V", "fly"),
];

impl Sandbox {
    pub fn set_menu_open(&mut self, engine: &mut Engine, open: bool) {
        self.menu_open = open;
        engine.time.set_paused(open);
        engine.set_cursor_captured(!open && !self.settings.panel_open);
    }

    pub fn show_hud(&self, engine: &Engine, ui: &mut Ui) {
        self.show_clock(ui);
        if self.player.dead {
            show_defeat(ui);
            return;
        }
        if !self.player.flying {
            self.show_ammunition(ui);
            self.show_health(engine, ui);
        }
        if !engine.cursor_captured() {
            let note = Style {
                anchor: Some(Anchor::CENTER),
                margin: Edges {
                    top: 120.0,
                    ..Default::default()
                },
                blocks_clicks: false,
                ..ui.theme.panel
            };
            ui.container(note, |ui| ui.text("Click to look around", ui.theme.text));
        }
        let bar = Style {
            anchor: Some(Anchor::BOTTOM),
            margin: Edges::all(16.0),
            padding: Edges::symmetric(16.0, 8.0),
            wrap: true,
            max_width: Length::Fraction(0.7),
            justify: Justify::Center,
            background: ui.theme.panel.background,
            corner_radius: ui.theme.panel.corner_radius,
            ..Style::row(18.0)
        };
        ui.container(bar, |ui| {
            for (key, action) in HINTS {
                hint(ui, |ui| ui.text(key, key_style(ui)), action);
            }
            let (_, color) = BALLS[self.next_ball];
            let dot = Style {
                width: 12.0.into(),
                height: 12.0.into(),
                background: color.extend(1.0),
                corner_radius: 6.0,
                ..Default::default()
            };
            let key = |ui: &mut Ui| {
                ui.text("F", key_style(ui));
                ui.container(dot, |_| {});
            };
            hint(ui, key, "throw ball");
            hint(ui, |ui| ui.text("Esc", key_style(ui)), "menu");
        });
    }

    /// Says what was reloaded, or why it was not.
    pub fn show_messages(&self, engine: &Engine, ui: &mut Ui) {
        let errors: Vec<_> = engine.reload_errors().collect();
        if errors.is_empty() && self.notice.is_none() {
            return;
        }
        let panel = Style {
            anchor: Some(Anchor::TOP),
            margin: Edges::all(16.0),
            max_width: Length::Fraction(0.5),
            blocks_clicks: false,
            ..ui.theme.panel
        };
        let wrong = TextStyle {
            color: srgb(0xff9d8a),
            ..ui.theme.text
        };
        ui.container(panel, |ui| {
            for error in &errors {
                ui.text(*error, wrong);
            }
            // An older notice would seem to contradict an error.
            if let Some(notice) = &self.notice
                && errors.is_empty()
            {
                ui.text(&*notice.text, ui.theme.text);
            }
        });
    }

    fn show_ammunition(&self, ui: &mut Ui) {
        let rounds = self.pistol.rounds();
        let panel = Style {
            anchor: Some(Anchor::BOTTOM_RIGHT),
            margin: Edges::all(16.0),
            align: Align::Center,
            gap: 2.0,
            blocks_clicks: false,
            ..ui.theme.panel
        };
        let count = TextStyle {
            size: 34.0,
            weight: 600,
            color: match rounds {
                0 => srgb(0xff9d8a),
                _ => ui.theme.text.color,
            },
            ..ui.theme.text
        };
        ui.container(panel, |ui| {
            ui.text(rounds.to_string(), count);
            let note = match rounds {
                _ if self.pistol.is_reloading() => "reloading".to_owned(),
                0 => "R to reload".to_owned(),
                _ => format!("of {MAGAZINE}"),
            };
            ui.text(note, muted(ui));
        });
    }

    /// Only if there is something to worry about.
    fn show_health(&self, engine: &Engine, ui: &mut Ui) {
        let health = self.player.entity;
        let health = health.and_then(|entity| engine.world.get::<Health>(entity));
        let amount = health.map_or(1.0, |health| health.amount());
        if amount >= 1.0 && !is_fight(&engine.world) {
            return;
        }
        let panel = Style {
            anchor: Some(Anchor::BOTTOM_LEFT),
            margin: Edges::all(16.0),
            width: 170.0.into(),
            gap: 6.0,
            blocks_clicks: false,
            ..ui.theme.panel
        };
        let color = match amount {
            ..0.35 => srgb(0xff6a55),
            _ => srgb(0x7fd08a),
        };
        ui.container(panel, |ui| {
            ui.text("Health", muted(ui));
            ui.progress(amount, color);
        });
    }

    fn show_clock(&self, ui: &mut Ui) {
        let hours = self.settings.time_of_day;
        let panel = Style {
            anchor: Some(Anchor::TOP_RIGHT),
            margin: Edges::all(16.0),
            width: 150.0.into(),
            gap: 6.0,
            blocks_clicks: false,
            ..ui.theme.panel
        };
        let time = TextStyle {
            size: 30.0,
            weight: 600,
            ..ui.theme.text
        };
        ui.container(panel, |ui| {
            ui.text(clock(hours.into()), time);
            ui.progress((hours - 6.0) / 12.0, ui.theme.accent);
            let note = match hours {
                ..6.0 => "before sunrise",
                18.0.. => "after sunset",
                _ => "daylight",
            };
            ui.text(note, muted(ui));
        });
    }

    pub fn show_menu(&mut self, engine: &mut Engine, ui: &mut Ui) {
        let shade = Style {
            align: Align::Center,
            justify: Justify::Center,
            background: Vec4::new(0.0, 0.0, 0.0, 0.5),
            ..Default::default()
        };
        let panel = Style {
            width: 620.0.into(),
            max_width: Length::Fraction(0.9),
            padding: Edges::all(24.0),
            align: Align::Stretch,
            border_color: srgb(0x3b4658),
            border_width: 1.0,
            ..ui.theme.panel
        };
        let title = TextStyle {
            size: 28.0,
            weight: 600,
            align: Align::Center,
            ..ui.theme.text
        };
        ui.modal(shade, |ui| {
            ui.container(panel, |ui| {
                ui.text("Paused", title);
                let settings = &mut self.settings;
                let mut clicked = false;
                let row = Style::row(24.0);
                ui.container(row, |ui| {
                    let time = clock(settings.time_of_day.into());
                    setting(ui, "Time of day", time, |ui| {
                        ui.slider("time", &mut settings.time_of_day, 5.5..=18.5);
                    });
                    setting(ui, "Clouds", percent(settings.clouds.coverage), |ui| {
                        ui.slider("clouds", &mut settings.clouds.coverage, 0.0..=1.0);
                    });
                });
                ui.container(row, |ui| volume_sliders(ui, &mut engine.audio));
                ui.container(row, |ui| {
                    let quality = engine.renderer.quality();
                    let preset = PRESETS.iter().find(|(_, preset)| *preset == quality);
                    let preset = preset.map_or("custom", |(name, _)| name).to_lowercase();
                    setting(ui, "Graphics", preset, |ui| {
                        clicked |= graphics_buttons(ui, engine);
                    });
                    let size = format!("{:.1}", engine.ui_scale);
                    setting(ui, "Interface size", size, |ui| {
                        clicked |= size_buttons(ui, &mut engine.ui_scale);
                    });
                });
                let auto = &mut engine.auto_resolution;
                let label = format!("Fewer pixels to keep {:.0} FPS", auto.frame_rate);
                clicked |= ui.checkbox(&label, &mut auto.enabled);
                clicked |= ui.checkbox("Debug window (F1)", &mut settings.panel_open);
                ui.container(Style::row(8.0), |ui| {
                    if wide_button(ui, "Resume") {
                        clicked = true;
                        self.set_menu_open(engine, false);
                    }
                    if wide_button(ui, "Quit") {
                        engine.exit();
                    }
                });
                if clicked {
                    let playback = Playback {
                        group: Group::Interface,
                        ..Default::default()
                    };
                    engine.audio.play_with(&self.click_sound, playback);
                }
            });
        });
    }
}

fn show_defeat(ui: &mut Ui) {
    let panel = Style {
        anchor: Some(Anchor::CENTER),
        align: Align::Center,
        padding: Edges::symmetric(36.0, 22.0),
        gap: 6.0,
        blocks_clicks: false,
        ..ui.theme.panel
    };
    let title = TextStyle {
        size: 34.0,
        weight: 600,
        color: srgb(0xff6a55),
        ..ui.theme.text
    };
    ui.container(panel, |ui| {
        ui.text("You were shot", title);
        ui.text("Click to start again", muted(ui));
    });
}

/// The name of a setting on the left and its value on the right, above its control. It
/// shares its row evenly with another one.
fn setting(ui: &mut Ui, name: &str, value: String, control: impl FnOnce(&mut Ui)) {
    let group = Style {
        width: Length::Fraction(0.5),
        align: Align::Stretch,
        ..Style::column(2.0)
    };
    let row = Style {
        justify: Justify::SpaceBetween,
        ..Style::row(8.0)
    };
    ui.container(group, |ui| {
        ui.container(row, |ui| {
            ui.label(name);
            ui.text(value, muted(ui));
        });
        control(ui);
    });
}

fn volume_sliders(ui: &mut Ui, audio: &mut Audio) {
    // The square makes the steps sound even.
    let mut all = audio.master_volume().sqrt();
    setting(ui, "Volume", percent(all), |ui| {
        if ui.slider("volume", &mut all, 0.0..=1.0) {
            audio.set_master_volume(all * all);
        }
    });
    let mut music = audio.group_volume(Group::Music).sqrt();
    setting(ui, "Music", percent(music), |ui| {
        if ui.slider("music", &mut music, 0.0..=1.0) {
            audio.set_group_volume(Group::Music, music * music);
        }
    });
}

fn percent(value: f32) -> String {
    format!("{:.0} %", value * 100.0)
}

/// A button that shares its row evenly with others. Returns whether it was clicked.
fn wide_button(ui: &mut Ui, label: &str) -> bool {
    let mut clicked = false;
    let cell = Style {
        width: Length::Fraction(0.5),
        align: Align::Stretch,
        ..Default::default()
    };
    ui.container(cell, |ui| clicked = ui.button(label));
    clicked
}

/// Returns whether one was clicked.
fn graphics_buttons(ui: &mut Ui, engine: &mut Engine) -> bool {
    let mut clicked = false;
    ui.container(Style::row(8.0), |ui| {
        for (name, preset) in PRESETS {
            if ui.button(name) {
                engine.renderer.set_quality(preset);
                clicked = true;
            }
        }
    });
    clicked
}

/// Returns whether one was clicked.
fn size_buttons(ui: &mut Ui, scale: &mut f32) -> bool {
    let mut clicked = false;
    ui.container(Style::row(8.0), |ui| {
        for (label, size) in [("Small", 0.8), ("Normal", 1.0), ("Large", 1.4)] {
            if ui.button(label) {
                *scale = size;
                clicked = true;
            }
        }
    });
    clicked
}

fn hint(ui: &mut Ui, key: impl FnOnce(&mut Ui), action: &str) {
    ui.container(Style::row(6.0), |ui| {
        key(ui);
        ui.text(action, muted(ui));
    });
}

fn key_style(ui: &Ui) -> TextStyle {
    TextStyle {
        size: 14.0,
        weight: 600,
        ..ui.theme.text
    }
}

fn muted(ui: &Ui) -> TextStyle {
    TextStyle {
        size: 14.0,
        color: srgb(0xaab4c3),
        ..ui.theme.text
    }
}
