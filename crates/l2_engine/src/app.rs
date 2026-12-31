use std::{
    collections::BTreeMap,
    error::Error,
    mem,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use glam::Vec2;
use l2_assets::LoadError;
use l2_audio::{Audio, Group, Music, Sound};
use l2_ecs::{Bundle, Entity, World};
use l2_render::{
    Acquired, ColorSpace, GpuContext, GpuError, Quality, Renderer, Sampling, Scene, TextureHandle,
    WindowSurface, wgpu,
};
use l2_ui::{Font, Interface, Theme, Ui};
use serde::{Serialize, de::DeserializeOwned};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    window::{CursorGrabMode, Fullscreen, Window, WindowId},
};

use crate::{
    Acoustics, AutoResolution, Gamepads, Input, InputDevice, Model, Time,
    animation::Animations,
    components::{self, Drawn},
    crash,
    effects::Effects,
    files::GameFiles,
    gui::Gui,
    hierarchy,
    library::{Library, absolute, read_file},
    live::{self, AnyGame, Change, Code, Live, State},
    loading::Preload,
    multiplayer::{Multiplayer, Parts},
    navigation::Navigation,
    physics::{Geometry, Physics},
    profiler::{self, Profiler, scope},
    ragdoll::Feet,
    rope_meshes::RopeMeshes,
    scene::{Resources, SaveError, SceneComponent, SceneId, Scenes, format},
    senses::Noises,
    sound::SoundSources,
    ui_input::{self, GamepadNavigation, Keyboard},
};

/// Any error, for games to report why they could not start.
pub type BoxError = Box<dyn Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("event loop failed: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),
    #[error("could not create the window: {0}")]
    CreateWindow(#[from] winit::error::OsError),
    #[error(transparent)]
    Gpu(#[from] GpuError),
    /// Returned by [`Game::new`], or passed to [`Engine::fail`].
    #[error(transparent)]
    Game(BoxError),
}

#[derive(Clone, Debug)]
pub struct WindowConfig {
    pub title: String,
    /// The version of the game, for [crash reports](crate::crash). Usually
    /// `env!("CARGO_PKG_VERSION")`.
    pub version: String,
    /// Initial size in logical (DPI-independent) pixels.
    pub size: (u32, u32),
    /// Whether it covers the whole screen at first. See [`Engine::set_fullscreen`].
    pub fullscreen: bool,
    pub files: GameFiles,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "L2-Engine".into(),
            version: String::new(),
            size: (1280, 720),
            fullscreen: false,
            files: GameFiles::default(),
        }
    }
}

/// A game run by the engine. Each frame calls `fixed_update` zero or more
/// times, each followed by a [`physics`](crate::physics) step, then `update`,
/// `ui` and `render` once.
pub trait Game: Sized + 'static {
    /// Makes the game's components [known](Engine::register_component). This runs before
    /// `new`, and again whenever [the code is replaced](mod@crate::live).
    fn register(_engine: &mut Engine) {}

    /// Loads resources and creates the initial state.
    fn new(engine: &mut Engine) -> Result<Self, BoxError>;

    /// Advances the game by [`Time::fixed_delta`]. Put forces and game rules here
    /// so they behave the same at any frame rate.
    fn fixed_update(&mut self, _engine: &mut Engine) {}

    /// Runs once per frame. Read input and move the camera here.
    fn update(&mut self, _engine: &mut Engine) {}

    /// Describes the menus and information on top of the scene; see
    /// [`l2_ui`](crate::ui). This runs once per frame, after `update`.
    ///
    /// Clicks on them do not show up in [`Engine::input`], and no keys do while the player
    /// writes into a [text field](Ui::text_field).
    fn ui(&mut self, _engine: &mut Engine, _ui: &mut Ui) {}

    /// Shows windows and widgets for development on top of the game, using
    /// [`egui`]. This runs after `ui`, usually once per frame, though egui may
    /// repeat it to settle the layout.
    ///
    /// Keys and clicks meant for these widgets do not show up in [`Engine::input`].
    /// `ui` covers the whole window; to open a smaller one inside it, pass
    /// `ui.ctx()` to [`egui::Window::show`].
    fn debug_ui(&mut self, _engine: &mut Engine, _ui: &mut egui::Ui) {}

    /// Sets up the camera and lighting, which otherwise keep their values from
    /// the previous frame. Entities with a [`MeshRenderer`](crate::MeshRenderer),
    /// [`ModelRenderer`](crate::ModelRenderer) or [`Light`](crate::Light) are
    /// already in the scene, and those with a [`ViewModel`](crate::ViewModel) follow
    /// once the camera is known. Anything else can be added, such as flat shapes on
    /// the [`Canvas`](l2_render::Canvas).
    ///
    /// Sounds are heard from where the camera is.
    fn render(&self, engine: &Engine, scene: &mut Scene);

    /// Saves what is going on, because the game has to start again with new code; see
    /// [`live`](mod@crate::live). In `new`, [`Engine::continues`] then tells to go on with it.
    ///
    /// In case of an error, the game goes on with the old code, shows the error, and tries
    /// again a moment later. By default, the game starts from the beginning.
    fn keep(&mut self, _engine: &mut Engine) -> Result<(), BoxError> {
        Ok(())
    }
}

