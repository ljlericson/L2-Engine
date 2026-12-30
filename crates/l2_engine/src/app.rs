use std::{
    error::Error,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use glam::Vec2;
use l2_assets::{LoadError, load_model, load_texture};
use l2_ecs::World;
use l2_render::{
    Acquired, ColorSpace, GpuContext, GpuError, Renderer, Sampling, Scene, TextureHandle,
    WindowSurface, wgpu,
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::{ActiveEventLoop, EventLoop},
    window::{CursorGrabMode, Window, WindowId},
};

use crate::{Input, Model, Time, components};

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
    /// Returned by [`Game::new`].
    #[error(transparent)]
    Game(BoxError),
}

#[derive(Clone, Debug)]
pub struct WindowConfig {
    pub title: String,
    /// Initial size in logical (DPI-independent) pixels.
    pub size: (u32, u32),
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "L2-Engine".into(),
            size: (1280, 720),
        }
    }
}

/// A game run by the engine. Each frame calls `fixed_update` zero or more
/// times, then `update` once, then `render` once.
pub trait Game: Sized {
    /// Loads resources and creates the initial state.
    fn new(engine: &mut Engine) -> Result<Self, BoxError>;

    /// Advances the simulation by [`Time::fixed_delta`]. Put physics and game
    /// rules here so they behave the same at any frame rate.
    fn fixed_update(&mut self, _engine: &mut Engine) {}

    /// Runs once per frame. Read input and move the camera here.
    fn update(&mut self, _engine: &mut Engine) {}

    /// Sets up the camera and lighting, which otherwise keep their values from
    /// the previous frame. Entities with a [`MeshRenderer`](crate::MeshRenderer)
    /// or [`ModelRenderer`](crate::ModelRenderer) are already in `scene.instances`; anything else can be added.
    fn render(&self, engine: &Engine, scene: &mut Scene);
}

/// The engine services available to a game.
pub struct Engine {
    pub world: World,
    pub input: Input,
    pub time: Time,
    pub renderer: Renderer,
    window: Arc<Window>,
    exit: bool,
}

impl Engine {
    /// Closes the game at the end of this frame.
    pub fn exit(&mut self) {
        self.exit = true;
    }

    /// Loads a glTF model (`.gltf` or `.glb`) and uploads it. Load each file once
    /// and share the result between entities.
    ///
    /// Relative paths start at the current directory. The game is blocked while
    /// loading.
    pub fn load_model(&mut self, path: impl AsRef<Path>) -> Result<Arc<Model>, LoadError> {
        let data = load_model(path)?;
        Ok(Arc::new(Model::upload(&data, &mut self.renderer)))
    }

    /// Loads a PNG or JPEG image and uploads it. See also
    /// [`load_model`](Self::load_model).
    pub fn load_texture(
        &mut self,
        path: impl AsRef<Path>,
        color_space: ColorSpace,
        sampling: Sampling,
    ) -> Result<TextureHandle, LoadError> {
        Ok(self
            .renderer
            .add_texture(&load_texture(path, color_space, sampling)?))
    }

    /// Hides the cursor and keeps it in the window, for mouse look.
    pub fn set_cursor_captured(&self, captured: bool) {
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
        self.window.set_cursor_visible(!captured);
    }
}

/// Opens a window and runs the game until it exits.
pub fn run<G: Game>(config: WindowConfig) -> Result<(), EngineError> {
    let event_loop = EventLoop::new()?;
    let mut app = App::<G> {
        config,
        running: None,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    app.error.map_or(Ok(()), Err)
}

/// Adapts [`Game`] to winit, which only allows creating windows once its event
/// loop is running.
struct App<G> {
    config: WindowConfig,
    running: Option<Running<G>>,
    error: Option<EngineError>,
}

struct Running<G> {
    game: G,
    engine: Engine,
    scene: Scene,
    /// `None` only while being recreated.
    surface: Option<WindowSurface>,
    gpu: GpuContext,
    last_frame: Instant,
}

impl<G: Game> App<G> {
    fn fail(&mut self, event_loop: &ActiveEventLoop, error: EngineError) {
        self.error = Some(error);
        event_loop.exit();
    }
}

impl<G: Game> ApplicationHandler for App<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        match Running::new(event_loop, &self.config) {
            Ok(running) => self.running = Some(running),
            Err(error) => self.fail(event_loop, error),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(running) = &mut self.running else {
            return;
        };
        running.engine.input.window_event(&event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(surface) = &mut running.surface {
                    surface.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = running.frame() {
                    self.fail(event_loop, error);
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

impl<G: Game> Running<G> {
    fn new(event_loop: &ActiveEventLoop, config: &WindowConfig) -> Result<Self, EngineError> {
        let attributes = Window::default_attributes()
            .with_title(&config.title)
            .with_inner_size(LogicalSize::new(config.size.0, config.size.1));
        let window = Arc::new(event_loop.create_window(attributes)?);

        let instance = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(
            event_loop.owned_display_handle(),
        ));
        let (gpu, surface) =
            GpuContext::for_window(instance, window.clone(), window.inner_size().into())?;

        let mut engine = Engine {
            world: World::new(),
            input: Input::default(),
            time: Time::new(),
            renderer: Renderer::new(&gpu, surface.format()),
            window,
            exit: false,
        };
        let game = G::new(&mut engine).map_err(EngineError::Game)?;
        engine.window.request_redraw();

        Ok(Self {
            game,
            engine,
            scene: Scene::default(),
            surface: Some(surface),
            gpu,
            last_frame: Instant::now(),
        })
    }

    fn frame(&mut self) -> Result<(), EngineError> {
        let now = Instant::now();
        let steps = self.engine.time.advance(now - self.last_frame);
        self.last_frame = now;

        for _ in 0..steps {
            components::store_previous_transforms(&self.engine.world);
            self.game.fixed_update(&mut self.engine);
        }
        self.game.update(&mut self.engine);
        self.engine.input.end_frame();

        self.draw()?;
        self.engine.window.request_redraw();
        Ok(())
    }

    fn draw(&mut self) -> Result<(), EngineError> {
        let Some(surface) = &mut self.surface else {
            return Ok(());
        };
        match surface.acquire(&self.gpu) {
            Acquired::Frame { texture, view } => {
                self.scene.instances.clear();
                self.scene.time = self.engine.time.elapsed().as_secs_f32();
                let alpha = self.engine.time.alpha();
                components::draw_entities(&self.engine.world, alpha, &mut self.scene);
                self.game.render(&self.engine, &mut self.scene);
                self.engine
                    .renderer
                    .render(&view, surface.size(), &self.scene);
                // Lets winit pace redraws to the compositor on Wayland.
                self.engine.window.pre_present_notify();
                self.gpu.queue.present(texture);
            }
            // Without a frame there is no vsync wait, so avoid spinning a core.
            Acquired::Skip => thread::sleep(Duration::from_millis(5)),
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
