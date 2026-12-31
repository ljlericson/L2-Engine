//! Changes scene files while looking at them.
//!
//! An [`Editor`] shows a scene the way it is in its file, with nothing in it moving. Things
//! can be selected, moved, turned and scaled with the mouse, and their components changed in a
//! window. It is for whoever makes a game, so a game decides when to open one:
//!
//! ```no_run
//! # use l2_engine::{Engine, assets::LoadError, egui, editor::Editor, render::{Camera, Scene}};
//! # struct Game { editor: Option<Editor>, camera: Camera }
//! # impl Game {
//! fn open(&mut self, engine: &mut Engine) -> Result<(), LoadError> {
//!     // Unload the game's own scene before.
//!     let level = engine.files.asset("level.ron");
//!     self.editor = Some(Editor::open(engine, level, &self.camera)?);
//!     Ok(())
//! }
//!
//! fn update(&mut self, engine: &mut Engine) {
//!     if let Some(editor) = &mut self.editor {
//!         editor.update(engine);
//!         if editor.is_done() {
//!             self.editor.take().unwrap().close(engine);
//!             // Load the game's scene again.
//!         }
//!     }
//! }
//!
//! fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
//!     if let Some(editor) = &mut self.editor {
//!         editor.ui(engine, ui);
//!     }
//! }
//!
//! fn render(&self, _: &Engine, scene: &mut Scene) {
//!     scene.camera = self.editor.as_ref().map_or(self.camera, Editor::camera);
//! }
//! # }
//! ```
//!
//! # What happens to the file
//!
//! It stays the way it was written, apart from the values that were changed: comments, the
//! order of things and empty lines are still there. Nothing is written before someone saves.
//!
//! Materials and prefabs can only be changed in the file, with a text editor. The scene
//! follows such changes, unless there are others that are not saved yet.

mod document;
mod gizmo;
mod inspector;
mod syntax;

use std::{
    f32::consts::{FRAC_PI_2, TAU},
    path::{Path, PathBuf},
    time::SystemTime,
};

use egui::{Color32, Panel, RichText, ScrollArea, Stroke};
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use l2_assets::{LoadError, LoadErrorKind};
use l2_ecs::Entity;
use l2_render::{Bounds, Camera};

use crate::{
    Engine, KeyCode, MeshRenderer, ModelRenderer, MouseButton, Transform,
    animation::{BoneAttachment, CurrentPose, bone_transform},
    hierarchy::{Parent, world_transform},
    library::{absolute, read_file},
    scene::{Resources, SceneId, TransformData, format::quoted, to_degrees, vector_text},
    settings::write_file,
};
use document::{Address, Document, Item, Refusal};
use gizmo::{Change, Drag, Gizmo, Handle, Steps, Tool, View, pos};
use inspector::Names;
use syntax::Step;

/// Shows and changes a scene file. See the [module](self).
pub struct Editor {
    scene: SceneId,
    path: PathBuf,
    document: Document,
    /// What the file contains.
    saved: String,
    /// When the file was written, and seconds until looking at that again.
    written: Option<SystemTime>,
    look_in: f32,
    /// Someone was told that the file has changed, so that saving would replace that.
    warned: bool,
    undo: Vec<Version>,
    redo: Vec<Version>,
    /// The next change belongs to the last one, because the mouse is still pressed.
    continuing: bool,
    selection: Option<Address>,
    camera: Camera,
    /// In m/s.
    speed: f32,
    tool: Tool,
    /// Moves along the axes of the thing itself, rather than those of the world.
    own_axes: bool,
    /// Changes everything in steps.
    stepwise: bool,
    steps: Steps,
    /// In points, as of the latest frame.
    pointer: Option<Vec2>,
    window: Vec2,
    pressed: bool,
    drag: Option<Dragged>,
    /// Where the last click was, and how often it was repeated.
    clicks: Option<(Vec2, usize)>,
    message: Option<Message>,
    leaving: Leaving,
    has_saved: bool,
    changed: bool,
    /// The physics do not know about the latest changes yet.
    stale: bool,
    filter: String,
    /// The list has to show what was just selected.
    reveal: bool,
    /// The component that is being changed as text.
    raw: Option<Raw>,
}

/// To return to.
#[derive(Clone)]
struct Version {
    document: Document,
    selection: Option<Address>,
}

/// What the handles have grabbed, and how it was before.
struct Dragged {
    drag: Drag,
    address: Address,
    /// The transform in the file, and what it is relative to.
    transform: Transform,
    parent: Transform,
}

struct Message {
    text: String,
    is_problem: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Leaving {
    No,
    /// There are changes that are not saved.
    Asked,
    Done,
}

struct Raw {
    address: Address,
    component: String,
    text: String,
}

/// What someone did in one of the windows.
enum Action {
    Select(Address),
    Focus(Address),
    Change(Result<String, Refusal>),
    /// Components of a new entity, without its transform.
    Add(String),
    AddComponent(String),
    Duplicate,
    Delete,
    Undo,
    Redo,
    Save,
    Leave,
}

/// How often something can be undone.
const MOST_VERSIONS: usize = 200;
/// How close to an icon a click must be, in points.
const ICON: f32 = 11.0;

impl Editor {
    /// Loads a scene to edit it, seen by this camera at first. The game is paused.
    pub fn open(
        engine: &mut Engine,
        path: impl AsRef<Path>,
        camera: &Camera,
    ) -> Result<Self, LoadError> {
        let path = absolute(path.as_ref());
        let written = written_at(&path);
        let text = read_file(&path, String::from_utf8)?;
        let document = Document::new(text.clone()).ok_or_else(|| LoadError {
            path: path.clone(),
            kind: LoadErrorKind::Invalid("this is not a scene".into()),
        })?;
        let scene = engine.load_scene(&path)?;
        engine.scenes.set_edited(scene, true);
        engine.time.set_paused(true);
        engine.set_cursor_captured(false);
        Ok(Self {
            scene,
            path,
            document,
            saved: text,
            written,
            look_in: 1.0,
            warned: false,
            undo: Vec::new(),
            redo: Vec::new(),
            continuing: false,
            selection: None,
            camera: Camera {
                fov_y: 60_f32.to_radians(),
                ..*camera
            },
            speed: 5.0,
            tool: Tool::Move,
            own_axes: false,
            stepwise: false,
            steps: Steps {
                distance: 0.25,
                angle: 15.0,
                scale: 0.1,
            },
            pointer: None,
            window: Vec2::ONE,
            pressed: false,
            drag: None,
            clicks: None,
            message: None,
            leaving: Leaving::No,
            has_saved: false,
            changed: true,
            stale: true,
            filter: String::new(),
            reveal: false,
            raw: None,
        })
    }