/// The engine services available to a game.
pub struct Engine {
    /// Where the game's files are.
    pub files: GameFiles,
    pub world: World,
    pub physics: Physics,
    pub navigation: Navigation,
    pub noises: Noises,
    pub input: Input,
    pub gamepads: Gamepads,
    pub time: Time,
    /// Its [quality](Renderer::quality) starts with what [fits the GPU](Quality::for_gpu).
    pub renderer: Renderer,
    pub auto_resolution: AutoResolution,
    pub audio: Audio,
    pub acoustics: Acoustics,
    pub effects: Effects,
    pub profiler: Profiler,
    pub multiplayer: Multiplayer,
    /// Makes the user interface larger, in addition to the
    /// [`scale_factor`](Self::scale_factor).
    pub ui_scale: f32,
    pub(crate) library: Library,
    pub(crate) scenes: Scenes,
    reloaded: Vec<PathBuf>,
    /// By file.
    reload_errors: BTreeMap<PathBuf, String>,
    pub(crate) interface: Interface,
    /// Text for the clipboard.
    copied: Option<String>,
    pub(crate) window: Arc<Window>,
    /// What was asked for, until the window has done it.
    wants_fullscreen: Option<bool>,
    pub(crate) cursor_captured: bool,
    exit: bool,
    failure: Option<BoxError>,
    /// `None` if the code stays the same.
    live: Option<Live>,
    has_new_code: bool,
}

impl Engine {
    /// Closes the game at the end of this frame.
    pub fn exit(&mut self) {
        self.exit = true;
    }

    /// Closes the game at the end of this frame because of an error that [`run`] will
    /// return.
    pub fn fail(&mut self, error: impl Into<BoxError>) {
        self.failure = Some(error.into());
    }

    /// Whether the window covers the whole screen, or is about to. Players can also change
    /// this without the game, with a shortcut of their desktop.
    pub fn fullscreen(&self) -> bool {
        let actual = || self.window.fullscreen().is_some();
        self.wants_fullscreen.unwrap_or_else(actual)
    }

