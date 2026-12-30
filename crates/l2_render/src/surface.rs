use crate::{GpuContext, GpuError};

/// The result of asking a window for a texture to draw the next frame into.
pub enum Acquired {
    Frame {
        texture: wgpu::SurfaceTexture,
        view: wgpu::TextureView,
    },
    /// Nothing can be drawn right now, e.g. the window is hidden or was just
    /// resized. Try again next frame.
    Skip,
    /// The surface is gone and must be recreated from its window.
    Lost,
}

/// A window's swapchain.
pub struct WindowSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    needs_configure: bool,
}

impl WindowSurface {
    /// Creates a surface for a window using an already open GPU.
    pub fn new(
        gpu: &GpuContext,
        target: impl Into<wgpu::SurfaceTarget<'static>>,
        size: (u32, u32),
    ) -> Result<Self, GpuError> {
        let surface = gpu.instance.create_surface(target)?;
        Self::from_surface(gpu, surface, size)
    }

    pub(crate) fn from_surface(
        gpu: &GpuContext,
        surface: wgpu::Surface<'static>,
        (width, height): (u32, u32),
    ) -> Result<Self, GpuError> {
        let mut config = surface
            .get_default_config(&gpu.adapter, width, height)
            .ok_or(GpuError::UnsupportedSurface)?;
        config.present_mode = wgpu::PresentMode::AutoVsync;

        // Shaders output linear color, so the target must encode to sRGB. Use an
        // sRGB format directly if offered, otherwise an sRGB view of the texture.
        let formats = surface.get_capabilities(&gpu.adapter).formats;
        if let Some(srgb) = formats.into_iter().find(|f| f.remove_srgb_suffix() != *f) {
            config.format = srgb;
        }
        let view_format = config.format.add_srgb_suffix();
        if view_format != config.format {
            config.view_formats.push(view_format);
        }

        Ok(Self {
            surface,
            config,
            view_format,
            needs_configure: true,
        })
    }

    /// The format of the views returned by [`acquire`](Self::acquire).
    pub fn format(&self) -> wgpu::TextureFormat {
        self.view_format
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Records a new size. It is applied on the next acquire, so a burst of
    /// resize events rebuilds the swapchain only once.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (width, height) != self.size() {
            self.config.width = width;
            self.config.height = height;
            self.needs_configure = true;
        }
    }

    pub fn acquire(&mut self, gpu: &GpuContext) -> Acquired {
        // A minimized window can have zero size, which cannot be configured.
        if self.config.width == 0 || self.config.height == 0 {
            return Acquired::Skip;
        }
        if self.needs_configure {
            self.surface.configure(&gpu.device, &self.config);
            self.needs_configure = false;
        }

        use wgpu::CurrentSurfaceTexture as Current;
        let texture = match self.surface.get_current_texture() {
            Current::Success(texture) => texture,
            Current::Suboptimal(texture) => {
                // Still presentable, so show this frame and rebuild for the next.
                self.needs_configure = true;
                texture
            }
            Current::Outdated => {
                self.needs_configure = true;
                return Acquired::Skip;
            }
            Current::Timeout | Current::Occluded => return Acquired::Skip,
            Current::Lost => return Acquired::Lost,
            Current::Validation => {
                log::error!("validation error while acquiring the next frame");
                return Acquired::Skip;
            }
        };
        let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..Default::default()
        });
        Acquired::Frame { texture, view }
    }
}