    /// Removes everything that the editor has shown. Changes that were not saved are lost.
    pub fn close(self, engine: &mut Engine) {
        engine.set_cursor_captured(false);
        engine.unload_scene(self.scene);
        engine.physics.restart(&mut engine.world);
    }

    pub fn camera(&self) -> Camera {
        self.camera
    }

    /// Whether there is something to save.
    pub fn has_changes(&self) -> bool {
        self.document.text() != self.saved
    }

    /// Whether the file has been changed since the editor was opened.
    pub fn has_saved(&self) -> bool {
        self.has_saved
    }

    /// Asks what to do if something is not saved. After that, the editor
    /// [is done](Self::is_done).
    pub fn leave(&mut self) {
        self.leaving = match self.has_changes() {
            true => Leaving::Asked,
            false => Leaving::Done,
        };
    }

    /// Whether it is time to [`close`](Self::close) it.
    pub fn is_done(&self) -> bool {
        self.leaving == Leaving::Done
    }

    /// Moves the camera, and does what the keys and the mouse say. Runs once per frame, and
    /// returns whether anything in the scene was replaced since the last time. Then the game
    /// may have to add what is not in the file, such as things that its own components make.
    pub fn update(&mut self, engine: &mut Engine) -> bool {
        self.follow_file(engine);
        self.fly(engine);
        if self.leaving == Leaving::No {
            self.use_mouse(engine);
            self.use_keys(engine);
        }
        if self.stale && !self.pressed {
            self.stale = false;
            engine.physics.restart(&mut engine.world);
        }
        std::mem::take(&mut self.changed)
    }

    fn view(&self) -> View {
        View {
            camera: self.camera,
            size: self.window,
        }
    }

    fn fly(&mut self, engine: &mut Engine) {
        const SENSITIVITY: f32 = 0.0022;
        let looks = engine.input.mouse_down(MouseButton::Right);
        if engine.input.mouse_just_pressed(MouseButton::Right) && self.drag.is_none() {
            engine.set_cursor_captured(true);
        } else if engine.cursor_captured() && !looks {
            engine.set_cursor_captured(false);
        }
        let input = &engine.input;
        let scroll = input.scroll();
        let camera = &mut self.camera;
        if !engine.cursor_captured() {
            let forward = camera.rotation * Vec3::NEG_Z;
            camera.position += forward * scroll * self.speed * 0.2;
            if input.mouse_down(MouseButton::Middle) {
                let motion = input.mouse_motion() * self.speed * 0.002;
                camera.position += camera.rotation * Vec3::new(-motion.x, motion.y, 0.0);
            }
            return;
        }
        self.speed = (self.speed * 1.15_f32.powf(scroll)).clamp(0.3, 100.0);
        let (yaw, pitch, _) = camera.rotation.to_euler(EulerRot::YXZ);
        let motion = input.mouse_motion() * SENSITIVITY;
        let limit = FRAC_PI_2 - 0.01;
        let yaw = (yaw - motion.x).rem_euclid(TAU);
        let pitch = (pitch - motion.y).clamp(-limit, limit);
        camera.rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0);
        let way = Vec3::new(
            input.axis(KeyCode::KeyA, KeyCode::KeyD),
            0.0,
            input.axis(KeyCode::KeyW, KeyCode::KeyS),
        );
        let up = Vec3::Y * input.axis(KeyCode::KeyQ, KeyCode::KeyE);
        let fast = if input.key_down(KeyCode::ShiftLeft) {
            4.0
        } else {
            1.0
        };
        let way = (camera.rotation * way + up).clamp_length_max(1.0);
        camera.position += way * self.speed * fast * engine.time.delta().min(0.1);
    }

    fn use_keys(&mut self, engine: &mut Engine) {
        if engine.cursor_captured() || self.drag.is_some() {
            return;
        }
        let input = &engine.input;
        let pressed = |key| input.key_just_pressed(key);
        let shift = input.key_down(KeyCode::ShiftLeft) || input.key_down(KeyCode::ShiftRight);
        let action = if is_control_down(engine) {
            if pressed(KeyCode::KeyS) {
                Action::Save
            } else if pressed(KeyCode::KeyZ) && !shift {
                Action::Undo
            } else if pressed(KeyCode::KeyZ) || pressed(KeyCode::KeyY) {
                Action::Redo
            } else if pressed(KeyCode::KeyD) {
                Action::Duplicate
            } else {
                return;
            }
        } else if pressed(KeyCode::Delete) {
            Action::Delete
        } else if pressed(KeyCode::Escape) {
            self.selection = None;
            return;
        } else if pressed(KeyCode::KeyF) {
            match &self.selection {
                Some(address) => Action::Focus(address.clone()),
                None => return,
            }
        } else {
            for (key, tool) in [
                (KeyCode::KeyW, Tool::Move),
                (KeyCode::KeyE, Tool::Turn),
                (KeyCode::KeyR, Tool::Scale),
            ] {
                if pressed(key) {
                    self.tool = tool;
                }
            }
            return;
        };
        self.act(engine, action);
    }

