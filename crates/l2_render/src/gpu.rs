use crate::{WindowSurface, draws::Submission, materials::TextureAccess};

#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("could not create a drawing surface for the window: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("no suitable graphics adapter found: {0}")]
    NoAdapter(#[from] wgpu::RequestAdapterError),
    #[error("could not open the graphics device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("the graphics adapter cannot present to this window")]
    UnsupportedSurface,
}

/// The connection to the GPU, shared by everything that creates resources.
pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// Opens a GPU that can present to `target`, along with the window's surface.
    ///
    /// The two are created together because the surface decides which adapters
    /// are usable. Set `WGPU_BACKEND` to force a backend, e.g. `vulkan` or `gl`.
    pub fn for_window(
        instance: wgpu::InstanceDescriptor,
        target: impl Into<wgpu::SurfaceTarget<'static>>,
        size: (u32, u32),
    ) -> Result<(Self, WindowSurface), GpuError> {
        let instance = wgpu::Instance::new(instance.with_env());
        let surface = instance.create_surface(target)?;
        let gpu = Self::open(instance, Some(&surface))?;
        let surface = WindowSurface::from_surface(&gpu, surface, size)?;
        Ok((gpu, surface))
    }

    /// Opens a GPU without a window, for tests and offscreen rendering.
    pub fn headless() -> Result<Self, GpuError> {
        let desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
        Self::open(wgpu::Instance::new(desc), None)
    }

    fn open(
        instance: wgpu::Instance,
        compatible_surface: Option<&wgpu::Surface<'_>>,
    ) -> Result<Self, GpuError> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface,
            ..Default::default()
        }))?;
        let info = adapter.get_info();
        log::info!("using {} ({:?})", info.name, info.backend);

        let supported = adapter.limits();
        // To measure how long things take, and to draw many things at once. Not every GPU can.
        let optional = wgpu::Features::TIMESTAMP_QUERY
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
            | Submission::FEATURES
            | TextureAccess::ARRAY_FEATURES
            | wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("l2 device"),
                required_features: adapter.features() & optional,
                required_limits: wgpu::Limits {
                    // Allow textures as large as the hardware can handle.
                    max_texture_dimension_2d: supported.max_texture_dimension_2d,
                    // The same for how many vertices can move in a frame.
                    max_buffer_size: supported.max_buffer_size,
                    max_storage_buffer_binding_size: supported.max_storage_buffer_binding_size,
                    ..TextureAccess::limits(&supported)
                },
                ..Default::default()
            }))?;

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }
}
