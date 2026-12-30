use wgpu::util::TextureBlitter;

/// What the numbers in a texture mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    /// Colors, as in ordinary image files.
    #[default]
    Srgb,
    /// Other data, such as normals or roughness.
    Linear,
}

impl ColorSpace {
    /// For sRGB, the GPU converts to linear when sampling and rendering.
    fn format(self) -> wgpu::TextureFormat {
        match self {
            Self::Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::Linear => wgpu::TextureFormat::Rgba8Unorm,
        }
    }
}

/// How a texture is read outside its edges and between its pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Sampling {
    pub wrap_u: Wrap,
    pub wrap_v: Wrap,
    /// Show crisp pixels up close instead of blending them, for pixel art.
    pub pixelated: bool,
}

/// What lies beyond the edge of a texture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Wrap {
    #[default]
    Repeat,
    MirroredRepeat,
    ClampToEdge,
}

impl From<Wrap> for wgpu::AddressMode {
    fn from(wrap: Wrap) -> Self {
        match wrap {
            Wrap::Repeat => Self::Repeat,
            Wrap::MirroredRepeat => Self::MirrorRepeat,
            Wrap::ClampToEdge => Self::ClampToEdge,
        }
    }
}

/// An image on the CPU, ready to be uploaded to a renderer.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureData {
    pub width: u32,
    pub height: u32,
    /// Red, green, blue and alpha bytes for each pixel, starting at the top left.
    /// Alpha is always linear.
    pub pixels: Vec<u8>,
    pub color_space: ColorSpace,
    pub sampling: Sampling,
}

impl TextureData {
    /// A single white pixel.
    pub(crate) fn white() -> Self {
        Self {
            width: 1,
            height: 1,
            pixels: vec![255; 4],
            color_space: ColorSpace::Linear,
            sampling: Sampling::default(),
        }
    }
}

pub(crate) struct GpuTexture {
    pub view: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
}

/// Uploads textures and generates their mipmaps.
pub(crate) struct TextureUploader {
    srgb_blitter: TextureBlitter,
    linear_blitter: TextureBlitter,
}

impl TextureUploader {
    pub fn new(device: &wgpu::Device) -> Self {
        let blitter = |color_space: ColorSpace| {
            wgpu::util::TextureBlitterBuilder::new(device, color_space.format())
                .sample_type(wgpu::FilterMode::Linear)
                .build()
        };
        Self {
            srgb_blitter: blitter(ColorSpace::Srgb),
            linear_blitter: blitter(ColorSpace::Linear),
        }
    }

    pub fn upload(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &TextureData,
    ) -> GpuTexture {
        let &TextureData { width, height, .. } = data;
        let limit = device.limits().max_texture_dimension_2d;
        assert!(
            (1..=limit).contains(&width) && (1..=limit).contains(&height),
            "texture size {width}x{height} is outside the supported range of 1 to {limit}"
        );
        assert_eq!(
            data.pixels.len() as u64,
            u64::from(width) * u64::from(height) * 4,
            "texture data does not match its size of {width}x{height}"
        );

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let mip_level_count = width.max(height).ilog2() + 1;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("material texture"),
            size,
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: data.color_space.format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            texture.as_image_copy(),
            &data.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
            size,
        );

        // Draw each mip level at half the size of the one before it.
        let levels: Vec<_> = (0..mip_level_count)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("generate mipmaps"),
        });
        let blitter = match data.color_space {
            ColorSpace::Srgb => &self.srgb_blitter,
            ColorSpace::Linear => &self.linear_blitter,
        };
        for pair in levels.windows(2) {
            blitter.copy(device, &mut encoder, &pair[0], &pair[1]);
        }
        queue.submit([encoder.finish()]);

        GpuTexture {
            view: texture.create_view(&Default::default()),
            sampler: create_sampler(device, data.sampling),
        }
    }
}

fn create_sampler(device: &wgpu::Device, sampling: Sampling) -> wgpu::Sampler {
    let filter = if sampling.pixelated {
        wgpu::FilterMode::Nearest
    } else {
        wgpu::FilterMode::Linear
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("material texture"),
        address_mode_u: sampling.wrap_u.into(),
        address_mode_v: sampling.wrap_v.into(),
        mag_filter: filter,
        min_filter: filter,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        // Keeps surfaces seen at a shallow angle sharp. Needs linear filters.
        anisotropy_clamp: if sampling.pixelated { 1 } else { 16 },
        ..Default::default()
    })
}