    fn use_mouse(&mut self, engine: &mut Engine) {
        if !engine.input.mouse_down(MouseButton::Left) {
            self.drag = None;
        }
        if engine.cursor_captured() {
            return;
        }
        let Some(pointer) = self.pointer else {
            return;
        };
        if engine.input.mouse_just_pressed(MouseButton::Left) {
            self.drag = self.grab(engine, pointer);
            if self.drag.is_none() {
                self.pick(engine, pointer);
            }
        }
        let Some(dragged) = &self.drag else {
            return;
        };
        let stepwise = self.stepwise != is_control_down(engine);
        let steps = stepwise.then_some(self.steps);
        let change = dragged.drag.change(&self.view(), pointer, steps);
        if let Some(change) = change {
            let (address, new) = (dragged.address.clone(), dragged.changed(change));
            self.set_transform(engine, &address, &new);
        }
    }

    fn grab(&self, engine: &Engine, pointer: Vec2) -> Option<Dragged> {
        let gizmo = self.gizmo(engine)?;
        let view = self.view();
        let handle = gizmo.handle_at(&view, pointer)?;
        let address = self.selection.clone()?;
        let entity = self.entity(engine, &address)?;
        Some(Dragged {
            drag: Drag::new(gizmo, handle, &view, pointer)?,
            transform: self.transform(engine, &address),
            parent: parent_place(engine, entity),
            address,
        })
    }

    /// The handles around what is selected.
    fn gizmo(&self, engine: &Engine) -> Option<Gizmo> {
        let address = self.selection.as_ref()?;
        let parent = parent_place(engine, self.entity(engine, address)?);
        let place = parent * self.transform(engine, address);
        // Things can only be scaled along their own axes.
        let own_axes = self.own_axes || self.tool == Tool::Scale;
        Some(Gizmo {
            tool: self.tool,
            place: place.translation,
            axes: if own_axes {
                place.rotation
            } else {
                Quat::IDENTITY
            },
        })
    }

    /// What the file says, whatever the game may have done with it.
    fn transform(&self, engine: &Engine, address: &[usize]) -> Transform {
        let components = engine.scenes.components(self.scene, address);
        let transform = components.iter().find(|(name, _)| name == "transform");
        let transform = transform.and_then(|(_, text)| TransformData::read(text));
        transform.map(Transform::from).unwrap_or_default()
    }

    /// Changes only the parts of the transform that are different.
    fn set_transform(&mut self, engine: &mut Engine, address: &[usize], new: &Transform) {
        let old = self.transform(engine, address);
        let known = self.document.find(address);
        let mut text = known
            .and_then(|item| item.component("transform"))
            .unwrap_or("()")
            .to_owned();
        let complete = TransformData::from(old).complete();
        let round = |v: Vec3, steps: f32| (v * steps).round() / steps;
        let same = |a: Vec3, b: Vec3| a.abs_diff_eq(b, 1e-5);
        let mut set = |field: &str, value: String| {
            let path = [Step::Field(field.into())];
            if let Some(new) = syntax::set_part(&text, &complete, &path, &value) {
                text = new;
            }
        };
        if !same(old.translation, new.translation) {
            set("translation", vector_text(round(new.translation, 1000.0)));
        }
        if old.rotation.angle_between(new.rotation) > 1e-5 {
            let degrees = round(to_degrees(new.rotation), 100.0);
            set("rotation", vector_text(degrees));
        }
        if !same(old.scale, new.scale) {
            set("scale", vector_text(round(new.scale, 1000.0)));
        }
        let changed = self.document.set_component(address, "transform", &text);
        self.change(engine, changed);
    }

    fn entity(&self, engine: &Engine, address: &[usize]) -> Option<Entity> {
        let entities = engine.scenes.entities(self.scene);
        let (_, entity) = entities.into_iter().find(|(known, _)| known == address)?;
        Some(entity)
    }

