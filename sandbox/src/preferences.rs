//! What the player has chosen in the menu, which is the same the next time.

use std::{collections::BTreeMap, path::PathBuf};

use l2_engine::{
    AutoResolution, Engine, audio::Group, controls::Controls, files::GameFiles, render::Quality,
    settings,
};
use serde::{Deserialize, Serialize};

use crate::{Sandbox, actions::PlayerAction};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    fullscreen: bool,
    graphics: Graphics,
    /// Whether to draw fewer pixels to keep the frame rate.
    auto_resolution: bool,
    frame_rate: f32,
    interface_size: f32,
    volume: f32,
    music_volume: f32,
    rumble: bool,
    view: ViewPreferences,
    controls: Controls<PlayerAction>,
    /// What the player calls the saved games, by their numbers.
    save_names: BTreeMap<u8, String>,
    /// What others call the player.
    player_name: String,
    /// Of the host whom the player has joined last.
    address: String,
    friendly_fire: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPreferences {
    /// Multiplies how far the mouse turns the view.
    pub mouse_speed: f32,
    pub stick_speed: f32,
    /// Whether pulling back looks up.
    pub inverted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Graphics {
    /// What suits the GPU, which may be a different one the next time.
    Automatic,
    Low,
    Medium,
    High,
    Custom(Quality),
}

impl Default for Preferences {
    fn default() -> Self {
        let auto = AutoResolution::default();
        Self {
            fullscreen: false,
            graphics: Graphics::Automatic,
            auto_resolution: auto.enabled,
            frame_rate: auto.frame_rate,
            interface_size: 1.0,
            volume: 1.0,
            music_volume: 0.36,
            rumble: true,
            view: ViewPreferences::default(),
            controls: Controls::default(),
            save_names: BTreeMap::new(),
            player_name: String::new(),
            address: String::new(),
            friendly_fire: true,
        }
    }
}

impl Default for ViewPreferences {
    fn default() -> Self {
        Self {
            mouse_speed: 1.0,
            stick_speed: 1.0,
            inverted: false,
        }
    }
}

fn path(files: &GameFiles) -> PathBuf {
    files.user("settings.ron")
}

/// Whether the window should cover the whole screen from the start.
pub fn starts_in_fullscreen(files: &GameFiles) -> bool {
    // If there is a problem, it is reported when the rest is loaded.
    let saved = settings::load::<Preferences>(path(files));
    saved.is_ok_and(|saved| saved.is_some_and(|saved| saved.fullscreen))
}

impl Sandbox {
    pub fn load_preferences(&mut self, engine: &mut Engine) {
        self.saved = settings::load(path(&engine.files))
            .unwrap_or_else(|error| {
                self.notify(error.to_string());
                None
            })
            .unwrap_or_default();
        let saved = &self.saved;
        engine.set_fullscreen(saved.fullscreen);
        match saved.graphics {
            Graphics::Automatic => {}
            Graphics::Low => engine.renderer.set_quality(Quality::LOW),
            Graphics::Medium => engine.renderer.set_quality(Quality::MEDIUM),
            Graphics::High => engine.renderer.set_quality(Quality::HIGH),
            Graphics::Custom(quality) => engine.renderer.set_quality(quality),
        }
        engine.auto_resolution.enabled = saved.auto_resolution;
        engine.auto_resolution.frame_rate = saved.frame_rate.clamp(10.0, 500.0);
        // Someone may have edited the file, and still has to be able to use the menu.
        engine.ui_scale = saved.interface_size.clamp(0.5, 2.0);
        engine.audio.set_master_volume(saved.volume.clamp(0.0, 1.0));
        let music = saved.music_volume.clamp(0.0, 1.0);
        engine.audio.set_group_volume(Group::Music, music);
        engine.gamepads.rumble_strength = f32::from(saved.rumble);
        self.view = saved.view;
        self.controls = saved.controls.clone();
        self.save_names = saved.save_names.clone();
        self.online.name = saved.player_name.clone();
        self.online.address = saved.address.clone();
        self.bullets.friendly_fire = saved.friendly_fire;
    }

    fn preferences(&self, engine: &Engine) -> Preferences {
        let quality = engine.renderer.quality();
        let mut save_names = self.save_names.clone();
        save_names.retain(|_, name| !name.is_empty());
        Preferences {
            fullscreen: engine.fullscreen(),
            graphics: match quality {
                _ if quality == self.usual_quality => Graphics::Automatic,
                Quality::LOW => Graphics::Low,
                Quality::MEDIUM => Graphics::Medium,
                Quality::HIGH => Graphics::High,
                _ => Graphics::Custom(quality),
            },
            auto_resolution: engine.auto_resolution.enabled,
            frame_rate: engine.auto_resolution.frame_rate,
            interface_size: engine.ui_scale,
            volume: engine.audio.master_volume(),
            music_volume: engine.audio.group_volume(Group::Music),
            rumble: engine.gamepads.rumble_strength > 0.0,
            view: self.view,
            controls: self.controls.clone(),
            save_names,
            player_name: self.online.name.clone(),
            address: self.online.address.clone(),
            friendly_fire: self.bullets.friendly_fire,
        }
    }

    /// Saves changes soon after they were made. Runs once per frame.
    pub fn update_preferences(&mut self, engine: &Engine) {
        self.save_in -= engine.time.delta();
        // Not all the time while someone moves a slider.
        if self.save_in <= 0.0 {
            self.save_in = 1.0;
            self.save_preferences(engine);
        }
    }

    pub fn save_preferences(&mut self, engine: &Engine) {
        let current = self.preferences(engine);
        if current != self.saved {
            if let Err(error) = settings::save(path(&engine.files), &current) {
                self.notify(error.to_string());
            }
            // If it failed, trying again would most likely not help.
            self.saved = current;
        }
    }
}
