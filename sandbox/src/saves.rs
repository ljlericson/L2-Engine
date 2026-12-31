//! Levels, saved games, and the screen that is shown while they are loading.

use std::{
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use l2_engine::{
    BoxError, Engine, Preload,
    files::GameFiles,
    math::{Vec3, Vec4},
    scene::{self, SceneId},
    ui::{Align, Edges, Justify, Length, Style, TextField, TextStyle, Ui, srgb},
};
use serde::{Deserialize, Serialize};

use crate::{
    Sandbox,
    debug_panel::clock,
    game_ui::{MenuPage, menu_styles, muted, percent},
};

/// What the sandbox can open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Main,
    /// The game that was going on before the level was edited, or before the sandbox was started
    /// again with new code.
    Parked,
    /// A saved game. The first one is for the keys that save and load at once.
    Saved(u8),
}

/// How many games can be saved.
const SLOTS: u8 = 4;

/// In characters.
const NAME_LENGTH: usize = 30;

impl Level {
    pub const QUICK: Self = Self::Saved(0);

    pub fn path(self, files: &GameFiles) -> PathBuf {
        match self {
            Self::Main => files.asset("main.scene.ron"),
            Self::Parked => files.user("parked.scene.ron"),
            Self::QUICK => files.user("quick.scene.ron"),
            Self::Saved(slot) => files.user(format!("game_{slot}.scene.ron")),
        }
    }

    /// Unless the player has given it another name.
    fn usual_name(self) -> String {
        match self {
            Self::Main => "the level".into(),
            Self::Parked => "the game from before".into(),
            Self::QUICK => "the quick save".into(),
            Self::Saved(slot) => format!("game {slot}"),
        }
    }
}

/// What a saved game contains apart from the scene.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    /// Since 1970, in seconds.
    saved_at: u64,
    /// Seconds.
    played: f64,
    pitch: f32,
    crouching: bool,
    /// Where the eyes are if the player flies.
    flying: Option<Vec3>,
    rounds: u32,
    next_ball: usize,
    time_of_day: f32,
    clouds: f32,
}

impl Default for Progress {
    fn default() -> Self {
        let settings = crate::Settings::default();
        Self {
            saved_at: 0,
            played: 0.0,
            pitch: 0.0,
            crouching: false,
            flying: None,
            rounds: crate::pistol::MAGAZINE,
            next_ball: 0,
            time_of_day: settings.time_of_day,
            clouds: settings.clouds.coverage,
        }
    }
}

/// A level that is about to be shown.
pub struct Opening {
    level: Level,
    preload: Preload,
}

/// What a page of the menu shows about a saved game.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    level: Level,
    /// `None` if there is nothing.
    about: Option<String>,
}

/// Where the sandbox begins.
fn first_level(engine: &Engine) -> Level {
    let continues = engine.continues() && Level::Parked.path(&engine.files).is_file();
    match continues {
        true => Level::Parked,
        false => Level::Main,
    }
}

/// Loads the scene that the sandbox begins with.
pub fn first_scene(engine: &mut Engine) -> Result<(Level, SceneId, Progress), BoxError> {
    let level = first_level(engine);
    match load(engine, level) {
        Ok((scene, progress)) => Ok((level, scene, progress)),
        // The new code may not understand what the old one has written.
        Err(error) if level != Level::Main => {
            log::warn!("starting from the beginning: {error}");
            let (scene, progress) = load(engine, Level::Main)?;
            Ok((Level::Main, scene, progress))
        }
        Err(error) => Err(error),
    }
}

fn load(engine: &mut Engine, level: Level) -> Result<(SceneId, Progress), BoxError> {
    let scene = engine.load_scene(level.path(&engine.files))?;
    match engine.scene_state::<Progress>(scene) {
        Ok(progress) => Ok((scene, progress.unwrap_or_default())),
        Err(error) => {
            engine.unload_scene(scene);
            Err(error.into())
        }
    }
}

/// Everything that the sandbox needs before it can begin.
pub fn first_files(engine: &Engine) -> [PathBuf; 4] {
    let files = &engine.files;
    [
        first_level(engine).path(files),
        files.asset("glock.glb"),
        files.asset("sounds"),
        files.asset("marks"),
    ]
}

impl Sandbox {
    pub fn name_of(&self, level: Level) -> String {
        let name = match level {
            Level::Saved(slot) => self.save_names.get(&slot).map(|name| name.trim()),
            _ => None,
        };
        let name = name.filter(|name| !name.is_empty());
        name.map_or_else(|| level.usual_name(), |name| format!("“{name}”"))
    }

