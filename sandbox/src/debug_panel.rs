//! A window with settings to play with.

use l2_engine::{
    Engine, Light, ModelRenderer,
    animation::Animator,
    audio::Room,
    egui::{self, Slider},
    math::Vec3,
    render::{Clouds, Quality},
};

use crate::{Level, Sandbox, bullets, enemies::thoughts, online::Thrown, systems};

pub struct Settings {
    pub panel_open: bool,
    /// See [`Renderer::culling`](l2_engine::render::Renderer::culling).
    pub culling: bool,
    /// In hours. The sun rises at 6 and sets at 18.
    pub time_of_day: f32,
    pub show_clouds: bool,
    pub clouds: Clouds,
    pub haze: f32,
    pub exposure: f32,
    pub bloom: f32,
    pub lamps: LampSettings,
    pub people: PeopleSettings,
    /// Whether they attack the player.
    pub enemies: bool,
    /// Whether to show what they think and where they can walk.
    pub show_thoughts: bool,
    /// Upward acceleration in m/s².
    pub gravity: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub struct LampSettings {
    pub on: bool,
    /// Multiplies the usual brightness.
    pub brightness: f32,
    /// Multiplies the usual size.
    pub size: f32,
    pub shadows: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub struct PeopleSettings {
    /// See [`Ragdoll::strength`](l2_engine::ragdoll::Ragdoll::strength).
    pub strength: f32,
    pub unconscious: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            panel_open: false,
            culling: true,
            time_of_day: 9.5,
            show_clouds: true,
            clouds: Clouds::default(),
            haze: 1.0,
            exposure: 1.0,
            bloom: 0.04,
            lamps: LampSettings {
                on: true,
                brightness: 1.0,
                size: 1.0,
                shadows: true,
            },
            people: PeopleSettings {
                strength: 1.0,
                unconscious: false,
            },
            enemies: true,
            show_thoughts: false,
            gravity: -9.81,
        }
    }
}