    /// Covers the whole screen that the window is on, or turns it into a window again. The
    /// screen keeps its resolution. To draw fewer pixels than it has, change the
    /// [quality](l2_render::Quality::resolution).
    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        if fullscreen != self.fullscreen() {
            self.wants_fullscreen = Some(fullscreen);
            self.window.set_fullscreen(borderless(fullscreen));
        }
    }

    /// Starts to load files on other threads, while the game goes on, for example with a
    /// loading screen. Loading them in the usual way is quick after that.
    ///
    /// `paths` can be models, images, sounds, directories that contain such files, and
    /// [scenes](crate::scene), whose own files are loaded.
    ///
    /// ```no_run
    /// # fn example(engine: &mut l2_engine::Engine) -> Result<(), l2_engine::BoxError> {
    /// let level = engine.files.asset("level.ron");
    /// let preload = engine.preload([&level]);
    /// // In every frame, until it is finished:
    /// if preload.is_finished() {
    ///     engine.load_scene(level)?;
    /// } else {
    ///     println!("{:.0} %", preload.progress() * 100.0);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn preload(&mut self, paths: impl IntoIterator<Item = impl AsRef<Path>>) -> Preload {
        let paths: Vec<_> = paths.into_iter().map(|p| p.as_ref().to_owned()).collect();
        self.library.preload(&paths)
    }

    /// Loads a glTF model (`.gltf` or `.glb`) and uploads it. Loading the same file
    /// again returns the same model; this is true for textures and sounds as well.
    ///
    /// Relative paths start at the current directory. The game is blocked while
    /// loading; see [`preload`](Self::preload).
    pub fn load_model(&mut self, path: impl AsRef<Path>) -> Result<Model, LoadError> {
        self.library.model(path.as_ref(), &mut self.renderer)
    }

    /// Loads the triangles of a glTF model for a [`Collider`](crate::physics::Collider).
    pub fn load_geometry(&mut self, path: impl AsRef<Path>) -> Result<Geometry, LoadError> {
        self.library.geometry(path.as_ref(), &self.renderer)
    }

    /// Loads a PNG or JPEG image and uploads it.
    pub fn load_texture(
        &mut self,
        path: impl AsRef<Path>,
        color_space: ColorSpace,
        sampling: Sampling,
    ) -> Result<TextureHandle, LoadError> {
        self.library
            .texture(path.as_ref(), color_space, sampling, &mut self.renderer)
    }

    /// Loads a TrueType or OpenType font for the user interface. Load each weight of
    /// a family from its own file; all of them give the same font.
    pub fn load_font(&mut self, path: impl AsRef<Path>) -> Result<Font, LoadError> {
        read_file(path.as_ref(), |data| {
            let font = self.interface.add_font(data);
            font.ok_or("this is not a font")
        })
    }

    /// Loads a sound effect from a WAV, Ogg Vorbis, FLAC or MP3 file.
    pub fn load_sound(&mut self, path: impl AsRef<Path>) -> Result<Sound, LoadError> {
        self.library.sound(path.as_ref())
    }

    /// Loads music from an Ogg Vorbis, FLAC, MP3 or WAV file.
    pub fn load_music(&self, path: impl AsRef<Path>) -> Result<Music, LoadError> {
        read_file(path.as_ref(), Music::decode)
    }

    /// Lets [scene files](crate::scene) contain a component of the game, under the
    /// given name. Do this before loading them.
    ///
    /// # Panics
    ///
    /// If another component already has that name.
    pub fn register_component<T: SceneComponent>(&mut self, name: &str) {
        self.scenes.register::<T>(name);
    }

    /// Spawns the entities in a [scene file](crate::scene). If anything is wrong with
    /// it, nothing is spawned.
    pub fn load_scene(&mut self, path: impl AsRef<Path>) -> Result<SceneId, LoadError> {
        let resources = Resources {
            library: &mut self.library,
            renderer: &mut self.renderer,
        };
        self.scenes.load(path.as_ref(), &mut self.world, resources)
    }

    /// Despawns all entities that came from a scene, including those spawned from its
    /// prefabs.
    pub fn unload_scene(&mut self, scene: SceneId) {
        if let Some(path) = self.scenes.unload(scene, &mut self.world) {
            self.reload_errors.remove(&path);
        }
    }

    /// Writes a scene to a file, with everything the way it is right now. Missing
    /// directories are created.
    ///
    /// The file contains the entities that came from the scene, including those
    /// spawned from its prefabs, and what was [added](Self::add_to_scene) to it. Of their
    /// components, it has those that are [registered](Self::register_component).
    pub fn save_scene(&mut self, scene: SceneId, path: impl AsRef<Path>) -> Result<(), SaveError> {
        let resources = Resources {
            library: &mut self.library,
            renderer: &mut self.renderer,
        };
        self.scenes
            .save(scene, path.as_ref(), None, &self.world, resources)
    }

    /// Like [`save_scene`](Self::save_scene), together with whatever else the game has to
    /// remember, such as where the player looks. Get it back with
    /// [`scene_state`](Self::scene_state) after loading the file like any other scene.
    pub fn save_game<T: Serialize>(
        &mut self,
        scene: SceneId,
        path: impl AsRef<Path>,
        state: &T,
    ) -> Result<(), SaveError> {
        let path = path.as_ref();
        let state = format::to_text(state).map_err(|error| SaveError {
            path: path.to_owned(),
            error: std::io::Error::other(error),
        })?;
        let resources = Resources {
            library: &mut self.library,
            renderer: &mut self.renderer,
        };
        self.scenes
            .save(scene, path, Some(state), &self.world, resources)
    }

    /// What was given to [`save_game`](Self::save_game). `None` if the scene's file is not a
    /// saved game.
    pub fn scene_state<T: DeserializeOwned>(&self, scene: SceneId) -> Result<Option<T>, LoadError> {
        self.scenes.state(scene)
    }

    /// Makes an entity that the game has spawned a part of a scene. It will be saved with
    /// it, and disappear when the scene is unloaded.
    pub fn add_to_scene(&mut self, entity: Entity, scene: SceneId) {
        self.scenes.add(entity, scene, &mut self.world);
    }

    /// Spawns an entity with the components of a scene's prefab and those in `bundle`,
    /// which take precedence.
    ///
    /// Returns `None` and logs an error if the scene does not have the prefab.
    pub fn spawn_prefab(
        &mut self,
        scene: SceneId,
        name: &str,
        bundle: impl Bundle,
    ) -> Option<Entity> {
        let entity = self
            .scenes
            .spawn_prefab(scene, name, bundle, &mut self.world);
        if entity.is_none() {
            log::error!("the scene has no prefab `{name}`");
        }
        entity
    }

    /// Whether to load scenes, models, textures and sounds again when their files
    /// change. By default, only debug builds do this.
    ///
    /// Whoever uses them sees the new version, without having to do anything. Music and
    /// fonts are not reloaded.
    pub fn set_live_reload(&mut self, enabled: bool) {
        self.library.watcher.set_paused(!enabled);
    }

    /// The files that were reloaded in this frame.
    pub fn reloaded(&self) -> &[PathBuf] {
        &self.reloaded
    }

    /// Why files that have changed could not be reloaded. Each problem stays here until
    /// it is fixed. Meanwhile, the previous version is used.
    pub fn reload_errors(&self) -> impl Iterator<Item = &str> {
        self.reload_errors.values().map(String::as_str)
    }

    /// Loads files again that have changed.
    fn reload_changed(&mut self) {
        self.reloaded.clear();
        let changed = self.library.watcher.take_changed();
        if changed.is_empty() {
            return;
        }
        for path in &changed {
            let result = self.library.reload(path, &mut self.renderer);
            if let Some(result) = result.map(|used| used.then_some(())).transpose() {
                self.finish_reload(path, result);
            }
        }
        // These may need the files above.
        for (scene, path) in self.scenes.affected(&changed) {
            let resources = Resources {
                library: &mut self.library,
                renderer: &mut self.renderer,
            };
            let result = self.scenes.reload(scene, &mut self.world, resources);
            self.finish_reload(&path, result);
        }
    }

    fn finish_reload(&mut self, path: &Path, result: Result<(), LoadError>) {
        match result {
            Ok(()) => {
                log::info!("reloaded {}", path.display());
                self.reload_errors.remove(path);
                self.reloaded.push(path.to_owned());
            }
            Err(error) => {
                log::error!("{error}");
                self.reload_errors
                    .insert(path.to_owned(), error.to_string());
            }
        }
    }

    /// Whether new code is being built. See [`live`](mod@crate::live).
    pub fn is_building(&self) -> bool {
        self.live.as_ref().is_some_and(Live::is_building)
    }

    /// Whether the code of the game was replaced in this frame. See [`live`](mod@crate::live).
    pub fn has_new_code(&self) -> bool {
        self.has_new_code
    }

    /// Whether the game has just started again with new code, after it has
    /// [kept](Game::keep) what was going on.
    pub fn continues(&self) -> bool {
        self.live.is_some() && std::env::var_os(live::CONTINUES).is_some()
    }

    /// Shows how long frames take and what for, in a window for development. The details need
    /// the [profiler](Self::profiler) to be enabled.
    pub fn show_profiler(&self, ui: &mut egui::Ui) {
        self.profiler.show(ui, self.renderer.stats());
    }

    /// Puts a text into the clipboard.
    pub fn copy_text(&mut self, text: impl Into<String>) {
        self.copied = Some(text.into());
    }

    /// Changes the look of the user interface's widgets.
    pub fn set_ui_theme(&mut self, theme: Theme) {
        self.interface.theme = theme;
    }

    /// Size of the window's contents in pixels.
    pub fn window_size(&self) -> Vec2 {
        let size = self.window.inner_size();
        Vec2::new(size.width as f32, size.height as f32)
    }

    /// How much larger to draw text and symbols on this screen, for example 2 if
    /// its pixels are very small.
    pub fn scale_factor(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    /// Whether [`set_cursor_captured`](Self::set_cursor_captured) is in effect.
    pub fn cursor_captured(&self) -> bool {
        self.cursor_captured
    }

    /// Hides the cursor and keeps it in the window, for mouse look.
    pub fn set_cursor_captured(&mut self, captured: bool) {
        self.cursor_captured = captured;
        if captured {
            self.interface.pointer_left();
        }
        let result = if captured {
            // Not every platform supports both modes.
            self.window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined))
        } else {
            self.window.set_cursor_grab(CursorGrabMode::None)
        };
        if let Err(error) = result {
            log::warn!("could not change cursor capture: {error}");
        }
        self.show_cursor();
    }

    /// The cursor is only in the way while playing with a gamepad.
    fn show_cursor(&self) {
        let mouse = self.input.device() == InputDevice::KeyboardAndMouse;
        self.window
            .set_cursor_visible(mouse && !self.cursor_captured);
    }

    /// Multiplayer, and what it changes.
    fn multiplayer(&mut self) -> (&mut Multiplayer, Parts<'_>) {
        let parts = Parts {
            world: &mut self.world,
            physics: &mut self.physics,
            scenes: &mut self.scenes,
            resources: Resources {
                library: &mut self.library,
                renderer: &mut self.renderer,
            },
        };
        (&mut self.multiplayer, parts)
    }

    fn update_gamepads(&mut self, navigation: &mut GamepadNavigation, delta: Duration) {
        let Self {
            gamepads,
            input,
            interface,
            ..
        } = self;
        navigation.update(interface, delta.as_secs_f32());
        gamepads.update(input, |binding, state| {
            navigation.button(interface, binding, state)
        });
        if input.device() == InputDevice::Gamepad {
            interface.pointer_left();
            interface.select_any();
        }
    }
}

