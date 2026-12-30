//! A window with settings to play with.

use l2_engine::{
    Engine, Light, ModelRenderer,
    animation::Animator,
    egui::{self, Slider},
    math::Vec3,
    render::Clouds,
};

use crate::{Level, Sandbox, bullets, systems};

pub struct Settings {
    pub panel_open: bool,
    /// In hours. The sun rises at 6 and sets at 18.
    pub time_of_day: f32,
    pub show_clouds: bool,
    pub clouds: Clouds,
    pub haze: f32,
    pub exposure: f32,
    pub bloom: f32,
    pub lamps: LampSettings,
    pub people: PeopleSettings,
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
            gravity: -9.81,
        }
    }
}

/// Averages the time between frames, so that it can be read.
#[derive(Default)]
pub struct FrameTime(f32);

impl FrameTime {
    pub fn add(&mut self, delta: f32) {
        // Reaches a new value in about half a second.
        let amount = if self.0 == 0.0 {
            1.0
        } else {
            1.0 - (-delta * 5.0).exp()
        };
        self.0 += (delta - self.0) * amount;
    }

    fn describe(&self) -> String {
        let fps = 1.0 / self.0.max(f32::MIN_POSITIVE);
        format!("{:.1} ms per frame ({fps:.0} FPS)", self.0 * 1000.0)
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
        engine.physics.gravity = Vec3::Y * self.settings.gravity;
    }

    fn panel_contents(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        let lights = engine.world.query::<&Light>().iter().count();
        ui.label(self.frame_time.describe());
        ui.label(format!("{lights} point lights"));
        ui.label(format!("{} sounds", engine.audio.playing()));

        let settings = &mut self.settings;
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
        section(ui, "Physics", |ui| {
            ui.add(Slider::new(&mut self.settings.gravity, -20.0..=5.0).text("Gravity (m/s²)"));
            ui.horizontal(|ui| {
                if ui.button("Throw crate").clicked() {
                    self.throw_crate(engine);
                }
                if ui.button("Throw glowing ball").clicked() {
                    self.throw_ball(engine);
                }
            });
        });
        section(ui, "People", |ui| {
            let people = &mut self.settings.people;
            // At 0, they cannot even stand.
            ui.add(Slider::new(&mut people.strength, 0.0..=2.0).text("Strength"));
            ui.checkbox(&mut people.unconscious, "Unconscious");
            if ui.button("Heal everyone").clicked() {
                people.unconscious = false;
                bullets::heal(&mut engine.world, people.strength);
            }
        });
        show_exhibit_clips(engine, ui);
        section(ui, "Scene", |ui| {
            // Changes to this file show up right away.
            ui.label(self.level.name());
            ui.horizontal(|ui| {
                if ui.button("Save (F5)").clicked() {
                    self.save(engine);
                }
                if ui.button("Load (F9)").clicked() {
                    self.open(engine, Level::Saved);
                }
                if ui.button("Start over").clicked() {
                    self.open(engine, Level::Main);
                }
            });
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Reset").clicked() {
                self.settings = Settings {
                    panel_open: true,
                    ..Default::default()
                };
            }
            ui.weak("F1 hides this window");
        });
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
