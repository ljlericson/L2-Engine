//! The page of the menu for playing with others, their names above their heads, and the chat.

use l2_engine::{
    Engine,
    math::{Vec2, Vec3, Vec4, Vec4Swizzles},
    multiplayer::{FoundGame, MAX_NAME, Player, PlayerId},
    render::Camera,
    ui::{Align, Anchor, Edges, Justify, Length, Style, TextField, TextStyle, Ui, srgb},
};

use crate::{
    Sandbox,
    game_ui::{MenuPage, menu_styles, muted, wide_button},
    online::MAX_LINE,
};

/// What the player wants, found out while the page is drawn.
#[derive(Default)]
struct Choice {
    host: bool,
    join: Option<String>,
    leave: bool,
    kick: Option<PlayerId>,
    copy: Option<String>,
    back: bool,
}

impl Sandbox {
    pub fn show_online(&mut self, engine: &mut Engine, ui: &mut Ui) {
        let (shade, panel) = menu_styles(ui, 620.0);
        let title = TextStyle {
            size: 28.0,
            weight: 600,
            align: Align::Center,
            ..ui.theme.text
        };
        let mut choice = Choice::default();
        ui.modal(shade, |ui| {
            ui.container(panel, |ui| {
                ui.text("Play with others", title);
                if engine.multiplayer.is_joining() {
                    ui.label(format!("Connecting to {} …", self.online.address.trim()));
                    choice.leave = ui.button("Cancel");
                } else if engine.multiplayer.is_online() {
                    self.show_players(engine, ui, &mut choice);
                } else {
                    engine.multiplayer.search();
                    let games = engine.multiplayer.found();
                    self.show_ways_to_play(ui, &games, &mut choice);
                }
            });
        });

        if choice.host {
            self.host_game(engine);
        } else if let Some(address) = &choice.join {
            self.join_game(engine, address);
        } else if choice.leave {
            self.leave_game(engine);
        } else if let Some(player) = choice.kick {
            engine
                .multiplayer
                .kick(player, "the host has removed you from the game");
        } else if let Some(address) = choice.copy {
            engine.copy_text(address);
            self.notify("The address is in the clipboard".into());
        } else if choice.back {
            self.menu = Some(MenuPage::Main);
        } else {
            return;
        }
        self.play_click(engine);
    }

    fn show_ways_to_play(&mut self, ui: &mut Ui, games: &[FoundGame], choice: &mut Choice) {
        let heading = TextStyle {
            weight: 600,
            ..ui.theme.text
        };
        let row = Style {
            justify: Justify::SpaceBetween,
            ..Style::row(12.0)
        };
        ui.container(row, |ui| {
            ui.label("Your name");
            let field = TextField {
                placeholder: "Player",
                max_length: MAX_NAME,
                width: 340.0.into(),
                ..Default::default()
            };
            ui.text_field_with("player name", &mut self.online.name, field);
        });

        ui.text("Join a game", heading);
        for (i, game) in games.iter().enumerate() {
            ui.container(row, |ui| {
                let FoundGame {
                    name,
                    players,
                    max_players,
                    ..
                } = game;
                ui.label(format!("{name}, {players} of {max_players} players"));
                if ui.button_with_key(("join", i), "Join") {
                    self.online.address.clone_from(&game.address);
                    choice.join = Some(game.address.clone());
                }
            });
        }
        if games.is_empty() {
            ui.text("Looking for games in your network …", muted(ui));
        }
        ui.container(row, |ui| {
            let field = TextField {
                placeholder: "Address of another host",
                max_length: 100,
                width: 420.0.into(),
                ..Default::default()
            };
            let address = &mut self.online.address;
            let response = ui.text_field_with("address", address, field);
            if ui.button_with_key("join address", "Join") || response.submitted {
                choice.join = Some(address.clone());
            }
        });

        ui.text("Or let others join you", heading);
        ui.text(
            "They come to where you are in your current game. For players who are not in your \
             network, your router has to pass on the port.",
            muted(ui),
        );
        let friendly_fire = &mut self.bullets.friendly_fire;
        ui.checkbox("Players can hurt each other", friendly_fire);
        ui.container(Style::row(8.0), |ui| {
            choice.host = wide_button(ui, "Host a game", 2);
            choice.back = wide_button(ui, "Back", 2);
        });
    }

