//! Volumetric clouds. See `clouds.wgsl` for how they are drawn.

use std::mem;

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};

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

/// The area covered by the shadow map in kilometers.
pub(crate) const SHADOW_WIDTH: f32 = 12.8;
/// At 25 meters, a pixel is about as wide as the blur caused by the size of the
/// sun.
const SHADOW_SIZE: u32 = 512;

/// Where the clouds' shadow map is, in kilometers.
pub(crate) struct CloudShadow {
    /// At the bottom of the clouds.
    pub center: Vec2,
    pub bottom: f32,
    /// How far the sun's rays move sideways per distance upwards.
    pub slope: Vec2,
}

impl CloudShadow {
    /// Surrounds the place where the clouds block the sun for the camera.
    pub fn new(clouds: &Clouds, camera: Vec3, to_sun: Vec3) -> Self {
        // Rays from a setting sun would pass through many kilometers of clouds
        // and hardly ever arrive. Pretend that they come in more steeply.
        let slope = Vec2::new(to_sun.x, to_sun.z) / to_sun.y.max(0.3);
        let bottom = bottom(clouds);
        let camera = camera / 1000.0;
        let center = Vec2::new(camera.x, camera.z) + slope * (bottom - camera.y).max(0.0);
        // Moving in whole pixels keeps the edges from shimmering.
        let pixel = SHADOW_WIDTH / SHADOW_SIZE as f32;
        Self {
            center: (center / pixel).round() * pixel,
            bottom,
            slope,
        }
    }
}

/// The height of the bottom of the clouds in kilometers.
fn bottom(clouds: &Clouds) -> f32 {
    clouds.altitude.max(50.0) / 1000.0
}

pub(crate) fn create_shadow_map(device: &wgpu::Device) -> wgpu::TextureView {
    let size = (SHADOW_SIZE, SHADOW_SIZE);
    render_target(device, "cloud shadows", size, 1, SHADOW_FORMAT).create_view(&Default::default())
}

/// The latest shadows of the clouds. They change so slowly that they are not drawn in every
/// frame.
#[derive(Default)]
pub(crate) struct LatestShadow {
    latest: Option<Latest>,
}

struct Latest {
    shadow: CloudShadow,
    clouds: Clouds,
    time: f32,
    frames: u32,
}

impl LatestShadow {
    /// Returns where the map is, and whether it has to be drawn again.
    pub fn update(
        &mut self,
        clouds: &Clouds,
        camera: Vec3,
        to_sun: Vec3,
        time: f32,
    ) -> (&CloudShadow, bool) {
        const FRAMES: u32 = 4;
        let shadow = CloudShadow::new(clouds, camera, to_sun);
        let is_fresh = |latest: &Latest| {
            latest.frames < FRAMES
                && latest.clouds == *clouds
                && (time - latest.time).abs() < 0.2
                && latest.shadow.bottom == shadow.bottom
                && latest.shadow.center.distance(shadow.center) < 0.2
                && latest.shadow.slope.distance(shadow.slope) < 0.01
        };
        let is_fresh = self.latest.as_ref().is_some_and(is_fresh);
        let mut latest = match self.latest.take() {
            Some(latest) if is_fresh => latest,
            _ => Latest {
                shadow,
                clouds: *clouds,
                time,
                frames: 0,
            },
        };
        latest.frames += 1;
        (&self.latest.insert(latest).shadow, !is_fresh)
    }

    pub fn reset(&mut self) {
        self.latest = None;
    }
}

