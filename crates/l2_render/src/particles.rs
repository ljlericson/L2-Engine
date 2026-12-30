//! Smoke, sparks, flames and dust: many small things without much of a shape, on the GPU.

use bytemuck::{Pod, Zeroable};
use glam::{Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::{
    gpu_util::{
        HDR_FORMAT, bind_group, compute_pass, compute_pipeline, layout, shader, uniform_buffer,
    },
    random::Random,
    solids::Solids,
};

/// Some particles that appear at once.
///
/// They are lit by the sun, the sky and point lights, but only [`Puff`](ParticleLook::Puff)
/// and [`Chunk`](ParticleLook::Chunk) reflect light.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ParticleBurst {
    pub look: ParticleLook,
    pub count: u32,
    pub position: Vec3,
    /// They appear within this many meters of the position.
    pub radius: f32,
    /// In m/s.
    pub velocity: Vec3,
    /// How much the speed differs between them in m/s, in all directions.
    pub spread: f32,
    /// In seconds.
    pub lifetime: f32,
    /// By how much lifetime and size differ, from 0 to 1.
    pub variation: f32,
    /// Half the width of a particle in meters, at first and in the end.
    pub size: (f32, f32),
    /// The light that they reflect, and how much they cover, from 0 to 1.
    pub color: Vec4,
    /// Light that they give off.
    pub glow: Vec3,
    /// Multiplies gravity. Hot smoke rises, so it has a small negative value.
    pub gravity: f32,
    /// How quickly the air slows them down: after `1 / drag` seconds, a third of the speed is
    /// left.
    pub drag: f32,
    /// How strongly swirls in the air move them, in m/s².
    pub turbulence: f32,
    /// How much speed is left after hitting something, from 0 to 1. Without this, they pass
    /// through everything.
    pub bounce: Option<f32>,
    /// How fast they turn at most, in radians per second.
    pub spin: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParticleLook {
    /// A soft cloud, such as smoke, dust or mist.
    #[default]
    Puff,
    /// A glowing dot that leaves a trail when it is fast.
    Spark,
    /// Rays of light in random directions.
    Flame,
    /// A small solid lump, such as a splinter.
    Chunk,
}

impl Default for ParticleBurst {
    /// A small cloud of white smoke.
    fn default() -> Self {
        Self {
            look: ParticleLook::Puff,
            count: 10,
            position: Vec3::ZERO,
            radius: 0.0,
            velocity: Vec3::ZERO,
            spread: 0.3,
            lifetime: 1.5,
            variation: 0.3,
            size: (0.05, 0.4),
            color: Vec4::new(0.8, 0.8, 0.8, 0.3),
            glow: Vec3::ZERO,
            gravity: 0.0,
            drag: 1.5,
            turbulence: 0.0,
            bounce: None,
            spin: 0.5,
        }
    }
}

/// All that there can be at the same time. After that, new ones replace the oldest.
const CAPACITY: u32 = 16384;

/// Mirrors `Particle` in `particle_types.wgsl`, which explains the fields.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParticleRaw {
    position: Vec3,
    age: f32,
    velocity: Vec3,
    lifetime: f32,
    color: Vec4,
    glow: Vec3,
    look: u32,
    start_size: f32,
    end_size: f32,
    drag: f32,
    gravity: f32,
    turbulence: f32,
    bounce: f32,
    seed: f32,
    spin: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SettingsRaw {
    gravity: Vec4,
    wind: Vec4,
}

/// Which particles to draw where there is glass.
#[derive(Clone, Copy)]
pub(crate) enum Side {
    Behind = 1,
    Front = 2,
}

pub(crate) struct Particles {
    settings: wgpu::Buffer,
    buffer: wgpu::Buffer,
    movement: wgpu::ComputePipeline,
    movement_bind_group: wgpu::BindGroup,
    draw_layout: wgpu::BindGroupLayout,
    /// To draw everything, and for each [`Side`].
    drawing: [wgpu::RenderPipeline; 3],

    /// Where the next one goes.
    next: u32,
    random: Random,
    /// When the last one will have disappeared.
    active_until: f32,
    /// What those that bounce can reach, and until when.
    region: Option<([Vec3; 2], f32)>,
}

impl Particles {
    pub fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        lighting_layout: &wgpu::BindGroupLayout,
        solids: &Solids,
    ) -> Self {
        let types = include_str!("shaders/particle_types.wgsl");
        let simulation = shader(
            device,
            "particle movement",
            &[
                types,
                include_str!("shaders/solids.wgsl"),
                include_str!("shaders/particles_simulate.wgsl"),
            ],
        );
        let drawing = shader(
            device,
            "particles",
            &[
                include_str!("shaders/common.wgsl"),
                include_str!("shaders/shadows.wgsl"),
                types,
                include_str!("shaders/particles_draw.wgsl"),
            ],
        );
        let settings = uniform_buffer(device, "particle settings", size_of::<SettingsRaw>() as u64);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particles"),
            size: u64::from(CAPACITY) * size_of::<ParticleRaw>() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let movement = compute_pipeline(device, &simulation, "cs_move");
        let movement_bind_group = bind_group(
            device,
            "particle movement",
            &movement.get_bind_group_layout(0),
            &[
                (0, settings.as_entire_binding()),
                (1, buffer.as_entire_binding()),
                (2, solids.buffer.as_entire_binding()),
            ],
        );
        let depth = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: true,
        };
        let draw_layout = layout(
            device,
            "particles",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            [
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                depth,
                depth,
            ],
        );
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("particles"),
            bind_group_layouts: &[
                Some(frame_layout),
                Some(&draw_layout),
                Some(lighting_layout),
            ],
            ..Default::default()
        });
        let drawing = [0.0, 1.0, 2.0].map(|side| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("particles"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &drawing,
                    entry_point: Some("vs_particle"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &drawing,
                    entry_point: Some("fs_particle"),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("SIDE", side)],
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        // Those that only glow cover nothing.
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        Self {
            settings,
            buffer,
            movement,
            movement_bind_group,
            draw_layout,
            drawing,
            next: 0,
            random: Random::new(11),
            active_until: f32::NEG_INFINITY,
            region: None,
        }
    }

    /// Whether there are any.
    fn is_active(&self, time: f32) -> bool {
        // If time was turned back, they are not coming back.
        time <= self.active_until && time + 1e4 > self.active_until
    }

    /// The part of the world in which they can hit something.
    pub fn region(&self) -> Option<[Vec3; 2]> {
        self.region.map(|(region, _)| region)
    }

    /// Adds new ones. `time` is that of the frame, and `dt` how long the previous one took.
    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        bursts: &[ParticleBurst],
        gravity: Vec3,
        time: f32,
        dt: f32,
    ) {
        self.region.take_if(|(_, until)| time > *until);
        let mut spawned = Vec::new();
        for burst in bursts {
            self.add(burst, time, dt, &mut spawned);
        }
        // Only the latest can stay anyway.
        let skipped = spawned.len().saturating_sub(CAPACITY as usize);
        let spawned = &spawned[skipped..];
        let until_end = ((CAPACITY - self.next) as usize).min(spawned.len());
        let (first, second) = spawned.split_at(until_end);
        for (place, particles) in [(self.next, first), (0, second)] {
            let offset = u64::from(place) * size_of::<ParticleRaw>() as u64;
            if !particles.is_empty() {
                queue.write_buffer(&self.buffer, offset, bytemuck::cast_slice(particles));
            }
        }
        self.next = (self.next + spawned.len() as u32) % CAPACITY;
        if self.is_active(time) {
            let raw = SettingsRaw {
                gravity: gravity.extend(dt),
                wind: Vec4::W * (time % 1000.0),
            };
            queue.write_buffer(&self.settings, 0, bytemuck::bytes_of(&raw));
        }
    }

    fn add(&mut self, burst: &ParticleBurst, time: f32, dt: f32, spawned: &mut Vec<ParticleRaw>) {
        let numbers = [burst.radius, burst.spread, burst.lifetime, burst.variation];
        let sensible = burst.position.is_finite()
            && burst.velocity.is_finite()
            && numbers.iter().all(|number| number.is_finite());
        if !sensible || burst.lifetime <= 0.0 || burst.count == 0 {
            return;
        }
        for _ in 0..burst.count.min(CAPACITY) {
            let random = &mut self.random;
            let velocity = burst.velocity + random.in_ball() * burst.spread;
            let vary = 1.0 + burst.variation * random.between(-1.0, 1.0);
            let size = 1.0 + burst.variation * random.between(-1.0, 1.0);
            spawned.push(ParticleRaw {
                // They did not all appear at the same moment.
                position: burst.position + random.in_ball() * burst.radius
                    - velocity * dt * random.fraction(),
                age: 0.0,
                velocity,
                lifetime: (burst.lifetime * vary).max(1e-3),
                color: burst.color,
                glow: burst.glow,
                look: burst.look as u32,
                start_size: burst.size.0 * size,
                end_size: burst.size.1 * size,
                drag: burst.drag.max(0.0),
                gravity: burst.gravity,
                turbulence: burst.turbulence,
                bounce: burst.bounce.unwrap_or(-1.0),
                seed: random.fraction(),
                spin: burst.spin * random.between(-1.0, 1.0),
            });
        }
        let end = time + burst.lifetime * (1.0 + burst.variation.abs()) + dt;
        self.active_until = match self.is_active(time) {
            true => self.active_until.max(end),
            false => end,
        };
        if burst.bounce.is_some() {
            let speed = burst.velocity.length() + burst.spread;
            let way = speed * burst.lifetime + 5.0 * burst.lifetime * burst.lifetime;
            let reach = Vec3::splat(burst.radius + 0.5 + way.min(15.0));
            let (min, max) = (burst.position - reach, burst.position + reach);
            self.region = Some(match self.region {
                Some(([low, high], until)) => ([low.min(min), high.max(max)], until.max(end)),
                None => ([min, max], end),
            });
        }
    }

    pub fn run(&self, encoder: &mut wgpu::CommandEncoder, time: f32, dt: f32) {
        if self.is_active(time) && dt > 0.0 {
            compute_pass(
                encoder,
                "particle movement",
                &self.movement,
                &self.movement_bind_group,
                [CAPACITY / 64, 1, 1],
            );
        }
    }

    /// Draws on top of `scene`. `view` is the bind group of the camera, and `lighting` the one
    /// that meshes use. `glass` is the depth of the nearest glass, with the side of it to
    /// draw, or `None` to draw everything.
    #[expect(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        glass: Option<(&wgpu::TextureView, Side)>,
        scene: &wgpu::TextureView,
        view: &wgpu::BindGroup,
        lighting: &wgpu::BindGroup,
        time: f32,
    ) {
        if !self.is_active(time) {
            return;
        }
        let resources = [
            (0, self.buffer.as_entire_binding()),
            (1, wgpu::BindingResource::TextureView(depth)),
            (
                2,
                wgpu::BindingResource::TextureView(glass.map_or(depth, |(glass, _)| glass)),
            ),
        ];
        let particles = bind_group(device, "particles", &self.draw_layout, &resources);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("particles"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: scene,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.drawing[glass.map_or(0, |(_, side)| side as usize)]);
        pass.set_bind_group(0, view, &[0]);
        pass.set_bind_group(1, &particles, &[]);
        pass.set_bind_group(2, lighting, &[]);
        pass.draw(0..6, 0..CAPACITY);
    }
}