impl Sandbox {
    pub fn show_panel(&mut self, engine: &mut Engine, ctx: &egui::Context) {
        let mut open = self.settings.panel_open;
        // As tall as its contents, but no taller than the screen.
        let height = ctx.content_rect().height() - 60.0;
        egui::Window::new("Sandbox")
            .open(&mut open)
            .default_pos([12.0, 12.0])
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .min_scrolled_height(height)
                    .max_height(height)
                    .show(ui, |ui| self.panel_contents(engine, ui));
            });
        self.settings.panel_open &= open;
        engine.renderer.culling = self.settings.culling;
        engine.physics.gravity = Vec3::Y * self.settings.gravity;
    }

    fn panel_contents(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        let lights = engine.world.query::<&Light>().iter().count();
        let settings = &mut self.settings;
        section(ui, "Performance", |ui| {
            engine.show_profiler(ui);
            ui.label(format!(
                "{lights} point lights, {} sounds",
                engine.audio.playing()
            ));
            ui.checkbox(&mut settings.culling, "Leave out what is not visible");
        });
        section(ui, "Graphics", |ui| graphics(engine, ui));
        section(ui, "Sound", |ui| {
            let audio = &mut engine.audio;
            ui.checkbox(&mut engine.acoustics.rooms, "Echoes and reverberation");
            if !engine.acoustics.rooms {
                audio.set_room(Room::NONE);
            }
            ui.checkbox(&mut engine.acoustics.muffling, "Muffled by walls");
            // Slower than in reality, everything that moves changes its tone a lot more.
            let mut speed = audio.speed_of_sound();
            let slider = Slider::new(&mut speed, 100.0..=1500.0).logarithmic(true);
            if ui.add(slider.text("Speed of sound (m/s)")).changed() {
                audio.set_speed_of_sound(speed);
            }
            let room = audio.room();
            ui.label(format!(
                "Walls {:.1} m away, reverberation {:.1} s at {:.0} %",
                room.size,
                room.decay,
                room.level * 100.0
            ));
            let echoes = room.echoes.iter().flatten();
            let echoes: Vec<_> = echoes.map(|e| format!("{:.0} m", e.distance)).collect();
            ui.label(match &echoes[..] {
                [] => "No echoes".to_owned(),
                echoes => format!("Echoes from {}", echoes.join(", ")),
            });
        });
        section(ui, "Sky", |ui| {
            let time = Slider::new(&mut settings.time_of_day, 5.5..=18.5)
                .custom_formatter(|hours, _| clock(hours))
                .custom_parser(parse_clock);
            ui.add(time.text("Time of day"));
            ui.add(Slider::new(&mut settings.haze, 0.0..=10.0).text("Haze"));
            ui.checkbox(&mut settings.show_clouds, "Clouds");
            ui.add_enabled_ui(settings.show_clouds, |ui| {
                let clouds = &mut settings.clouds;
                ui.add(Slider::new(&mut clouds.coverage, 0.0..=1.0).text("Coverage"));
                ui.add(Slider::new(&mut clouds.density, 0.0..=2.0).text("Density"));
                ui.add(Slider::new(&mut clouds.wind.x, -200.0..=200.0).text("Wind east (m/s)"));
                ui.add(Slider::new(&mut clouds.wind.y, -200.0..=200.0).text("Wind south (m/s)"));
            });
        });
        section(ui, "Camera", |ui| {
            let exposure = Slider::new(&mut settings.exposure, 0.1..=20.0).logarithmic(true);
            ui.add(exposure.text("Exposure"));
            ui.add(Slider::new(&mut settings.bloom, 0.0..=0.5).text("Bloom"));
        });
        section(ui, "Lamps", |ui| {
            let lamps = &mut settings.lamps;
            ui.checkbox(&mut lamps.on, "On");
            ui.add_enabled_ui(lamps.on, |ui| {
                let brightness = Slider::new(&mut lamps.brightness, 0.1..=20.0).logarithmic(true);
                ui.add(brightness.text("Brightness"));
                ui.add(Slider::new(&mut lamps.size, 0.2..=3.5).text("Size"));
                ui.checkbox(&mut lamps.shadows, "Shadows");
            });
        });
        // The host decides about these.
        let decides = !engine.multiplayer.is_guest();
        section(ui, "Physics", |ui| {
            let gravity = Slider::new(&mut self.settings.gravity, -20.0..=5.0);
            ui.add_enabled(decides, gravity.text("Gravity (m/s²)"));
            ui.horizontal(|ui| {
                if ui.button("Throw crate").clicked() {
                    self.wish_throw(engine, Thrown::Crate);
                }
                if ui.button("Throw glowing ball").clicked() {
                    let ball = self.thrown();
                    self.wish_throw(engine, ball);
                }
            });
        });
        section(ui, "Enemies", |ui| {
            ui.add_enabled_ui(decides, |ui| {
                ui.checkbox(&mut self.settings.enemies, "Attack you");
                ui.checkbox(&mut self.settings.show_thoughts, "Show what they think");
            });
        });
        section(ui, "People", |ui| {
            ui.add_enabled_ui(decides, |ui| {
                let people = &mut self.settings.people;
                // At 0, they cannot even stand.
                ui.add(Slider::new(&mut people.strength, 0.0..=2.0).text("Strength"));
                ui.checkbox(&mut people.unconscious, "Unconscious");
                if ui.button("Heal everyone").clicked() {
                    people.unconscious = false;
                    bullets::heal(&mut engine.world, people.strength);
                }
            });
        });
        show_exhibit_clips(engine, ui);
        section(ui, "Scene", |ui| {
            // Changes to this file show up right away.
            ui.label(self.name_of(self.level));
            ui.horizontal(|ui| {
                if ui.button("Save (F5)").clicked() {
                    self.save(engine, Level::QUICK);
                }
                if ui.button("Load (F9)").clicked() {
                    self.open(engine, Level::QUICK);
                }
                if ui.button("Start over").clicked() {
                    self.open(engine, Level::Main);
                }
            });
        });
        section(ui, "Crash reports", |ui| {
            let crash = ui.button("Crash on purpose");
            if crash
                .on_hover_text("Ends the game to try what happens")
                .clicked()
            {
                panic!("someone wanted to see a crash");
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Reset").clicked() {
                engine.acoustics.rooms = true;
                engine.acoustics.muffling = true;
                engine.audio.set_speed_of_sound(343.0);
                self.settings = Settings {
                    panel_open: true,
                    ..Default::default()
                };
            }
            ui.weak("F1 hides this window");
        });
    }
}

impl Sandbox {
    /// Draws the ways of all enemies on top of the scene, and where people can walk.
    pub fn show_thoughts(&self, engine: &Engine, ctx: &egui::Context) {
        /// How far around the camera the ground is shown, in meters.
        const RADIUS: f32 = 9.0;

        let screen = ctx.content_rect();
        let camera = self.player.camera();
        let view = camera.view_projection(screen.width() / screen.height().max(1.0));
        let project = |point: Vec3| {
            let clip = view * point.extend(1.0);
            let place = clip.truncate() / clip.w;
            let place = egui::vec2(place.x + 1.0, 1.0 - place.y) * screen.size() / 2.0;
            (clip.w > camera.near).then(|| screen.min + place)
        };
        let layer = egui::LayerId::new(egui::Order::Background, egui::Id::unique("thoughts"));
        let painter = ctx.layer_painter(layer);
        let ground = egui::Color32::from_rgba_unmultiplied(90, 220, 255, 150);
        for place in engine.navigation.places(self.player.position(), RADIUS) {
            if let Some(point) = project(place + Vec3::Y * 0.03) {
                painter.circle_filled(point, 1.5, ground);
            }
        }
        let way = egui::Stroke::new(3.0, egui::Color32::from_rgb(255, 190, 40));
        let belief = egui::Stroke::new(1.5, egui::Color32::from_rgb(255, 80, 60));
        for thought in thoughts(&engine.world) {
            let above = Vec3::Y * 0.1;
            let mut from = thought.place;
            for corner in &thought.path {
                let ends = project(from + above).zip(project(*corner + above));
                if let Some((a, b)) = ends {
                    painter.line_segment([a, b], way);
                    painter.circle_filled(b, 4.0, way.color);
                }
                from = *corner;
            }
            let head = project(thought.place + Vec3::Y * 2.05);
            let Some(head) = head.filter(|_| !thought.text.is_empty()) else {
                continue;
            };
            if let Some(place) = thought.sighting.and_then(|place| project(place + above)) {
                painter.line_segment([head, place], belief);
                painter.circle_stroke(place, 7.0, belief);
            }
            let font = egui::FontId::proportional(15.0);
            let place = egui::Align2::CENTER_BOTTOM;
            let text = painter.layout_no_wrap(thought.text, font, egui::Color32::WHITE);
            let frame = place.anchor_size(head, text.size());
            painter.rect_filled(frame.expand(3.0), 3.0, egui::Color32::from_black_alpha(170));
            painter.galley(frame.min, text, egui::Color32::WHITE);
        }
    }
}