const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Mirrors `Clouds` in `clouds.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CloudsRaw {
    layer: [f32; 4],
    motion: [f32; 4],
    grid: [f32; 4],
    sun_color: [f32; 4],
}

/// The pixels of each 2x2 block, in the order in which they get their turn.
const TURNS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0]];

/// How far the wind has moved the clouds.
#[derive(Default)]
struct Drift {
    distance: Vec2,
    time: f32,
}

impl Drift {
    /// Adds only the movement since the last call. Otherwise, a change of the wind
    /// would also apply to the past, and the clouds would jump.
    fn advance(&mut self, wind: Vec2, time: f32) -> Vec2 {
        self.distance += wind * (time - self.time);
        self.time = time;
        self.distance
    }
}

pub(crate) struct CloudRenderer {
    pipeline: wgpu::RenderPipeline,
    combine_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    shape_noise: wgpu::TextureView,
    detail_noise: wgpu::TextureView,
    noise_sampler: wgpu::Sampler,
    size: (u32, u32),
    /// What was found out in the current frame.
    latest: wgpu::TextureView,
    result: wgpu::TextureView,
    /// The previous frame, which may have another size.
    history: wgpu::TextureView,
    /// How many frames there were since everything was different.
    age: u32,
    drift: Drift,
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
            shadow_pipeline: fullscreen_pipeline(
                device,
                &module,
                "fs_shadow",
                SHADOW_FORMAT.into(),
            ),
            uniform: uniform_buffer(device, "clouds", size_of::<CloudsRaw>() as u64),
            shape_noise,
            detail_noise,
            noise_sampler: linear_sampler(device, wgpu::AddressMode::Repeat),
            combine_pipeline: fullscreen_pipeline(device, &module, "fs_combine", HDR_FORMAT.into()),
            size: (1, 1),
            latest: create_target(device, (1, 1)),
            result: create_target(device, (1, 1)),
            history: create_target(device, (1, 1)),
            age: 0,
            drift: Drift::default(),
        }
    }

    /// Forgets the previous frame, because it shows something else.
    pub fn reset(&mut self) {
        self.age = 0;
    }

    /// Draws the shadows of the clouds that `draw` shows in the same frame.
    pub fn draw_shadows(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Buffer,
        target: &wgpu::TextureView,
    ) {
        use wgpu::BindingResource::{Sampler, TextureView};
        let bind_group = bind_group(
            device,
            "cloud shadows",
            &self.shadow_pipeline.get_bind_group_layout(0),
            &[
                (0, frame.as_entire_binding()),
                (1, self.uniform.as_entire_binding()),
                (2, TextureView(&self.shape_noise)),
                (3, TextureView(&self.detail_noise)),
                (4, Sampler(&self.noise_sampler)),
            ],
        );
        fullscreen_pass(
            encoder,
            "cloud shadows",
            target,
            wgpu::LoadOp::Clear(wgpu::Color::WHITE),
            &self.shadow_pipeline,
            &bind_group,
        );
    }

    /// Draws the clouds and returns the result, for a screen of the given size. More `steps`
    /// show finer details.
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
        steps: u32,
    ) -> &wgpu::TextureView {
        let size = (screen_size.0.div_ceil(2), screen_size.1.div_ceil(2));
        if size != self.size {
            self.size = size;
            self.latest = create_target(device, (size.0.div_ceil(2), size.1.div_ceil(2)));
        }
        // What was drawn last becomes the past.
        mem::swap(&mut self.result, &mut self.history);
        let result_size = self.result.texture().size();
        if (result_size.width, result_size.height) != size {
            self.result = create_target(device, size);
        }
        // The first rays count as much as all those after them.
        let round = self.age / TURNS.len() as u32;
        let turn = TURNS[self.age as usize % TURNS.len()];
        let weight = match self.age {
            0 => 1.0,
            _ => (1.0 / (round as f32 + 1.0)).clamp(0.15, 0.99),
        };
        self.age = self.age.wrapping_add(1);

        let drift = self.drift.advance(clouds.wind, time) / 1000.0;
        let raw = CloudsRaw {
            layer: [
                bottom(clouds),
                clouds.thickness.max(1.0) / 1000.0,
                clouds.coverage.clamp(0.0, 1.0),
                clouds.density.max(0.0) * EXTINCTION,
            ],
            // Moving the clouds one way means sampling the noise the other way.
            motion: [-drift.x, -drift.y, weight, steps as f32],
            grid: [turn[0], turn[1], size.0 as f32, size.1 as f32],
            sun_color: sun_color.extend(0.0).to_array(),
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&raw));

        use wgpu::BindingResource::{Sampler, TextureView};
        let group = |pipeline: &wgpu::RenderPipeline, resources: &[_]| {
            bind_group(
                device,
                "clouds",
                &pipeline.get_bind_group_layout(0),
                resources,
            )
        };
        let march = group(
            &self.pipeline,
            &[
                (0, frame.as_entire_binding()),
                (1, self.uniform.as_entire_binding()),
                (2, TextureView(&self.shape_noise)),
                (3, TextureView(&self.detail_noise)),
                (4, Sampler(&self.noise_sampler)),
                (5, TextureView(&environment.sky)),
                (6, TextureView(&environment.diffuse)),
                (7, Sampler(&environment.sampler)),
            ],
        );
        let combine = group(
            &self.combine_pipeline,
            &[
                (0, frame.as_entire_binding()),
                (1, self.uniform.as_entire_binding()),
                (7, Sampler(&environment.sampler)),
                (8, TextureView(&self.history)),
                (9, TextureView(&self.latest)),
            ],
        );
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        let passes = [
            (&self.latest, &self.pipeline, march),
            (&self.result, &self.combine_pipeline, combine),
        ];
        for (target, pipeline, bind_group) in passes {
            fullscreen_pass(encoder, "clouds", target, clear, pipeline, &bind_group);
        }
        &self.result
    }
}

fn create_target(device: &wgpu::Device, size: (u32, u32)) -> wgpu::TextureView {
    render_target(device, "clouds", size, 1, HDR_FORMAT).create_view(&Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadows_are_only_drawn_again_when_they_changed() {
        let clouds = Clouds::default();
        let mut latest = LatestShadow::default();
        let mut draws = |clouds: &Clouds, x: f32, time: f32| {
            latest.update(clouds, Vec3::X * x, Vec3::Y, time).1
        };
        assert!(draws(&clouds, 0.0, 0.0));
        // Walking does not matter, but time passes.
        let walking = [1, 2, 3, 4, 5].map(|i| draws(&clouds, i as f32, i as f32 * 0.01));
        assert_eq!(walking, [false, false, false, true, false]);
        assert!(draws(&clouds, 5000.0, 0.05));
        assert!(draws(&clouds, 5000.0, 9.0));
        let thin = Clouds {
            density: 0.1,
            ..clouds
        };
        assert!(draws(&thin, 5000.0, 9.0));
    }

    #[test]
    fn clouds_do_not_jump_when_the_wind_changes() {
        let mut drift = Drift::default();
        assert_eq!(drift.advance(Vec2::X, 600.0), Vec2::new(600.0, 0.0));
        assert_eq!(drift.advance(Vec2::Y * 9.0, 600.0), Vec2::new(600.0, 0.0));
        assert_eq!(drift.advance(Vec2::Y * 9.0, 601.0), Vec2::new(600.0, 9.0));
    }
}