/// Opens a window and runs the game until it exits.
///
/// Writes a [report](crate::crash) if the game crashes or returns an error.
pub fn run<G: Game>(config: WindowConfig) -> Result<(), EngineError> {
    crash::watch(&config.files, &config.title, &config.version);
    let result = run_watched(config, Code::of::<G>());
    if let Err(error) = &result {
        crash::report_error(error);
    }
    crash::finish();
    result
}

fn run_watched(config: WindowConfig, code: Code) -> Result<(), EngineError> {
    let event_loop = EventLoop::new()?;
    let mut app = App {
        config,
        code,
        running: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

/// Adapts [`Game`] to winit, which only allows creating windows once its event
/// loop is running.
struct App {
    config: WindowConfig,
    code: Code,
    running: Option<Running>,
    error: Option<EngineError>,
}

struct Running {
    game: Box<dyn AnyGame>,
    engine: Engine,
    gui: Gui,
    keyboard: Keyboard,
    gamepad_navigation: GamepadNavigation,
    /// For which the cursor was shown or hidden.
    device: InputDevice,
    animations: Animations,
    feet: Feet,
    sound_sources: SoundSources,
    ropes: RopeMeshes,
    scene: Scene,
    /// `None` only while being recreated.
    surface: Option<WindowSurface>,
    gpu: GpuContext,
    last_frame: Instant,
}

impl App {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: EngineError) {
        self.error = Some(error);
        event_loop.exit();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        match Running::new(event_loop, &self.config, self.code) {
            Ok(running) => self.running = Some(running),
            Err(error) => self.fail(event_loop, error),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(running) = &mut self.running else {
            return;
        };
        let engine = &mut running.engine;
        // Whatever is pressed now is meant for `Input::listen`.
        let listening = engine.input.is_listening();
        let consumed = running
            .gui
            .window_event(&engine.window, &event, engine.cursor_captured);
        let consumed = listening
            || ui_input::window_event(
                &mut engine.interface,
                &event,
                &mut running.keyboard,
                !engine.cursor_captured,
                consumed,
                || running.gui.clipboard_text(),
            )
            || consumed;
        engine.input.window_event(&event, consumed && !listening);
        match event {
            WindowEvent::Focused(false) => running.gamepad_navigation.stop(),
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(surface) = &mut running.surface {
                    surface.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = running.frame() {
                    self.fail(event_loop, error);
                } else if let Some(error) = running.engine.failure.take() {
                    self.fail(event_loop, EngineError::Game(error));
                } else if running.engine.exit {
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let (Some(running), DeviceEvent::MouseMotion { delta: (x, y) }) =
            (&mut self.running, event)
        {
            let delta = Vec2::new(x as f32, y as f32);
            running.engine.input.add_mouse_motion(delta);
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // Release GPU resources and the window while the connection to the
        // display server is still open; some drivers crash otherwise.
        self.running = None;
    }
}

/// The game while there is none.
struct Nothing;

impl Game for Nothing {
    fn new(_: &mut Engine) -> Result<Self, BoxError> {
        Ok(Self)
    }

    fn render(&self, _: &Engine, _: &mut Scene) {}
}

/// Other modes would change the resolution of the screen, which takes long, and Wayland does
/// not have them.
fn borderless(fullscreen: bool) -> Option<Fullscreen> {
    fullscreen.then_some(Fullscreen::Borderless(None))
}

impl Running {
    fn new(
        event_loop: &ActiveEventLoop,
        config: &WindowConfig,
        code: Code,
    ) -> Result<Self, EngineError> {
        let attributes = Window::default_attributes()
            .with_title(&config.title)
            .with_inner_size(LogicalSize::new(config.size.0, config.size.1))
            .with_fullscreen(borderless(config.fullscreen));
        let window = Arc::new(event_loop.create_window(attributes)?);

        let instance = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
            event_loop.owned_display_handle(),
        ));
        let (gpu, surface) =
            GpuContext::for_window(instance, window.clone(), window.inner_size().into())?;
        let info = gpu.adapter.get_info();
        let about = [&info.name, &info.driver, &info.driver_info].map(|s| s.trim());
        crash::note("GPU", format!("{}, {:?}", about.join(", "), info.backend));

        let mut renderer = Renderer::new(&gpu, surface.format());
        renderer.set_quality(Quality::for_gpu(&gpu));
        let mut library = Library::default();
        library.assets = absolute(&config.files.asset(""));
        let mut engine = Engine {
            files: config.files.clone(),
            world: World::new(),
            physics: Physics::new(),
            navigation: Navigation::default(),
            noises: Noises::default(),
            input: Input::default(),
            gamepads: Gamepads::new(),
            time: Time::new(),
            renderer,
            auto_resolution: AutoResolution::default(),
            audio: Audio::new(),
            acoustics: Acoustics::default(),
            effects: Effects::default(),
            profiler: Profiler::default(),
            multiplayer: Multiplayer::new(format!("{} {}", config.title, config.version)),
            ui_scale: 1.0,
            library,
            scenes: Scenes::default(),
            reloaded: Vec::new(),
            reload_errors: BTreeMap::new(),
            interface: Interface::new(),
            copied: None,
            window,
            wants_fullscreen: None,
            cursor_captured: false,
            exit: false,
            failure: None,
            live: Live::connect(),
            has_new_code: false,
        };
        engine.set_live_reload(cfg!(debug_assertions));
        let gui = Gui::new(&engine.window, &engine.renderer);
        let game = code.start(&mut engine).map_err(EngineError::Game)?;
        engine.window.request_redraw();

        Ok(Self {
            game,
            engine,
            gui,
            keyboard: Keyboard::default(),
            gamepad_navigation: GamepadNavigation::default(),
            device: InputDevice::default(),
            animations: Animations::default(),
            feet: Feet::default(),
            sound_sources: SoundSources::default(),
            ropes: RopeMeshes::default(),
            scene: Scene::default(),
            surface: Some(surface),
            gpu,
            last_frame: Instant::now(),
        })
    }

    fn frame(&mut self) -> Result<(), EngineError> {
        let now = Instant::now();
        let delta = now - self.last_frame;
        let steps = self.engine.time.advance(delta);
        self.last_frame = now;
        let Engine {
            profiler,
            renderer,
            auto_resolution,
            ..
        } = &mut self.engine;
        renderer.set_gpu_timing(profiler.enabled || auto_resolution.enabled);
        while let Some(times) = renderer.take_gpu_times() {
            auto_resolution.add_frame(delta, times.iter().map(|(_, time)| *time).sum());
            profiler.add_gpu_frame(times);
        }
        renderer.resolution_scale = auto_resolution.scale();
        profiler.start_frame(delta);
        self.engine
            .update_gamepads(&mut self.gamepad_navigation, delta);
        let device = self.engine.input.device();
        if device != self.device {
            self.device = device;
            self.engine.show_cursor();
        }
        let fullscreen = self.engine.window.fullscreen().is_some();
        self.engine
            .wants_fullscreen
            .take_if(|wanted| *wanted == fullscreen);
        let result = self.run_frame(steps);
        self.engine.profiler.end_frame();
        self.engine.window.request_redraw();
        result
    }

    fn run_frame(&mut self, steps: u32) -> Result<(), EngineError> {
        /// Long enough to make progress, and short enough to keep a frame rate.
        const LOADING_TIME: Duration = Duration::from_millis(5);
        let Engine {
            library, renderer, ..
        } = &mut self.engine;
        library.receive(LOADING_TIME, renderer);
        self.engine.reload_changed();
        self.reload_code();
        {
            let _scope = scope("multiplayer");
            let (multiplayer, mut parts) = self.engine.multiplayer();
            multiplayer.update(&mut parts);
        }
        for _ in 0..steps {
            let _scope = scope("fixed updates");
            self.fixed_update();
        }
        self.engine.multiplayer.flush();
        {
            let _scope = scope("update");
            self.game.update(&mut self.engine);
        }
        {
            let _scope = scope("user interface");
            self.run_ui();
        }
        {
            let _scope = scope("development windows");
            self.gui.run(&mut self.engine, |engine, ui| {
                self.game.debug_ui(engine, ui);
            });
        }
        self.engine.input.end_frame();
        hierarchy::despawn_orphans(&mut self.engine.world);
        {
            let _scope = scope("animation");
            self.animations.prepare(&mut self.engine.world);
        }
        {
            // Before drawing, which may have to wait for the screen.
            let _scope = scope("sound");
            self.play_sounds();
        }
        self.draw()?;
        let _scope = scope("sound");
        self.place_listener();
        Ok(())
    }

    /// Replaces the game's code if there is a new version. None of it is running right now.
    fn reload_code(&mut self) {
        self.engine.has_new_code = false;
        let Some(live) = &mut self.engine.live else {
            return;
        };
        // For errors.
        let name = PathBuf::from("the code of the game");
        let error = match live.look(Instant::now()) {
            None => return,
            Some(Change::State(State::Failed(problem))) => Some(problem),
            Some(Change::State(_)) => None,
            Some(Change::Code(path)) => match live::load(&path) {
                Ok(code) if self.take_over(code) => {
                    log::info!("the game has new code");
                    self.engine.has_new_code = true;
                    None
                }
                Ok(_) => Some("The new code is for another game".into()),
                Err(error) => Some(format!("Could not load the new code: {error}")),
            },
            Some(Change::Restart) => match self.game.keep(&mut self.engine) {
                Ok(()) => {
                    if let Some(live) = &self.engine.live {
                        live.leave();
                    }
                    self.engine.exit = true;
                    None
                }
                Err(error) => Some(format!(
                    "The game has to start again for the new code, but not yet: {error}"
                )),
            },
        };
        match error {
            Some(error) => self.engine.reload_errors.insert(name, error),
            None => self.engine.reload_errors.remove(&name),
        };
    }

    /// Returns whether this was possible.
    fn take_over(&mut self, code: Code) -> bool {
        // Something has to be there in the meantime.
        let game = mem::replace(&mut self.game, Box::new(Nothing));
        // SAFETY: The tool only offers code whose types are the same in memory. Otherwise, it
        // asks for a restart.
        let result = unsafe { code.take_over(game, &mut self.engine) };
        let done = result.is_ok();
        self.game = result.unwrap_or_else(|old| old);
        done
    }

    fn fixed_update(&mut self) {
        components::store_previous_transforms(&self.engine.world);
        self.engine.noises.step();
        {
            let _scope = scope("multiplayer");
            let (multiplayer, mut parts) = self.engine.multiplayer();
            multiplayer.before_game(&mut parts);
        }
        {
            let _scope = scope("game");
            self.game.fixed_update(&mut self.engine);
        }
        self.engine.multiplayer.after_game(&self.engine.world);
        hierarchy::despawn_orphans(&mut self.engine.world);
        let dt = self.engine.time.fixed_delta();
        {
            let _scope = scope("navigation");
            let Engine {
                navigation,
                world,
                physics,
                ..
            } = &mut self.engine;
            navigation.step(world, physics, dt);
        }
        {
            let _scope = scope("animation");
            let Engine { world, physics, .. } = &mut self.engine;
            self.animations.step(world, dt);
            self.feet.step(world, physics, dt);
        }
        {
            let _scope = scope("physics");
            self.engine.physics.step(&mut self.engine.world, dt);
        }
        let _scope = scope("multiplayer");
        let (multiplayer, mut parts) = self.engine.multiplayer();
        multiplayer.after_physics(&mut parts);
    }

    /// Starts what was played in this frame, for the listener of the last one.
    fn play_sounds(&mut self) {
        let Engine {
            acoustics,
            audio,
            physics,
            time,
            world,
            ..
        } = &mut self.engine;
        audio.set_group_paused(Group::Effects, time.paused());
        self.sound_sources.update(world, audio);
        acoustics.update(audio, physics, world);
        audio.update();
    }

    /// Drawing has just placed the camera.
    fn place_listener(&mut self) {
        let camera = &self.scene.camera;
        let audio = &mut self.engine.audio;
        audio.set_listener(camera.position, camera.rotation);
        audio.update();
    }

    fn run_ui(&mut self) {
        let engine = &mut self.engine;
        if self.gui.wants_pointer() {
            engine.interface.pointer_left();
        }
        let scale = engine.scale_factor() * engine.ui_scale.max(0.1);
        let mut ui = engine.interface.start(engine.window_size(), scale);
        self.game.ui(engine, &mut ui);
        engine.interface.finish(ui, &mut engine.renderer);
        if let Some(text) = engine.interface.take_copied().or(engine.copied.take()) {
            self.gui.set_clipboard_text(text);
        }
    }

    fn draw(&mut self) -> Result<(), EngineError> {
        let Some(surface) = &mut self.surface else {
            return Ok(());
        };
        let acquired = {
            let _scope = scope(profiler::WAITING);
            surface.acquire(&self.gpu)
        };
        match acquired {
            Acquired::Frame { texture, view } => {
                let collecting = scope("collecting what to draw");
                self.scene.clear();
                self.scene.time = self.engine.time.elapsed().as_secs_f32();
                let alpha = self.engine.time.alpha();
                let mut effects = mem::take(&mut self.engine.effects);
                {
                    let Engine {
                        physics, renderer, ..
                    } = &mut self.engine;
                    let ropes = physics.drawn_ropes(alpha);
                    self.ropes.draw(ropes, renderer, &mut self.scene);
                }
                let Engine { world, physics, .. } = &self.engine;
                self.scene.gravity = physics.gravity;
                let mut drawn = Drawn::new(world, alpha);
                drawn.draw(&mut self.scene);
                self.game.render(&self.engine, &mut self.scene);
                drawn.set_camera(&self.scene.camera);
                drawn.draw(&mut self.scene);
                effects.draw(world, &drawn, &mut self.scene);
                let scene = &mut self.scene;
                let any = !(scene.particles.is_empty() && scene.liquids.is_empty());
                if any || self.engine.renderer.uses_solids() {
                    let dt = self.engine.time.fixed_delta();
                    physics.add_solids(&drawn, alpha, dt, &mut scene.solids);
                }
                self.engine.effects = effects;
                self.engine.interface.paint(&mut self.scene.canvas);
                self.gui.paint(&mut self.scene.canvas);
                drop(collecting);
                {
                    let _scope = scope("rendering");
                    self.engine
                        .renderer
                        .render(&view, surface.size(), &self.scene);
                }
                let _scope = scope(profiler::WAITING);
                // This does not call `pre_present_notify`, with which winit would wait until
                // the compositor shows this frame before starting the next one. The processor
                // and the GPU would take turns instead of working at the same time, and their
                // times would add up. The surface already limits how many frames are pending.
                self.gpu.queue.present(texture);
            }
            // Without a frame there is no vsync wait, so avoid spinning a core.
            Acquired::Skip => {
                let _scope = scope(profiler::WAITING);
                thread::sleep(Duration::from_millis(5));
            }
            Acquired::Lost => {
                log::warn!("window surface lost, recreating it");
                let size = surface.size();
                // A window can have only one surface, so drop the old one first.
                self.surface = None;
                let window = self.engine.window.clone();
                self.surface = Some(WindowSurface::new(&self.gpu, window, size)?);
            }
        }
        Ok(())
    }
}