/// Lets you choose between the animations of the model in the middle, if it has any.
fn show_exhibit_clips(engine: &mut Engine, ui: &mut egui::Ui) {
    let Some(entity) = systems::find(&engine.world, "exhibit") else {
        return;
    };
    let model = engine.world.get::<ModelRenderer>(entity);
    let rig = model.map(|model| model.0.rig());
    let animator = engine.world.get_mut::<Animator>(entity);
    let (Some(rig), Some(mut animator)) = (rig, animator) else {
        return;
    };
    if rig.clips.is_empty() {
        return;
    }
    section(ui, "Animation", |ui| {
        for clip in &rig.clips {
            let playing = animator.clip() == clip.name();
            let label = format!("{} ({:.1} s)", clip.name(), clip.duration());
            if ui.radio(playing, label).clicked() {
                animator.play(clip.name(), 0.3);
            }
        }
        ui.add(Slider::new(&mut animator.speed, -2.0..=2.0).text("Speed"));
    });
}

pub const PRESETS: [(&str, Quality); 3] = [
    ("Low", Quality::LOW),
    ("Medium", Quality::MEDIUM),
    ("High", Quality::HIGH),
];

fn graphics(engine: &mut Engine, ui: &mut egui::Ui) {
    let mut quality = engine.renderer.quality();
    ui.horizontal(|ui| {
        for (name, preset) in PRESETS {
            ui.selectable_value(&mut quality, preset, name);
        }
    });
    let auto = &mut engine.auto_resolution;
    ui.checkbox(&mut auto.enabled, "Fewer pixels if the GPU is too slow");
    ui.add_enabled_ui(auto.enabled, |ui| {
        let rate = Slider::new(&mut auto.frame_rate, 30.0..=165.0).step_by(1.0);
        ui.add(rate.text("Frames per second"));
    });
    ui.add(Slider::new(&mut quality.resolution, 0.25..=1.0).text("Resolution"));
    ui.checkbox(&mut quality.smooth_edges, "Smooth edges");
    let samples = Slider::new(&mut quality.shadow_samples, 4..=64);
    ui.add(samples.text("Samples of shadows"));
    let lamps = Slider::new(&mut quality.lamp_shadows, 0..=Quality::MAX_LAMP_SHADOWS);
    ui.add(lamps.text("Lamps with shadows"));
    ui.checkbox(&mut quality.ambient_occlusion, "Darker corners");
    ui.add(Slider::new(&mut quality.cloud_steps, 8..=128).text("Steps through clouds"));
    ui.add(Slider::new(&mut quality.glass_layers, 1..=16).text("Glass behind glass"));
    ui.add(Slider::new(&mut quality.mesh_error, 0.0..=20.0).text("Error of meshes (pixels)"));
    if quality != engine.renderer.quality() {
        engine.renderer.set_quality(quality);
    }
}

fn section(ui: &mut egui::Ui, title: &str, contents: impl FnOnce(&mut egui::Ui)) {
    egui::CollapsingHeader::new(title)
        .default_open(true)
        .show(ui, contents);
}

pub fn clock(hours: f64) -> String {
    let minutes = (hours * 60.0).round() as u32;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Reads times like "7:30" and "7.5".
fn parse_clock(text: &str) -> Option<f64> {
    match text.split_once(':') {
        Some((hours, minutes)) => {
            let minutes: f64 = minutes.trim().parse().ok()?;
            Some(hours.trim().parse::<f64>().ok()? + minutes / 60.0)
        }
        None => text.trim().parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_shown_and_read_as_on_a_clock() {
        assert_eq!(clock(9.5), "09:30");
        assert_eq!(clock(11.9999), "12:00");
        assert_eq!(parse_clock("09:30"), Some(9.5));
        assert_eq!(parse_clock(" 7.25"), Some(7.25));
        assert_eq!(parse_clock("noon"), None);
    }
}