    /// Selects what is at this place. Clicking there again selects the part of it that was
    /// hit, then what is behind it, and so on.
    fn pick(&mut self, engine: &Engine, pointer: Vec2) {
        let entities = engine.scenes.entities(self.scene);
        let view = self.view();
        let ray = view.ray(pointer);
        let mut hits: Vec<(f32, Address)> = Vec::new();
        for (address, entity) in &entities {
            let distances = boxes(engine, *entity).into_iter();
            let distances = distances.filter_map(|(place, bounds)| ray.enter(bounds, place));
            let distances = distances.map(|(distance, _)| distance);
            if let Some(nearest) = distances.min_by(f32::total_cmp) {
                hits.push((nearest, address.clone()));
            }
        }
        for (address, place) in icons(engine, &entities) {
            let near = |at: &Vec2| at.distance(pointer) <= ICON;
            if view.project(place).is_some_and(|at| near(&at)) {
                // These are easy to miss, so they come first.
                hits.push((-1.0 / place.distance(ray.origin).max(1e-3), address));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut found: Vec<Address> = Vec::new();
        for (_, address) in hits {
            for target in [address[..1].to_vec(), address] {
                if !found.contains(&target) {
                    found.push(target);
                }
            }
        }
        let again = match self.clicks {
            Some((place, count)) if place.distance(pointer) < 4.0 => count + 1,
            _ => 0,
        };
        self.clicks = Some((pointer, again));
        self.selection = match found.is_empty() {
            true => None,
            false => Some(found.swap_remove(again % found.len())),
        };
        self.reveal = true;
    }

    fn act(&mut self, engine: &mut Engine, action: Action) {
        let selection = self.selection.clone();
        match action {
            Action::Select(address) => self.selection = Some(address),
            Action::Focus(address) => {
                self.focus(engine, &address);
                self.selection = Some(address);
            }
            Action::Change(text) => {
                self.change(engine, text);
            }
            Action::Add(components) => self.add(engine, &components),
            Action::AddComponent(name) => self.add_component(engine, &name),
            Action::Duplicate => {
                let Some(address) = selection else {
                    return;
                };
                let (text, copy) = match self.document.duplicate(&address) {
                    Ok((text, copy)) => (Ok(text), copy),
                    Err(refusal) => (Err(refusal), address),
                };
                if self.change(engine, text) {
                    self.selection = Some(copy);
                    self.reveal = true;
                    self.say("This is the copy. Move it away from the original");
                }
            }
            Action::Delete => {
                let Some(address) = selection else {
                    return;
                };
                let text = self.document.delete(&address);
                if self.change(engine, text) {
                    self.selection = None;
                }
            }
            Action::Undo => self.go_back(engine, true),
            Action::Redo => self.go_back(engine, false),
            Action::Save => {
                self.save(engine);
            }
            Action::Leave => self.leave(),
        }
    }

    /// Shows a new version of the file. Returns whether that was possible.
    fn change(&mut self, engine: &mut Engine, text: Result<String, Refusal>) -> bool {
        let result = text.and_then(|text| self.try_change(engine, text));
        match result {
            Ok(()) => self.message = None,
            Err(problem) => {
                let mut letters = problem.chars();
                let first = letters.next().map(|letter| letter.to_uppercase());
                self.message = Some(Message {
                    text: first.into_iter().flatten().chain(letters).collect(),
                    is_problem: true,
                });
                return false;
            }
        }
        true
    }

    fn try_change(&mut self, engine: &mut Engine, text: String) -> Result<(), Refusal> {
        if text == self.document.text() {
            return Ok(());
        }
        let document = Document::new(text).ok_or("this cannot be written in a file")?;
        self.show(engine, document.text())?;
        let old = Version {
            document: std::mem::replace(&mut self.document, document),
            selection: self.selection.clone(),
        };
        if !self.continuing {
            self.undo.push(old);
            if self.undo.len() > MOST_VERSIONS {
                self.undo.remove(0);
            }
        }
        self.continuing = self.pressed;
        self.redo.clear();
        Ok(())
    }

    /// Makes the scene look like the text. Nothing changes if there is something wrong with
    /// it.
    fn show(&mut self, engine: &mut Engine, text: &str) -> Result<(), Refusal> {
        let resources = Resources {
            library: &mut engine.library,
            renderer: &mut engine.renderer,
        };
        let updated = engine
            .scenes
            .update(self.scene, text, &mut engine.world, resources);
        updated.map_err(|error| error.kind.to_string())?;
        self.changed = true;
        self.stale = true;
        Ok(())
    }

    fn go_back(&mut self, engine: &mut Engine, undo: bool) {
        let from = if undo { &mut self.undo } else { &mut self.redo };
        let Some(version) = from.pop() else {
            return;
        };
        if let Err(problem) = self.show(engine, version.document.text()) {
            // Another file may have changed meanwhile.
            self.message = Some(Message {
                text: problem,
                is_problem: true,
            });
            return;
        }
        let old = Version {
            document: std::mem::replace(&mut self.document, version.document),
            selection: std::mem::replace(&mut self.selection, version.selection),
        };
        let to = if undo { &mut self.redo } else { &mut self.undo };
        to.push(old);
        self.continuing = false;
        self.message = None;
        self.forget_missing();
    }

    /// Clears the selection if it does not exist anymore.
    fn forget_missing(&mut self) {
        let selection = self.selection.take();
        self.selection = selection.filter(|address| self.document.find(address).is_some());
    }

    fn say(&mut self, text: impl Into<String>) {
        self.message = Some(Message {
            text: text.into(),
            is_problem: false,
        });
    }

    /// Returns whether everything is in the file now.
    fn save(&mut self, engine: &mut Engine) -> bool {
        let current = read_file(&self.path, String::from_utf8).ok();
        if current.is_some_and(|current| current != self.saved) && !self.warned {
            self.warned = true;
            self.message = Some(Message {
                text: "Another program has changed the file. Save again to replace that".into(),
                is_problem: true,
            });
            return false;
        }
        if let Err(error) = write_file(&self.path, self.document.text()) {
            self.message = Some(Message {
                text: format!("Could not save {}: {error}", self.path.display()),
                is_problem: true,
            });
            return false;
        }
        // The scene looks like that already.
        engine.library.watcher.ignore_change(&self.path);
        self.has_saved |= self.has_changes();
        self.saved = self.document.text().to_owned();
        self.written = written_at(&self.path);
        self.warned = false;
        self.say("Saved");
        true
    }

    /// Shows what another program has written, unless something here is not saved.
    fn follow_file(&mut self, engine: &mut Engine) {
        self.look_in -= engine.time.delta();
        if self.look_in > 0.0 || self.pressed {
            return;
        }
        self.look_in = 1.0;
        let written = written_at(&self.path);
        if written == self.written {
            return;
        }
        self.written = written;
        let Ok(text) = read_file(&self.path, String::from_utf8) else {
            return;
        };
        if text == self.saved {
            return;
        }
        if self.has_changes() {
            self.message = Some(Message {
                text: "Another program has changed the file. That is not shown, because there \
                       are changes here that are not saved"
                    .into(),
                is_problem: true,
            });
            return;
        }
        if self.change(engine, Ok(text.clone())) {
            self.saved = text;
            self.has_saved = true;
            self.forget_missing();
            self.say("Another program has changed the file");
        }
    }

    /// Adds something where the camera looks.
    fn add(&mut self, engine: &mut Engine, components: &str) {
        let (place, side) = self.place_ahead(engine);
        let transform = |place: Vec3| {
            let place = vector_text((place * 1000.0).round() / 1000.0);
            format!("(translation: {place})")
        };
        let entity = format!("({components}, transform: {})", transform(place));
        let text = self.document.add_entity(&entity);
        if !self.change(engine, text) {
            return;
        }
        let address = vec![self.document.items().len() - 1];
        self.selection = Some(address.clone());
        self.reveal = true;
        // It should stand there, rather than be halfway in the ground.
        let entities = engine.scenes.entities(self.scene);
        let own = entities.iter().filter(|(known, _)| known[..1] == address);
        let corners = own.flat_map(|(_, entity)| corners(engine, *entity));
        let depth = corners.map(|corner| (place - corner).dot(side));
        let depth = depth.max_by(f32::total_cmp).unwrap_or(0.0);
        if depth.abs() > 1e-3 {
            let place = transform(place + side * depth);
            let text = self.document.set_component(&address, "transform", &place);
            // This is still the same change.
            self.continuing = true;
            self.change(engine, text);
            self.continuing = self.pressed;
        }
    }

    /// What is in the middle of the window, and the direction of the surface there.
    fn place_ahead(&self, engine: &Engine) -> (Vec3, Vec3) {
        /// In meters.
        const FARTHEST: f32 = 40.0;
        let ray = self.view().ray(self.window / 2.0);
        let ground = Bounds {
            min: Vec3::new(-1e4, 0.0, -1e4),
            max: Vec3::new(1e4, 0.0, 1e4),
        };
        let entities = engine.scenes.entities(self.scene);
        let boxes = entities
            .iter()
            .flat_map(|(_, entity)| boxes(engine, *entity))
            .chain([(Mat4::IDENTITY, ground)]);
        let hits = boxes.filter_map(|(place, bounds)| ray.enter(bounds, place));
        let nearest = hits.min_by(|a, b| a.0.total_cmp(&b.0));
        match nearest.filter(|(distance, _)| *distance < FARTHEST) {
            Some((distance, side)) => (ray.at(distance), side),
            None => (ray.at(5.0), Vec3::Y),
        }
    }

    fn add_component(&mut self, engine: &mut Engine, name: &str) {
        let Some(address) = self.selection.clone() else {
            return;
        };
        let mut problem = None;
        for value in self.samples(name) {
            let text = self.document.set_component(&address, name, &value);
            match text.and_then(|text| self.try_change(engine, text)) {
                Ok(()) => {
                    self.message = None;
                    return;
                }
                Err(error) => problem = problem.or(Some(error)),
            }
        }
        let problem = problem.unwrap_or_default();
        self.message = Some(Message {
            text: format!("Add `{name}` to the file by hand, as there is no example: {problem}"),
            is_problem: true,
        });
    }

    /// Values to begin with, the best one first.
    fn samples(&self, component: &str) -> Vec<String> {
        let material = self.document.materials().into_iter().next();
        let mut samples = Vec::new();
        match component {
            "mesh" => samples.extend(material.map(|name| cube(&name))),
            "light" => samples.push("(color: (20, 16, 11), radius: 0.05)".into()),
            _ => {}
        }
        samples.push("()".into());
        // Whatever others in the scene have.
        let mut items = self.document.items();
        while let Some(item) = items.pop() {
            samples.extend(item.component(component).map(str::to_owned));
            items.extend(self.document.children(&item));
        }
        samples.truncate(12);
        samples
    }

    /// Goes to where something can be seen well.
    fn focus(&mut self, engine: &Engine, address: &[usize]) {
        let entities = engine.scenes.entities(self.scene);
        let own = entities
            .iter()
            .filter(|(known, _)| known.starts_with(address));
        let bounds = Bounds::around(own.flat_map(|(_, entity)| corners(engine, *entity)));
        let place = || {
            let place = world_transform(&engine.world, self.entity(engine, address)?)?;
            Some((place.translation, 0.5))
        };
        let bounds = bounds.map(|bounds| (bounds.center(), bounds.size().length() / 2.0));
        if let Some((center, radius)) = bounds.or_else(place) {
            let back = self.camera.rotation * Vec3::Z;
            self.camera.position = center + back * (radius.min(50.0) * 2.4 + 0.5);
        }
    }

    /// Shows the windows, and the handles on top of the scene. Call this in
    /// [`Game::debug_ui`](crate::Game::debug_ui).
    pub fn ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        let screen = ui.ctx().content_rect();
        self.window = Vec2::new(screen.width(), screen.height());
        let pointer = ui.ctx().pointer_latest_pos();
        self.pointer = pointer.map(|at| Vec2::new(at.x, at.y));
        self.pressed = ui.ctx().input(|input| input.pointer.any_down());
        self.continuing &= self.pressed;

        // Below the windows.
        self.paint(engine, ui.painter());
        let mut actions = Vec::new();
        Panel::top("editor tools").show(ui, |ui| self.show_tools(ui, &mut actions));
        Panel::bottom("editor messages").show(ui, |ui| self.show_message(engine, ui));
        Panel::left("editor entities")
            .default_size(210.0)
            .show(ui, |ui| self.show_entities(ui, &mut actions));
        Panel::right("editor components")
            .default_size(330.0)
            .show(ui, |ui| self.show_components(engine, ui, &mut actions));
        if self.leaving == Leaving::Asked {
            self.ask(engine, ui.ctx());
        }
        for action in actions {
            self.act(engine, action);
        }
    }

    fn paint(&self, engine: &Engine, painter: &egui::Painter) {
        const SELECTED: Color32 = Color32::from_rgb(255, 170, 40);
        let view = self.view();
        let entities = engine.scenes.entities(self.scene);
        for (address, place) in icons(engine, &entities) {
            let Some(at) = view.project(place) else {
                continue;
            };
            let is_selected = self.selection.as_ref() == Some(&address);
            let color = if is_selected {
                SELECTED
            } else {
                Color32::WHITE
            };
            painter.circle_filled(pos(at), 6.0, Color32::from_black_alpha(150));
            painter.circle_stroke(pos(at), 6.0, Stroke::new(1.5, color));
            if place.distance(self.camera.position) < 15.0
                && let Some(item) = self.document.find(&address)
            {
                let font = egui::FontId::proportional(12.0);
                let beside = pos(at + Vec2::new(10.0, 0.0));
                let shadow = Color32::from_black_alpha(200);
                let align = egui::Align2::LEFT_CENTER;
                let below = beside + egui::vec2(1.0, 1.0);
                painter.text(below, align, item.title(), font.clone(), shadow);
                painter.text(beside, align, item.title(), font, color);
            }
        }
        let Some(selection) = &self.selection else {
            return;
        };
        let own = entities
            .iter()
            .filter(|(address, _)| address.starts_with(selection));
        for (place, bounds) in own.flat_map(|(_, entity)| boxes(engine, *entity)) {
            let corners = box_corners(bounds).map(|corner| place.transform_point3(corner));
            for (a, b) in BOX_EDGES {
                if let Some(line) = view.project_line(corners[a], corners[b]) {
                    painter.line_segment(line.map(pos), Stroke::new(1.2, SELECTED));
                }
            }
        }
        if let Some(gizmo) = self.gizmo(engine)
            && !engine.cursor_captured()
        {
            let grabbed = self.drag.as_ref().map(|dragged| dragged.drag.handle);
            let near = || gizmo.handle_at(&view, self.pointer?);
            let marked: Option<Handle> = grabbed.or_else(near);
            gizmo.paint(&view, painter, marked);
        }
    }

    fn show_tools(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal_wrapped(|ui| {
            let save = ui.add_enabled(self.has_changes(), egui::Button::new("Save"));
            if save.on_hover_text("Ctrl+S").clicked() {
                actions.push(Action::Save);
            }
            for (name, keys, versions, action) in [
                ("Undo", "Ctrl+Z", &self.undo, Action::Undo),
                ("Redo", "Ctrl+Shift+Z", &self.redo, Action::Redo),
            ] {
                let button = ui.add_enabled(!versions.is_empty(), egui::Button::new(name));
                if button.on_hover_text(keys).clicked() {
                    actions.push(action);
                }
            }
            ui.separator();
            for (tool, name, key) in [
                (Tool::Move, "Move", "W"),
                (Tool::Turn, "Turn", "E"),
                (Tool::Scale, "Scale", "R"),
            ] {
                ui.selectable_value(&mut self.tool, tool, name)
                    .on_hover_text(key);
            }
            ui.checkbox(&mut self.own_axes, "Own axes")
                .on_hover_text("Moves and turns along the axes of the thing, not of the world");
            ui.checkbox(&mut self.stepwise, "Steps")
                .on_hover_text("Hold Ctrl for the opposite");
            if self.stepwise {
                let Steps {
                    distance,
                    angle,
                    scale,
                } = &mut self.steps;
                for (value, suffix, range) in [
                    (distance, " m", 0.01..=10.0),
                    (angle, "°", 1.0..=90.0),
                    (scale, "×", 0.01..=1.0),
                ] {
                    let drag = egui::DragValue::new(value).speed(0.01);
                    ui.add(drag.suffix(suffix).range(range));
                }
            }
            ui.separator();
            ui.menu_button("Add", |ui| self.show_additions(ui, actions));
            let selected = self.selection.is_some();
            let copy = ui.add_enabled(selected, egui::Button::new("Copy"));
            if copy.on_hover_text("Ctrl+D").clicked() {
                actions.push(Action::Duplicate);
            }
            let delete = ui.add_enabled(selected, egui::Button::new("Delete"));
            if delete.on_hover_text("Delete").clicked() {
                actions.push(Action::Delete);
            }
            ui.separator();
            if ui.button("Leave").clicked() {
                actions.push(Action::Leave);
            }
        });
    }

    fn show_additions(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let mut add = |ui: &mut egui::Ui, name: &str, components: String| {
            if ui.button(name).clicked() {
                actions.push(Action::Add(components));
                ui.close();
            }
        };
        let material = self.document.materials().into_iter().next();
        ScrollArea::vertical().max_height(500.0).show(ui, |ui| {
            for prefab in self.document.prefabs() {
                add(ui, &prefab, format!("prefab: {}", quoted(&prefab)));
            }
            ui.separator();
            if let Some(material) = &material {
                add(
                    ui,
                    "Cube",
                    format!("mesh: {}, collider: ()", cube(material)),
                );
            }
            let light = "light: (color: (20, 16, 11), radius: 0.05)";
            add(ui, "Light", light.into());
            add(ui, "Empty entity", "name: \"new\"".into());
        });
    }

    fn show_message(&self, engine: &Engine, ui: &mut egui::Ui) {
        const HELP: &str = "Right mouse button: look around, and fly with WASD, Q, E and Shift  ·  \
                            Click: select, click again for parts and what is behind  ·  \
                            W move, E turn, R scale  ·  F go there";
        // Other files that this scene needs may be broken.
        for error in engine.reload_errors() {
            inspector::problem(ui, error);
        }
        match &self.message {
            Some(message) if message.is_problem => inspector::problem(ui, &message.text),
            Some(message) => {
                ui.label(&message.text);
            }
            None => {
                ui.label(quiet(HELP));
            }
        }
    }

    fn show_entities(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let search = egui::TextEdit::singleline(&mut self.filter).hint_text("Search");
        ui.add(search.desired_width(f32::INFINITY));
        let filter = self.filter.to_lowercase();
        ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            for (i, item) in self.document.items().iter().enumerate() {
                self.show_entity(ui, item, &mut vec![i], &filter, actions);
            }
        });
        self.reveal = false;
    }

    fn show_entity(
        &self,
        ui: &mut egui::Ui,
        item: &Item,
        address: &mut Address,
        filter: &str,
        actions: &mut Vec<Action>,
    ) {
        let title = item.title();
        let children = self.document.children(item);
        let matches = title.to_lowercase().contains(filter);
        let has_match = |item: &Item| item.title().to_lowercase().contains(filter);
        if !matches && !children.iter().any(has_match) {
            return;
        }
        let is_selected = self.selection.as_ref() == Some(address);
        let show = |ui: &mut egui::Ui| {
            let title = match (item.inherited, item.name(), item.prefab()) {
                (true, ..) => quiet(title),
                (_, Some(_), Some(prefab)) => RichText::new(format!("{title} ({prefab})")),
                _ => RichText::new(title),
            };
            let label = ui.selectable_label(is_selected, title);
            if is_selected && self.reveal {
                label.scroll_to_me(Some(egui::Align::Center));
            }
            if label.double_clicked() {
                actions.push(Action::Focus(address.clone()));
            } else if label.clicked() {
                actions.push(Action::Select(address.clone()));
            }
        };
        if children.is_empty() {
            show(ui);
            return;
        }
        let id = ui.make_persistent_id(&*address);
        let mut state =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
        let selection = self.selection.as_ref();
        if selection
            .is_some_and(|selected| selected.len() > address.len() && selected.starts_with(address))
        {
            state.set_open(true);
        }
        let header = state.show_header(ui, |ui| show(ui));
        header.body(|ui| {
            for (i, child) in children.iter().enumerate() {
                address.push(i);
                self.show_entity(ui, child, address, "", actions);
                address.pop();
            }
        });
    }

    fn show_components(&mut self, engine: &Engine, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let Some(address) = self.selection.clone() else {
            ui.label(quiet("Nothing is selected"));
            return;
        };
        let Some(item) = self.document.find(&address) else {
            return;
        };
        let materials = self.document.materials();
        let names = Names {
            materials: &materials,
        };
        let mut raw = self.raw.take().filter(|raw| raw.address == address);
        ui.push_id(&address, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                let name = item.name().unwrap_or_default();
                if let Some(new) = inspector::line(ui, &name) {
                    let document = &self.document;
                    actions.push(Action::Change(match new.trim() {
                        "" => document.remove_component(&address, "name"),
                        new => document.set_component(&address, "name", &quoted(new)),
                    }));
                }
            });
            if let Some(prefab) = item.prefab() {
                ui.label(quiet(format!("Made from the prefab “{prefab}”")));
            }
            if item.inherited {
                ui.label(quiet("Belongs to the prefab of its parent"));
            }
            let values = engine.scenes.components(self.scene, &address);
            let order: Vec<_> = engine.scenes.component_names().collect();
            ui.menu_button("Add component", |ui| {
                ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    let missing = order.iter().filter(|name| {
                        **name != "name" && values.iter().all(|(known, _)| known != *name)
                    });
                    for name in missing {
                        if ui.button(name.replace('_', " ")).clicked() {
                            actions.push(Action::AddComponent((*name).to_owned()));
                            ui.close();
                        }
                    }
                });
            });
            ui.separator();
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for name in order.iter().filter(|name| **name != "name") {
                    let Some((_, value)) = values.iter().find(|(known, _)| known == name) else {
                        continue;
                    };
                    let title = RichText::new(name.replace('_', " "));
                    // Only this entity has it like that.
                    let title = if item.owns(name) {
                        title.strong()
                    } else {
                        title
                    };
                    egui::CollapsingHeader::new(title)
                        .id_salt(name)
                        .default_open(matches!(*name, "transform" | "light" | "mesh"))
                        .show(ui, |ui| {
                            let change =
                                self.show_component(ui, &item, name, value, &mut raw, &names);
                            let change = change.map(|value| match value {
                                Some(value) => self.document.set_component(&address, name, &value),
                                None => self.document.remove_component(&address, name),
                            });
                            actions.extend(change.map(Action::Change));
                        });
                }
            });
        });
        if let Some(raw) = &mut raw {
            raw.address = address;
        }
        self.raw = raw;
    }

    /// Returns the new text of the component, or `Some(None)` to remove it.
    fn show_component(
        &self,
        ui: &mut egui::Ui,
        item: &Item,
        name: &str,
        value: &str,
        raw: &mut Option<Raw>,
        names: &Names,
    ) -> Option<Option<String>> {
        let written = item.component(name)?;
        let mut change = None;
        ui.horizontal(|ui| {
            let is_open = raw.as_ref().is_some_and(|raw| raw.component == name);
            if ui.selectable_label(is_open, "As text").clicked() {
                *raw = (!is_open).then(|| Raw {
                    address: self.selection.clone().unwrap_or_default(),
                    component: name.to_owned(),
                    text: written.to_owned(),
                });
            }
            let action = match (item.owns(name), item.inherits(name)) {
                (true, true) => "Like the prefab",
                (true, false) => "Remove",
                (false, _) => {
                    ui.label(quiet("from the prefab"));
                    return;
                }
            };
            if ui.button(action).clicked() {
                change = Some(None);
            }
        });
        if let Some(raw) = raw.as_mut().filter(|raw| raw.component == name) {
            let edit = egui::TextEdit::multiline(&mut raw.text).code_editor();
            ui.add(edit.desired_width(f32::INFINITY).desired_rows(3));
            if ui.button("Apply").clicked() {
                change = Some(Some(raw.text.trim().to_owned()));
            }
            return change;
        }
        let transform = match name {
            // The text leaves out what is as usual.
            "transform" => TransformData::read(value).map(|data| data.complete()),
            _ => None,
        };
        let complete = transform.as_deref().unwrap_or(value);
        if let Some((path, new)) = inspector::show_value(ui, complete, names)
            && let Some(new) = syntax::set_part(written, complete, &path, &new)
        {
            change = Some(Some(new));
        }
        change
    }

    fn ask(&mut self, engine: &mut Engine, context: &egui::Context) {
        egui::Window::new("There are changes that are not saved")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Save and leave").clicked() {
                        self.leaving = match self.save(engine) {
                            true => Leaving::Done,
                            false => Leaving::No,
                        };
                    }
                    if ui.button("Leave without saving").clicked() {
                        self.leaving = Leaving::Done;
                    }
                    if ui.button("Stay").clicked() {
                        self.leaving = Leaving::No;
                    }
                });
            });
    }
}

