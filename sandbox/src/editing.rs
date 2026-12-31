//! Switches between playing and changing the level.

use l2_engine::{Engine, KeyCode, editor::Editor, scene::SaveError};

use crate::{Sandbox, saves::Level, update_lamps};

impl Sandbox {
    /// Shows the level the way it is in its file, and remembers how the game was.
    pub fn open_editor(&mut self, engine: &mut Engine) {
        if engine.multiplayer.is_online() {
            self.notify("The level cannot be changed while others are there".into());
            return;
        }
        if !self.player.dead
            && let Err(error) = self.park(engine)
        {
            self.notify(error.to_string());
            return;
        }
        let level = Level::Main.path(&engine.files);
        match Editor::open(engine, level, &self.player.camera()) {
            Ok(editor) => {
                engine.unload_scene(self.scene);
                self.pistol.hide(engine);
                self.menu = None;
                self.cover = 0.0;
                self.editor = Some(editor);
            }
            Err(error) => self.notify(error.to_string()),
        }
    }

    /// Keeps the game to go on with it later.
    pub fn park(&self, engine: &mut Engine) -> Result<(), SaveError> {
        let path = Level::Parked.path(&engine.files);
        engine.save_game(self.scene, path, &self.progress())
    }

    /// Returns whether the level is being edited.
    pub fn update_editor(&mut self, engine: &mut Engine) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if engine.input.key_just_pressed(KeyCode::F2) {
            editor.leave();
        }
        if editor.update(engine) {
            // The file only says how they are used, not how bright they are.
            update_lamps(engine, &self.settings.lamps);
        }
        if editor.is_done()
            && let Some(editor) = self.editor.take()
        {
            // Try out what is new. If there is nothing, the game goes on where it was.
            let level = match editor.has_saved() || self.player.dead {
                true => Level::Main,
                false => Level::Parked,
            };
            editor.close(engine);
            self.open(engine, level);
        }
        true
    }
}
