# The editor

The editor shows a scene the way it is in its file, with nothing moving, and changes that file. In
the sandbox, F2 opens and closes it. It is not available in packaged games or in multiplayer.

![The list of entities on the left, the level with a selected table, and its components on the right](images/editor.jpg)

## Controls

| Input | Effect |
|-------|--------|
| Hold right mouse button | Look around. WASD flies, Q and E go down and up, left Shift is four times as fast, and the wheel changes the speed. |
| Wheel | Move forward and back |
| Middle mouse button | Move sideways |
| Click | Select. Clicking again selects the part that was hit, then what is behind it. |
| W, E, R | Tools: move, turn, scale |
| Drag a handle | Change what is selected |
| Ctrl while dragging | Change in steps, or without them if steps are switched on |
| F | Fly to the selection |
| Ctrl+D, Delete | Copy, remove |
| Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y | Undo, redo (up to 200 versions) |
| Ctrl+S | Save |
| Escape | Select nothing |

The steps are 0.25 m, 15° and 0.1 by default.

The list on the left contains all entities. The window on the right shows the components of the
selection and all of their values. New entities can be added from the prefabs of the scene.

## What happens to the file

- Only the values you change are touched. Comments, empty lines and the order stay.
- Nothing is written before you save.
- Materials and prefabs cannot be changed in the editor. Change them in a text editor, even while
  the editor is open: the scene follows, unless it has changes that are not saved yet.

In the sandbox, the level starts from the beginning if you have saved changes. Otherwise, the game
goes on where it was.

## Add it to your game

The game decides when to open the editor, and passes four calls on to it:

```rust
use l2_engine::{Engine, KeyCode, assets::LoadError, editor::Editor, egui, scene::SceneId};
use l2_engine::render::{Camera, Scene};

struct MyGame {
    level: SceneId,
    editor: Option<Editor>,
    camera: Camera,
}

impl MyGame {
    fn open_editor(&mut self, engine: &mut Engine) -> Result<(), LoadError> {
        let path = engine.files.asset("level.ron");
        let editor = Editor::open(engine, path, &self.camera)?;
        // Otherwise everything would be there twice.
        engine.unload_scene(self.level);
        self.editor = Some(editor);
        Ok(())
    }

    fn update(&mut self, engine: &mut Engine) -> Result<(), LoadError> {
        let Some(editor) = &mut self.editor else {
            if engine.input.key_just_pressed(KeyCode::F2) {
                self.open_editor(engine)?;
            }
            return Ok(());
        };
        if engine.input.key_just_pressed(KeyCode::F2) {
            // Asks first if something is not saved.
            editor.leave();
        }
        editor.update(engine);
        if editor.is_done() && let Some(editor) = self.editor.take() {
            editor.close(engine);
            self.level = engine.load_scene(engine.files.asset("level.ron"))?;
        }
        Ok(())
    }

    fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        if let Some(editor) = &mut self.editor {
            editor.ui(engine, ui);
        }
    }

    fn render(&self, _: &Engine, scene: &mut Scene) {
        scene.camera = self.editor.as_ref().map_or(self.camera, Editor::camera);
    }
}
```

- The game is paused while the editor is open. Do not run your own `update` logic then.
- `Editor::update` returns `true` if something in the scene was replaced. If your game adds things to
  entities after loading, do it again then.
- `has_changes` tells whether something is not saved, and `has_saved` whether the file has changed.
- To continue a running game afterwards, save it with `save_game` before opening the editor. See
  [`editing.rs`](../sandbox/src/editing.rs).