    /// Replaces the scene, after a loading screen if that takes a while.
    pub fn open(&mut self, engine: &mut Engine, level: Level) {
        if engine.multiplayer.is_guest() {
            self.notify("Only the host can do this".into());
            return;
        }
        let path = level.path(&engine.files);
        if !path.is_file() {
            self.notify(format!("There is nothing in {}", self.name_of(level)));
            return;
        }
        let preload = engine.preload([path]);
        self.opening = Some(Opening { level, preload });
        self.update_opening(engine);
    }

    /// Returns whether something is still loading.
    pub fn update_opening(&mut self, engine: &mut Engine) -> bool {
        let Some(Opening { level, preload }) = &self.opening else {
            return false;
        };
        let level = *level;
        if !preload.is_finished() {
            engine.time.set_paused(true);
            self.cover = 1.0;
            return true;
        }
        match self.enter(engine, level) {
            Ok(()) => {
                self.cover = 1.0;
                self.notify(match level {
                    Level::Main => "Started from the beginning".into(),
                    Level::Parked => "The game goes on".into(),
                    _ => format!("Loaded {}", self.name_of(level)),
                });
                self.set_menu(engine, None);
            }
            Err(error) => {
                self.notify(error.to_string());
                let page = self.menu;
                self.set_menu(engine, page);
            }
        }
        // Not earlier, because this also holds the files.
        self.opening = None;
        false
    }

    fn enter(&mut self, engine: &mut Engine, level: Level) -> Result<(), BoxError> {
        let (scene, progress) = load(engine, level)?;
        // If others are there, they come along.
        engine.share_scene(scene);
        engine.unload_scene(self.scene);
        self.scene = scene;
        self.level = level;
        self.prepare_scene(engine);
        self.restore(&progress);
        Ok(())
    }

    pub fn restore(&mut self, progress: &Progress) {
        self.played = progress.played;
        self.player
            .restore(progress.pitch, progress.crouching, progress.flying);
        self.pistol.set_rounds(progress.rounds);
        self.next_ball = progress.next_ball % crate::BALLS.len();
        if self.level != Level::Main {
            self.settings.time_of_day = progress.time_of_day;
            self.settings.clouds.coverage = progress.clouds;
        }
    }

    pub fn progress(&self) -> Progress {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        Progress {
            saved_at: now.map_or(0, |now| now.as_secs()),
            played: self.played,
            pitch: self.player.pitch(),
            crouching: self.player.is_crouching(),
            flying: self.player.flying.then(|| self.player.position()),
            rounds: self.pistol.rounds(),
            next_ball: self.next_ball,
            time_of_day: self.settings.time_of_day,
            clouds: self.settings.clouds.coverage,
        }
    }

    /// Lets the game go on after it has started again with new code.
    pub fn keep(&mut self, engine: &mut Engine) -> Result<(), BoxError> {
        if engine.multiplayer.is_online() {
            return Err("others are there".into());
        }
        if self.editor.is_some() {
            return Err("the editor is open".into());
        }
        if self.opening.is_some() {
            return Err("it is still loading".into());
        }
        if self.player.dead {
            return Err("you were shot".into());
        }
        Ok(self.park(engine)?)
    }

    pub fn save(&mut self, engine: &mut Engine, level: Level) {
        if engine.multiplayer.is_online() {
            self.notify("Games with others cannot be saved".into());
            return;
        }
        if self.player.dead {
            self.notify("It is too late to save".into());
            return;
        }
        let path = level.path(&engine.files);
        match engine.save_game(self.scene, path, &self.progress()) {
            Ok(()) => self.notify(format!("Saved {}", self.name_of(level))),
            Err(error) => self.notify(error.to_string()),
        }
        self.look_at_slots(engine);
    }