impl Dragged {
    /// Where the thing is now, relative to its parent.
    fn changed(&self, change: Change) -> Transform {
        let mut new = self.transform;
        let mut place = self.parent * self.transform;
        match change {
            Change::Move(way) => {
                place.translation += way;
                new.translation = place.relative_to(&self.parent).translation;
            }
            Change::Turn(turn) => {
                place.rotation = (turn * place.rotation).normalize();
                new.rotation = place.relative_to(&self.parent).rotation;
            }
            Change::Scale(factors) => new.scale *= factors,
        }
        new
    }
}

/// Less important than the rest.
fn quiet(text: impl Into<String>) -> RichText {
    RichText::new(text).color(Color32::from_gray(150))
}

fn is_control_down(engine: &Engine) -> bool {
    engine.input.key_down(KeyCode::ControlLeft) || engine.input.key_down(KeyCode::ControlRight)
}

fn written_at(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|data| data.modified()).ok()
}

fn cube(material: &str) -> String {
    format!("(shape: Cube(size: 1), material: {})", quoted(material))
}

/// What the transform of an entity is relative to.
fn parent_place(engine: &Engine, entity: Entity) -> Transform {
    let world = &engine.world;
    let Some(parent) = world.get::<Parent>(entity).map(|parent| parent.0) else {
        return Transform::default();
    };
    let bone = world.get::<BoneAttachment>(entity);
    let bone = bone.and_then(|bone| bone_transform(world, parent, &bone.0));
    let place = bone.or_else(|| world_transform(world, parent));
    place.unwrap_or_default()
}

