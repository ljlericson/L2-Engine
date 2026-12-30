//! Light from the sky, for the background and for filling shadows.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

use crate::{
    Clouds, Sky, Sun,
    gpu_util::{
        HDR_FORMAT, bind_group, compute_pass, compute_pipeline, constant_buffer, extent,
        linear_sampler, shader, texture, uniform_buffer,
    },
};

const SKY_SIZE: u32 = 256;
const DIFFUSE_SIZE: u32 = 16;
const SPECULAR_SIZE: u32 = 128;
/// Each mip level is for rougher materials than the one before.
const SPECULAR_MIPS: u32 = 6;

/// Mirrors `Sky` in `atmosphere.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Pod, Zeroable)]
struct SkyRaw {
    to_sun: [f32; 4],
    sun_color: [f32; 4],
    ground_albedo: [f32; 4],
    uniform_color: [f32; 4],
    clouds: [f32; 4],
}

impl SkyRaw {
    fn new(sky: &Sky, sun: &Sun, to_sun: Vec3, clouds: Option<&Clouds>) -> Self {
        let clouds = clouds.map_or([0.0; 4], |clouds| {
            // Clouds scatter sunlight in all directions. The fraction is the
            // average brightness of what `clouds.wgsl` draws.
            let brightness = 0.17 - 0.09 * clouds.overcast();
            let light = sunlight(sky, sun, to_sun, clouds.middle()) * brightness;
            let cover = (clouds.coverage * 1.3).clamp(0.0, 1.0) * clouds.density.clamp(0.0, 1.0);
            light.extend(cover).to_array()
        });
        match sky {
            Sky::Atmosphere(atmosphere) => Self {
                to_sun: to_sun.extend(atmosphere.haze).to_array(),
                sun_color: sun.color.extend(0.0).to_array(),
                ground_albedo: atmosphere.ground_albedo.extend(0.0).to_array(),
                uniform_color: [0.0; 4],
                clouds,
            },
            Sky::Uniform(color) => Self {
                sun_color: [0.0, 0.0, 0.0, 1.0],
                uniform_color: color.extend(0.0).to_array(),
                clouds,
                ..Zeroable::zeroed()
            },
        }
    }
}

struct Pass {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
    workgroups: u32,
}

pub(crate) struct Environment {
    /// The sky without the sun and clouds.
    pub sky: wgpu::TextureView,
    /// Light arriving at matte surfaces, by the direction they face.
    pub diffuse: wgpu::TextureView,
    /// Light arriving at glossy surfaces, by the direction of reflection.
    pub specular: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    passes: Vec<Pass>,
    /// What the textures currently show.
    current: Option<SkyRaw>,
}

impl Environment {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = shader(
            device,
            "atmosphere",
            &[
                include_str!("shaders/planet.wgsl"),
                include_str!("shaders/atmosphere.wgsl"),
            ],
        );
        let uniform = uniform_buffer(device, "sky", size_of::<SkyRaw>() as u64);
        let sampler = linear_sampler(device, wgpu::AddressMode::ClampToEdge);
        let cube_map = |label, size, mips| {
            texture(
                device,
                label,
                extent(size, size, 6),
                mips,
                HDR_FORMAT,
                wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            )
        };
        let cube_view = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::Cube),
                ..Default::default()
            })
        };
        let storage_view = |texture: &wgpu::Texture, mip| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_mip_level: mip,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        use wgpu::BindingResource::{Sampler, TextureView};

        let sky_texture = cube_map("sky", SKY_SIZE, 1);
        let sky = cube_view(&sky_texture);
        let mut passes = Vec::new();

        let pipeline = compute_pipeline(device, &module, "render_sky");
        let output = storage_view(&sky_texture, 0);
        passes.push(Pass {
            bind_group: bind_group(
                device,
                "render sky",
                &pipeline.get_bind_group_layout(0),
                &[(0, uniform.as_entire_binding()), (1, TextureView(&output))],
            ),
            pipeline,
            workgroups: SKY_SIZE.div_ceil(8),
        });

        let diffuse = cube_map("sky diffuse", DIFFUSE_SIZE, 1);
        let pipeline = compute_pipeline(device, &module, "filter_diffuse");
        let output = storage_view(&diffuse, 0);
        passes.push(Pass {
            bind_group: bind_group(
                device,
                "filter sky diffuse",
                &pipeline.get_bind_group_layout(0),
                &[
                    (0, uniform.as_entire_binding()),
                    (1, TextureView(&output)),
                    (2, TextureView(&sky)),
                    (3, Sampler(&sampler)),
                ],
            ),
            pipeline,
            workgroups: DIFFUSE_SIZE.div_ceil(8),
        });

        let specular = cube_map("sky specular", SPECULAR_SIZE, SPECULAR_MIPS);
        let pipeline = compute_pipeline(device, &module, "filter_specular");
        for mip in 0..SPECULAR_MIPS {
            let roughness = mip as f32 / (SPECULAR_MIPS - 1) as f32;
            let params = constant_buffer(device, "filter", &[roughness, 0.0, 0.0, 0.0]);
            let output = storage_view(&specular, mip);
            passes.push(Pass {
                bind_group: bind_group(
                    device,
                    "filter sky specular",
                    &pipeline.get_bind_group_layout(0),
                    &[
                        (0, uniform.as_entire_binding()),
                        (1, TextureView(&output)),
                        (2, TextureView(&sky)),
                        (3, Sampler(&sampler)),
                        (4, params.as_entire_binding()),
                    ],
                ),
                pipeline: pipeline.clone(),
                workgroups: (SPECULAR_SIZE >> mip).div_ceil(8),
            });
        }

        Self {
            sky,
            diffuse: cube_view(&diffuse),
            specular: cube_view(&specular),
            sampler,
            uniform,
            passes,
            current: None,
        }
    }

    /// Redraws the sky if it has changed.
    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        sky: &Sky,
        sun: &Sun,
        to_sun: Vec3,
        clouds: Option<&Clouds>,
    ) {
        let raw = SkyRaw::new(sky, sun, to_sun, clouds);
        if self.current == Some(raw) {
            return;
        }
        self.current = Some(raw);
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&raw));
        for pass in &self.passes {
            compute_pass(
                encoder,
                "sky",
                &pass.pipeline,
                &pass.bind_group,
                [pass.workgroups, pass.workgroups, 6],
            );
        }
    }
}