    fn show_players(&mut self, engine: &mut Engine, ui: &mut Ui, choice: &mut Choice) {
        let is_host = engine.multiplayer.is_host();
        let row = Style {
            justify: Justify::SpaceBetween,
            ..Style::row(12.0)
        };
        if is_host {
            let address = engine.multiplayer.address();
            ui.container(row, |ui| match address {
                Some(address) => {
                    ui.label(format!("Your address is {address}"));
                    if ui.button("Copy") {
                        choice.copy = Some(address);
                    }
                }
                None => ui.label("This computer is not connected to a network"),
            });
            let friendly_fire = &mut self.bullets.friendly_fire;
            ui.checkbox("Players can hurt each other", friendly_fire);
        }
        let own = engine.multiplayer.own_id();
        for Player { id, name, ping, .. } in engine.multiplayer.players() {
            ui.container(row, |ui| {
                ui.label(name);
                let note = match *id {
                    PlayerId::HOST if *id == own => "you, the host".into(),
                    PlayerId::HOST => "the host".into(),
                    _ => format!(
                        "{} ms{}",
                        ping.as_millis(),
                        if *id == own { ", you" } else { "" }
                    ),
                };
                ui.container(Style::row(12.0), |ui| {
                    ui.text(note, muted(ui));
                    let label = "Remove";
                    if is_host && *id != own && ui.button_with_key(("kick", id.number()), label) {
                        choice.kick = Some(*id);
                    }
                });
            });
        }
        ui.container(Style::row(8.0), |ui| {
            let leave = if is_host { "Stop hosting" } else { "Leave" };
            choice.leave = wide_button(ui, leave, 2);
            choice.back = wide_button(ui, "Back", 2);
        });
    }

    /// The names of the others where they are.
    pub fn show_names(&self, engine: &Engine, ui: &mut Ui) {
        let camera = self.player.camera();
        for (name, place) in self.visible_names(engine) {
            if let Some(point) = project(&camera, place, ui.size()) {
                show_name(ui, name, point);
            }
        }
    }

    /// The latest lines, and what is being written.
    pub fn show_chat(&mut self, engine: &mut Engine, ui: &mut Ui) {
        // Above the health.
        let place = Style {
            anchor: Some(Anchor::BOTTOM_LEFT),
            margin: Edges {
                left: 16.0,
                bottom: 110.0,
                ..Default::default()
            },
            width: 420.0.into(),
            max_width: Length::Fraction(0.6),
            align: Align::Start,
            blocks_clicks: false,
            ..Style::column(4.0)
        };
        let mut finished = None;
        ui.container(place, |ui| {
            for (text, visible) in self.online.lines() {
                if visible > 0.0 {
                    show_line(ui, text, visible);
                }
            }
            if let Some(draft) = self.online.draft() {
                let field = TextField {
                    placeholder: "Say something",
                    max_length: MAX_LINE,
                    autofocus: true,
                    ..Default::default()
                };
                let response = ui.text_field_with("chat", &mut draft.text, field);
                if response.submitted {
                    finished = Some(std::mem::take(&mut draft.text));
                } else if response.cancelled || (draft.is_open && !response.editing) {
                    finished = Some(String::new());
                }
                draft.is_open |= response.editing;
            }
        });
        if let Some(text) = finished {
            *self.online.draft() = None;
            self.say(engine, &text);
        }
    }
}

fn show_line(ui: &mut Ui, text: &str, visible: f32) {
    let line = Style {
        padding: Edges::symmetric(10.0, 4.0),
        background: Vec4::new(0.0, 0.0, 0.0, 0.45 * visible),
        corner_radius: 6.0,
        blocks_clicks: false,
        ..Default::default()
    };
    let style = TextStyle {
        color: srgb(0xf2f5fa).with_w(visible),
        ..ui.theme.text
    };
    ui.container(line, |ui| ui.text(text, style));
}

fn show_name(ui: &mut Ui, name: String, point: Vec2) {
    const WIDTH: f32 = 220.0;
    let place = Style {
        anchor: Some(Anchor::TOP_LEFT),
        margin: Edges {
            left: point.x - WIDTH / 2.0,
            top: point.y - 24.0,
            ..Default::default()
        },
        width: WIDTH.into(),
        align: Align::Center,
        blocks_clicks: false,
        ..Default::default()
    };
    ui.container(place, |ui| {
        let label = Style {
            padding: Edges::symmetric(8.0, 2.0),
            background: Vec4::new(0.0, 0.0, 0.0, 0.35),
            corner_radius: 5.0,
            blocks_clicks: false,
            ..Default::default()
        };
        let style = TextStyle {
            size: 14.0,
            ..ui.theme.text
        };
        ui.container(label, |ui| ui.text(name, style));
    });
}

/// Where a point of the world is on a screen of this size, if it is not behind the camera.
fn project(camera: &Camera, point: Vec3, size: Vec2) -> Option<Vec2> {
    let clip = camera.view_projection(size.x / size.y.max(1.0)) * point.extend(1.0);
    if clip.w <= camera.near {
        return None;
    }
    let place = clip.xy() / clip.w;
    let is_visible = place.abs().max_element() < 1.1;
    is_visible.then(|| (place * Vec2::new(0.5, -0.5) + 0.5) * size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_where_their_players_are() {
        let camera = Camera::default();
        let size = Vec2::new(1600.0, 900.0);
        let ahead = camera.rotation * Vec3::NEG_Z * 10.0;
        let center = project(&camera, camera.position + ahead, size).unwrap();
        assert!(center.distance(size / 2.0) < 0.1, "{center}");
        let above = project(&camera, camera.position + ahead + Vec3::Y, size).unwrap();
        assert!(above.y < center.y - 10.0);
        assert_eq!(project(&camera, camera.position - ahead, size), None);
    }
}