/// The boxes around everything that can be seen of an entity, and where they are.
fn boxes(engine: &Engine, entity: Entity) -> Vec<(Mat4, Bounds)> {
    let world = &engine.world;
    let mut found = Vec::new();
    let Some(place) = world_transform(world, entity).map(|place| place.matrix()) else {
        return found;
    };
    if let Some(mesh) = world.get::<MeshRenderer>(entity) {
        let bounds = engine.renderer.mesh_bounds(mesh.mesh);
        found.extend(bounds.map(|bounds| (place, bounds)));
    }
    if let Some(model) = world.get::<ModelRenderer>(entity) {
        let contents = model.0.contents();
        let mut has_skin = false;
        for part in contents.parts.iter() {
            has_skin |= part.skin.is_some();
            let bounds = engine.renderer.mesh_bounds(part.mesh);
            let bounds = bounds.filter(|_| part.skin.is_none());
            found.extend(bounds.map(|bounds| (place * part.transform, bounds)));
        }
        if has_skin {
            // Its surface follows the bones.
            let pose = world.get::<CurrentPose>(entity);
            let bones = pose
                .as_ref()
                .map_or(&contents.rest[..], |pose| pose.bones());
            let bones = bones.iter().zip(&contents.rest);
            let points = contents.surface.iter().zip(bones);
            let points = points.flat_map(|(points, (bone, rest))| {
                let moved = *bone * rest.inverse();
                points
                    .iter()
                    .map(move |point| moved.transform_point3(*point))
            });
            found.extend(Bounds::around(points).map(|bounds| (place, bounds)));
        }
    }
    found
}