    /// Finds out what there is to load.
    pub fn look_at_slots(&mut self, engine: &Engine) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs());
        let slots = (0..SLOTS).map(|slot| {
            let level = Level::Saved(slot);
            let path = level.path(&engine.files);
            let about = path
                .is_file()
                .then(|| match scene::saved_state::<Progress>(&path) {
                    Ok(progress) => {
                        let progress = progress.unwrap_or_default();
                        let minutes = (progress.played / 60.0) as u64;
                        format!(
                            "{}, {} played, {} in the game",
                            ago(now.saturating_sub(progress.saved_at)),
                            duration(minutes * 60),
                            clock(progress.time_of_day.into()),
                        )
                    }
                    Err(error) => format!("damaged: {}", error.kind),
                });
            Slot { level, about }
        });
        self.slots = slots.collect();
    }

    pub fn show_saves(&mut self, engine: &mut Engine, ui: &mut Ui) {
        let (shade, panel) = menu_styles(ui, 720.0);
        let title = TextStyle {
            size: 28.0,
            weight: 600,
            align: Align::Center,
            ..ui.theme.text
        };
        let row = Style {
            justify: Justify::SpaceBetween,
            align: Align::Center,
            ..Style::row(12.0)
        };
        let mut save = None;
        let mut load = None;
        let mut back = false;
        ui.modal(shade, |ui| {
            ui.container(panel, |ui| {
                ui.text("Saved games", title);
                for (i, Slot { level, about }) in self.slots.iter().enumerate() {
                    ui.container(row, |ui| {
                        ui.container(Style::column(2.0), |ui| {
                            match *level {
                                Level::Saved(slot) if *level != Level::QUICK => {
                                    let name = self.save_names.entry(slot).or_default();
                                    let field = TextField {
                                        placeholder: &capitalized(&level.usual_name()),
                                        max_length: NAME_LENGTH,
                                        width: 340.0.into(),
                                        ..Default::default()
                                    };
                                    ui.text_field_with(("name", slot), name, field);
                                }
                                _ => ui.label("Quick save (F5, F9)"),
                            }
                            let about = about.as_deref().unwrap_or("empty");
                            ui.text(about, muted(ui));
                        });
                        ui.container(Style::row(8.0), |ui| {
                            if ui.button_with_key(("save", i), "Save") {
                                save = Some(*level);
                            }
                            if about.is_some() && ui.button_with_key(("load", i), "Load") {
                                load = Some(*level);
                            }
                        });
                    });
                }
                ui.container(row, |ui| {
                    if ui.button("Start from the beginning") {
                        load = Some(Level::Main);
                    }
                    back = ui.button("Back");
                });
            });
        });
        if back {
            self.menu = Some(MenuPage::Main);
        }
        if let Some(level) = save {
            self.save(engine, level);
        }
        if let Some(level) = load {
            self.open(engine, level);
        }
        if back || save.is_some() || load.is_some() {
            self.play_click(engine);
        }
    }

    /// The loading screen, which fades away when the game begins.
    pub fn show_cover(&self, ui: &mut Ui) {
        let progress = self.opening.as_ref().map(|o| o.preload.progress());
        show_cover(ui, self.cover, progress);
    }
}

/// Covers everything, with an opacity from 0 to 1.
pub fn show_cover(ui: &mut Ui, opacity: f32, progress: Option<f32>) {
    if opacity <= 0.0 {
        return;
    }
    let fade = |color: Vec4| color.with_w(color.w * opacity);
    let cover = Style {
        align: Align::Center,
        justify: Justify::Center,
        background: fade(srgb(0x10141b)),
        gap: 18.0,
        ..Default::default()
    };
    let title = TextStyle {
        size: 34.0,
        weight: 600,
        color: fade(ui.theme.text.color),
        ..ui.theme.text
    };
    let note = TextStyle {
        color: fade(muted(ui).color),
        ..muted(ui)
    };
    let bar = Style {
        width: 320.0.into(),
        max_width: Length::Fraction(0.8),
        align: Align::Stretch,
        padding: Edges::symmetric(0.0, 4.0),
        ..Default::default()
    };
    ui.modal(cover, |ui| {
        if let Some(progress) = progress {
            ui.text("L2-Engine sandbox", title);
            ui.container(bar, |ui| ui.progress(progress, ui.theme.accent));
            ui.text(format!("Loading, {}", percent(progress)), note);
        }
    });
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|letter| letter.to_uppercase());
    first.into_iter().flatten().chain(letters).collect()
}

fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        _ => format!("{} ago", duration(seconds)),
    }
}

fn duration(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..3600 => (seconds / 60, "minute"),
        3600..86400 => (seconds / 3600, "hour"),
        _ => (seconds / 86400, "day"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_easy_to_read() {
        assert_eq!(ago(20), "just now");
        assert_eq!(ago(65), "1 minute ago");
        assert_eq!(ago(3 * 3600 + 59 * 60), "3 hours ago");
        assert_eq!(ago(5 * 86400), "5 days ago");
        assert_eq!(duration(0), "0 minutes");
        assert_eq!(capitalized("game 1"), "Game 1");
    }
}
