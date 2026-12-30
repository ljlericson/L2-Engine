//! Volumetric clouds. See `clouds.wgsl` for how they are drawn.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use crate::{
    Clouds,
    environment::Environment,
    gpu_util::{
        HDR_FORMAT, bind_group, compute_pass, compute_pipeline, extent, fullscreen_pass,
        fullscreen_pipeline, linear_sampler, render_target, shader, uniform_buffer,
    },
};

const SHAPE_SIZE: u32 = 128;
const DETAIL_SIZE: u32 = 32;

/// How much light a kilometer of dense cloud absorbs.
const EXTINCTION: f32 = 45.0;

/// Mirrors `Clouds` in `clouds.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudsRaw {
    layer: [f32; 4],
    motion: [f32; 4],
    sun_color: [f32; 4],
}

pub(crate) struct CloudRenderer {
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    shape_noise: wgpu::TextureView,
    detail_noise: wgpu::TextureView,
    noise_sampler: wgpu::Sampler,
    size: (u32, u32),
    /// The current and the previous frame take turns.
    targets: [wgpu::TextureView; 2],
    current: usize,
    has_history: bool,
}

impl CloudRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let module = shader(
            device,
            "clouds",
            &[
                include_str!("shaders/common.wgsl"),
                include_str!("shaders/planet.wgsl"),
                include_str!("shaders/clouds.wgsl"),
            ],
        );
        let noise_module = shader(
            device,
            "cloud noise",
            &[include_str!("shaders/cloud_noise.wgsl")],
        );
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut generate = |entry_point, size: u32| {
            let view = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(entry_point),
                    size: extent(size, size, size),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D3,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::STORAGE_BINDING
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&Default::default());
            let pipeline = compute_pipeline(device, &noise_module, entry_point);
            let bind_group = bind_group(
                device,
                entry_point,
                &pipeline.get_bind_group_layout(0),
                &[(0, wgpu::BindingResource::TextureView(&view))],
            );
            let workgroups = [size.div_ceil(4); 3];
            compute_pass(
                &mut encoder,
                entry_point,
                &pipeline,
                &bind_group,
                workgroups,
            );
            view
        };
        let shape_noise = generate("generate_shape", SHAPE_SIZE);
        let detail_noise = generate("generate_detail", DETAIL_SIZE);
        queue.submit([encoder.finish()]);

        Self {
            pipeline: fullscreen_pipeline(device, &module, "fs_clouds", HDR_FORMAT.into()),
            uniform: uniform_buffer(device, "clouds", size_of::<CloudsRaw>() as u64),
            shape_noise,
            detail_noise,
            noise_sampler: linear_sampler(device, wgpu::AddressMode::Repeat),
            size: (1, 1),
            targets: create_targets(device, (1, 1)),
            current: 0,
            has_history: false,
        }
    }

    /// Forgets the previous frame, because it shows something else.
    pub fn reset(&mut self) {
        self.has_history = false;
    }

    /// Draws the clouds and returns the result, for a screen of the given size.
    #[expect(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        screen_size: (u32, u32),
        frame: &wgpu::Buffer,
        environment: &Environment,
        clouds: &Clouds,
        sun_color: Vec3,
        time: f32,
    ) -> &wgpu::TextureView {
        let size = (screen_size.0.div_ceil(2), screen_size.1.div_ceil(2));
        if size != self.size {
            self.size = size;
            self.targets = create_targets(device, size);
            self.has_history = false;
        }

        let wind = clouds.wind * time / 1000.0;
        let raw = CloudsRaw {
            layer: [
                clouds.altitude.max(50.0) / 1000.0,
                clouds.thickness.max(1.0) / 1000.0,
                clouds.coverage.clamp(0.0, 1.0),
                clouds.density.max(0.0) * EXTINCTION,
            ],
            // Moving the clouds one way means sampling the noise the other way.
            motion: [-wind.x, -wind.y, f32::from(self.has_history), 0.0],
            sun_color: sun_color.extend(0.0).to_array(),
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&raw));

        let previous = self.current;
        self.current = 1 - self.current;
        self.has_history = true;
        use wgpu::BindingResource::{Sampler, TextureView};
        let bind_group = bind_group(
            device,
            "clouds",
            &self.pipeline.get_bind_group_layout(0),
            &[
                (0, frame.as_entire_binding()),
                (1, self.uniform.as_entire_binding()),
                (2, TextureView(&self.shape_noise)),
                (3, TextureView(&self.detail_noise)),
                (4, Sampler(&self.noise_sampler)),
                (5, TextureView(&environment.sky)),
                (6, TextureView(&environment.diffuse)),
                (7, Sampler(&environment.sampler)),
                (8, TextureView(&self.targets[previous])),
            ],
        );
        let target = &self.targets[self.current];
        fullscreen_pass(
            encoder,
            "clouds",
            target,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            &self.pipeline,
            &bind_group,
        );
        target
    }
}

fn create_targets(device: &wgpu::Device, size: (u32, u32)) -> [wgpu::TextureView; 2] {
    [(); 2].map(|()| {
        render_target(device, "clouds", size, 1, HDR_FORMAT).create_view(&Default::default())
    })
}