fn corners(engine: &Engine, entity: Entity) -> Vec<Vec3> {
    let boxes = boxes(engine, entity).into_iter();
    boxes
        .flat_map(|(place, bounds)| {
            box_corners(bounds).map(|corner| place.transform_point3(corner))
        })
        .collect()
}

/// The first bit of the index tells which side along X, the next one along Y, and the last
/// one along Z.
fn box_corners(bounds: Bounds) -> [Vec3; 8] {
    std::array::from_fn(|i| {
        let side = |axis: usize| match i >> axis & 1 {
            0 => bounds.min[axis],
            _ => bounds.max[axis],
        };
        Vec3::new(side(0), side(1), side(2))
    })
}

const BOX_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

/// Where to show that something is there of which nothing can be seen.
fn icons(engine: &Engine, entities: &[(Address, Entity)]) -> Vec<(Address, Vec3)> {
    let visible: std::collections::BTreeSet<usize> = entities
        .iter()
        .filter(|(_, entity)| !boxes(engine, *entity).is_empty())
        .map(|(address, _)| address[0])
        .collect();
    let hidden = entities
        .iter()
        .filter(|(address, _)| address.len() == 1 && !visible.contains(&address[0]));
    hidden
        .filter_map(|(address, entity)| {
            let place = world_transform(&engine.world, *entity)?;
            Some((address.clone(), place.translation))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::format::parse_part;

    #[test]
    fn things_in_other_things_follow_the_pointer() {
        let view = View {
            camera: Camera {
                position: Vec3::Z * 10.0,
                ..Default::default()
            },
            size: Vec2::new(1000.0, 1000.0),
        };
        let parent = Transform {
            translation: Vec3::new(1.0, 0.0, 0.0),
            rotation: Quat::from_rotation_z(FRAC_PI_2),
            scale: Vec3::splat(2.0),
        };
        let transform = Transform::from_translation(Vec3::new(0.5, 0.0, 0.0));
        let gizmo = Gizmo {
            tool: Tool::Move,
            place: (parent * transform).translation,
            axes: Quat::IDENTITY,
        };
        let at = view.project(gizmo.place).unwrap();
        let dragged = Dragged {
            drag: Drag::new(gizmo, Handle::Center, &view, at).unwrap(),
            address: vec![0, 0],
            transform,
            parent,
        };
        // One meter up in the world is half as much along X here.
        let new = dragged.changed(Change::Move(Vec3::Y));
        assert!(new.translation.distance(Vec3::X) < 1e-5, "{new:?}");
        let turn = Quat::from_rotation_x(0.5);
        let new = dragged.changed(Change::Turn(turn));
        let place = parent * new;
        assert!(place.rotation.angle_between(turn * parent.rotation) < 1e-3);
        assert_eq!(new.translation, transform.translation);
        let new = dragged.changed(Change::Scale(Vec3::new(2.0, 1.0, 1.0)));
        assert_eq!(new.scale, Vec3::new(2.0, 1.0, 1.0));
    }

    #[test]
    fn edges_connect_neighbors() {
        let corners = box_corners(Bounds {
            min: Vec3::ZERO,
            max: Vec3::ONE,
        });
        for (a, b) in BOX_EDGES {
            assert_eq!(corners[a].distance(corners[b]), 1.0);
        }
    }

    #[test]
    fn transforms_are_completed() {
        let data = TransformData::read("(rotation: (0, 180, 0), scale: 2)").unwrap();
        let complete = "(translation: (0, 0, 0), rotation: (0, 180, 0), scale: (2, 2, 2))";
        assert_eq!(data.complete(), complete);
        assert!(parse_part::<TransformData>(complete, complete).is_ok());
        assert!(TransformData::read("(size: 2)").is_none());
    }
}