/// The color of sunlight at a height in kilometers, after passing through the
/// atmosphere.
pub(crate) fn sunlight(sky: &Sky, sun: &Sun, to_sun: Vec3, height: f32) -> Vec3 {
    let Sky::Atmosphere(atmosphere) = sky else {
        return sun.color;
    };
    // The sun sets gradually, since it is not a point.
    let radius = sun.angular_radius.max(0.004);
    let visible = ((to_sun.y + radius) / (2.0 * radius)).clamp(0.0, 1.0);
    sun.color * transmittance(height, to_sun.y.max(0.0), atmosphere.haze) * visible
}

/// The same calculation as `sun_transmittance` in `atmosphere.wgsl`.
fn transmittance(height: f32, sin_elevation: f32, haze: f32) -> Vec3 {
    const PLANET_RADIUS: f64 = 6360.0;
    const TOP: f64 = 80.0;
    const STEPS: u32 = 64;
    let r = PLANET_RADIUS + f64::from(height);
    let b = r * f64::from(sin_elevation);
    let end = (b * b + (PLANET_RADIUS + TOP).powi(2) - r * r).sqrt() - b;
    let mut depth = Vec3::ZERO;
    for i in 0..STEPS {
        let a = f64::from(i) / f64::from(STEPS);
        let c = f64::from(i + 1) / f64::from(STEPS);
        let t = end * (a * a + c * c) / 2.0;
        let h = ((r * r + 2.0 * b * t + t * t).sqrt() - PLANET_RADIUS) as f32;
        let ozone = (1.0 - (h - 25.0).abs() / 15.0).max(0.0);
        let extinction = Vec3::new(0.005802, 0.013558, 0.0331) * (-h / 8.0).exp()
            + 0.00444 * haze * (-h / 1.2).exp()
            + Vec3::new(0.00065, 0.001881, 0.000085) * ozone;
        depth += extinction * (end * (c * c - a * a)) as f32;
    }
    (-depth).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_sun_is_dimmer_and_redder() {
        let noon = transmittance(0.0, 1.0, 1.0);
        let evening = transmittance(0.0, 0.05, 1.0);
        assert!(noon.min_element() > 0.6, "{noon}");
        assert!(evening.x < noon.x);
        assert!(evening.z / evening.x < 0.2 * noon.z / noon.x, "{evening}");
    }

    #[test]
    fn the_sun_gives_no_light_at_night() {
        let light = |y: f32| {
            let to_sun = Vec3::new(1.0, y, 0.0).normalize();
            sunlight(
                &Sky::Atmosphere(Default::default()),
                &Sun::default(),
                to_sun,
                0.0,
            )
        };
        assert!(light(0.02).x > 0.0);
        assert_eq!(light(-0.02), Vec3::ZERO);
    }
}
