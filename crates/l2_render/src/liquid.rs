//! Liquids that flow, splash and leave stains, simulated on the GPU.

use bytemuck::{Pod, Zeroable};
use glam::{Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::{
    gpu_util::{bind_group, compute_pipeline, shader, uniform_buffer},
    random::Random,
    solids::Solids,
};

/// What a liquid looks like and how it flows.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Liquid {
    /// The light that comes back out of it where it is deep. Black for clear liquids.
    pub color: Vec3,
    /// How quickly it blocks red, green and blue light, per meter. After one meter, a value
    /// of 1 leaves about a third of the light.
    pub density: Vec3,
    /// From 0 (water) to 1 (honey).
    pub viscosity: f32,
    /// How well it sticks to surfaces, from 0 to 1. This makes it run down walls in drops
    /// rather than fall off.
    pub stickiness: f32,
    /// Seconds until it has dried up. Stains remain.
    pub lifetime: f32,
    /// The color of the stains, and how opaque they are, from 0 to 1.
    pub stain: Vec4,
    /// Seconds until stains are gone.
    pub stain_lifetime: f32,
    /// How matte stains are once they are dry, from 0 to 1.
    pub stain_roughness: f32,
}

impl Default for Liquid {
    fn default() -> Self {
        Self::water()
    }
}

impl Liquid {
    pub fn water() -> Self {
        Self {
            color: Vec3::new(0.0, 0.004, 0.006),
            density: Vec3::new(3.0, 0.8, 0.5),
            viscosity: 0.0,
            stickiness: 0.25,
            lifetime: 14.0,
            // Wet things are darker.
            stain: Vec4::new(0.0, 0.0, 0.0, 0.4),
            stain_lifetime: 40.0,
            stain_roughness: 0.5,
        }
    }

    pub fn blood() -> Self {
        Self {
            color: Vec3::new(0.24, 0.004, 0.003),
            density: Vec3::new(130.0, 1300.0, 1500.0),
            viscosity: 0.22,
            stickiness: 1.0,
            lifetime: 30.0,
            stain: Vec4::new(0.075, 0.002, 0.0015, 1.0),
            stain_lifetime: f32::INFINITY,
            stain_roughness: 0.55,
        }
    }
}

/// Some liquid that appears at once, for example what leaves a tap within one frame.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidBurst {
    pub liquid: Liquid,
    /// In liters. A drop has about 0.0005.
    pub amount: f32,
    pub position: Vec3,
    /// It appears within this many meters of the position, or more if it does not fit.
    pub radius: f32,
    /// In m/s.
    pub velocity: Vec3,
    /// How much the speed differs between drops in m/s, in all directions.
    pub spread: f32,
}

impl Default for LiquidBurst {
    /// A glass of water.
    fn default() -> Self {
        Self {
            liquid: Liquid::default(),
            amount: 0.2,
            position: Vec3::ZERO,
            radius: 0.0,
            velocity: Vec3::ZERO,
            spread: 0.0,
        }
    }
}

/// The distance between particles at rest, in meters.
pub(crate) const SPACING: f32 = 0.008;
/// Up to which distance they notice each other.
const REACH: f32 = 2.0 * SPACING;
/// All that there can be at the same time, 16 liters.
pub(crate) const CAPACITY: u32 = 32768;
/// Half of them are for those that never fade.
pub(crate) const MAX_STAINS: u32 = 65536;
/// What can be added in a single frame.
const MAX_SPAWNED: usize = 8192;
/// Mirrors the array in `liquid_simulate.wgsl`.
const MAX_LIQUIDS: usize = 16;
/// Steps are at most this long, in seconds.
const STEP: f32 = 1.0 / 110.0;
const MAX_STEPS: u32 = 4;
/// How often particles are moved apart in each step.
const ITERATIONS: usize = 3;
/// The size of the table that finds neighbors. Mirrors the shader.
const CELLS: u32 = 65536;

/// Mirrors `Particle` in `liquid_types.wgsl`, which explains the fields.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct ParticleRaw {
    pub position: Vec3,
    pub age: f32,
    pub velocity: Vec3,
    pub liquid: u32,
    pub normal: Vec3,
    pub contact: u32,
    pub slid: f32,
    pub seed: f32,
    pub settled: f32,
    pub pad: f32,
}

/// The size of `Stain` in `liquid_types.wgsl`.
const STAIN_SIZE: u64 = 64;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LiquidRaw {
    density: Vec4,
    color: Vec4,
    stain: Vec4,
    times: Vec4,
}

/// Mirrors `Settings` in `liquid_simulate.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct SettingsRaw {
    gravity: Vec4,
    spacing: f32,
    reach: f32,
    rest_density: f32,
    time: f32,
    capacity: u32,
    spawned: u32,
    max_stains: u32,
    pad: u32,
    liquids: [LiquidRaw; MAX_LIQUIDS],
}

/// A pipeline, and what it uses.
struct Pass {
    pipeline: wgpu::ComputePipeline,
    bind_group: wgpu::BindGroup,
}

pub(crate) struct LiquidSimulation {
    pub settings: wgpu::Buffer,
    pub particles: wgpu::Buffer,
    pub stains: wgpu::Buffer,
    /// How often to run and draw. See the shader.
    pub arguments: wgpu::Buffer,
    spawns: wgpu::Buffer,
    #[cfg(test)]
    counts: wgpu::Buffer,

    spawn: Pass,
    prepare: Pass,
    clear: Pass,
    guess: Pass,
    sum_cells: Pass,
    sum_blocks: Pass,
    add_sums: Pass,
    sort: Pass,
    count: Pass,
    measure: Pass,
    correct: Pass,
    apply: Pass,
    finish: Pass,

    /// All that were ever used.
    liquids: Vec<Liquid>,
    random: Random,
    /// When the last drop will have dried up.
    active_until: f32,
    /// What the liquid can reach.
    region: Option<[Vec3; 2]>,
    has_stains: bool,
    warned: bool,
}

impl LiquidSimulation {
    /// Where the arguments for drawing are.
    pub const DRAW_PARTICLES: u64 = 16;
    pub const DRAW_STAINS: u64 = 32;

    pub fn new(device: &wgpu::Device, solids: &Solids) -> Self {
        let module = shader(
            device,
            "liquid simulation",
            &[
                include_str!("shaders/liquid_types.wgsl"),
                include_str!("shaders/solids.wgsl"),
                include_str!("shaders/liquid_simulate.wgsl"),
            ],
        );
        let storage = |label, size: u64, extra| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::STORAGE | extra,
                mapped_at_creation: false,
            })
        };
        let none = wgpu::BufferUsages::empty();
        let source = wgpu::BufferUsages::COPY_SRC;
        let count = u64::from(CAPACITY);
        let particle = size_of::<ParticleRaw>() as u64;
        let settings = uniform_buffer(device, "liquid settings", size_of::<SettingsRaw>() as u64);
        let spawns = storage(
            "new liquid",
            MAX_SPAWNED as u64 * particle,
            wgpu::BufferUsages::COPY_DST,
        );
        let particles = storage("liquid", count * particle, source);
        let sorted = storage("sorted liquid", count * particle, none);
        let points = storage("liquid points", count * 16, none);
        let corrections = storage("liquid corrections", count * 16, none);
        let cells = storage("liquid cells", u64::from(CELLS) * 4, none);
        let sums = storage("liquid cell sums", u64::from(CELLS) / 256 * 4, none);
        let counts = storage("liquid counts", 12, source);
        let arguments = storage("liquid arguments", 48, wgpu::BufferUsages::INDIRECT);
        let stains = storage("stains", u64::from(MAX_STAINS) * STAIN_SIZE, none);

        // In the order of the bindings.
        let buffers = [
            &settings,
            &spawns,
            &particles,
            &sorted,
            &points,
            &corrections,
            &cells,
            &sums,
            &counts,
            &arguments,
            &solids.buffer,
            &stains,
        ];
        let pass = |entry_point, bindings: &[u32]| {
            let pipeline = compute_pipeline(device, &module, entry_point);
            let layout = pipeline.get_bind_group_layout(0);
            let resources: Vec<_> = bindings
                .iter()
                .map(|binding| (*binding, buffers[*binding as usize].as_entire_binding()))
                .collect();
            Pass {
                bind_group: bind_group(device, entry_point, &layout, &resources),
                pipeline,
            }
        };
        Self {
            spawn: pass("cs_spawn", &[0, 1, 2, 8]),
            prepare: pass("cs_prepare", &[0, 8, 9]),
            clear: pass("cs_clear", &[6]),
            guess: pass("cs_guess", &[0, 2, 6, 8]),
            sum_cells: pass("cs_sum_cells", &[6, 7]),
            sum_blocks: pass("cs_sum_blocks", &[7]),
            add_sums: pass("cs_add_sums", &[6, 7]),
            sort: pass("cs_sort", &[0, 2, 3, 4, 6, 8]),
            count: pass("cs_count", &[6, 8]),
            measure: pass("cs_measure", &[0, 4, 5, 6, 8]),
            correct: pass("cs_correct", &[0, 4, 5, 6, 8]),
            apply: pass("cs_apply", &[0, 3, 4, 5, 8, 10]),
            finish: pass("cs_finish", &[0, 2, 3, 4, 6, 8, 10, 11]),
            settings,
            particles,
            stains,
            arguments,
            spawns,
            #[cfg(test)]
            counts,
            liquids: Vec::new(),
            random: Random::new(7),
            active_until: 0.0,
            region: None,
            has_stains: false,
            warned: false,
        }
    }

    /// Whether anything is left to simulate and draw.
    pub fn is_active(&self) -> bool {
        self.region.is_some()
    }

    pub fn has_stains(&self) -> bool {
        self.has_stains
    }

    /// The part of the world that the liquid can reach.
    pub fn region(&self) -> Option<[Vec3; 2]> {
        self.region
    }

    /// Prepares the next frame, which is `dt` seconds after the previous one, and returns
    /// what [`run`](Self::run) needs.
    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        bursts: &[LiquidBurst],
        gravity: Vec3,
        time: f32,
        dt: f32,
    ) -> Work {
        if time > self.active_until || time + 1e4 < self.active_until {
            self.region = None;
        }
        let mut spawned = Vec::new();
        for burst in bursts {
            self.add(burst, time, dt, &mut spawned);
        }
        if !spawned.is_empty() {
            queue.write_buffer(&self.spawns, 0, bytemuck::cast_slice(&spawned));
        }
        let steps = match self.is_active() && dt > 0.0 {
            true => ((dt / STEP).ceil() as u32).clamp(1, MAX_STEPS),
            false => 0,
        };
        self.has_stains |= steps > 0;
        if self.is_active() || self.has_stains {
            let raw = self.settings(gravity, dt / steps.max(1) as f32, time, spawned.len());
            queue.write_buffer(&self.settings, 0, bytemuck::bytes_of(&raw));
        }
        Work {
            spawned: spawned.len() as u32,
            steps,
        }
    }

    fn add(&mut self, burst: &LiquidBurst, time: f32, dt: f32, spawned: &mut Vec<ParticleRaw>) {
        let volume = burst.amount / 1000.0;
        let sensible = volume.is_finite()
            && burst.position.is_finite()
            && burst.velocity.is_finite()
            && burst.spread.is_finite()
            && burst.radius.is_finite();
        if !sensible || volume <= 0.0 || burst.liquid.lifetime <= 0.0 {
            return;
        }
        // On average, even small amounts are right.
        let count = volume / SPACING.powi(3) + self.random.fraction();
        let count = (count as usize).min(MAX_SPAWNED - spawned.len().min(MAX_SPAWNED));
        if count == 0 {
            return;
        }
        let liquid = self.find(&burst.liquid);
        // If it was too crowded, it would explode.
        let needed = (count as f32 * SPACING.powi(3) * 0.75 / std::f32::consts::PI).cbrt();
        let radius = burst.radius.max(needed * 1.1);
        let start = self.random.fraction();
        for i in 0..count {
            // Points that are spread evenly, but not in rows (Roberts 2018).
            let i = i as f32 + 0.5;
            let [a, b, c] =
                [0.819_172_5, 0.671_043_6, 0.549_700_5].map(|f| (start + i * f).fract());
            let height = 1.0 - 2.0 * a;
            let (sin, cos) = (b * std::f32::consts::TAU).sin_cos();
            let flat = (1.0 - height * height).max(0.0).sqrt();
            let direction = Vec3::new(flat * cos, height, flat * sin);
            let offset = direction * c.cbrt() * radius;
            let velocity = burst.velocity + self.random.in_ball() * burst.spread;
            spawned.push(ParticleRaw {
                // It did not all come out at the same moment.
                position: burst.position + offset - velocity * dt * self.random.fraction(),
                velocity,
                liquid,
                seed: self.random.fraction(),
                ..Zeroable::zeroed()
            });
        }

        // A little longer, so that the simulation notices.
        let end = time + burst.liquid.lifetime + 0.2;
        self.active_until = self.active_until.max(end);
        // Generous, since it flies on from there.
        let speed = burst.velocity.length() + burst.spread;
        let margin = Vec3::splat(radius + 3.0 + speed * 1.2);
        let (min, max) = (burst.position - margin, burst.position + margin);
        self.region = Some(match self.region {
            Some([low, high]) => [low.min(min), high.max(max)],
            None => [min, max],
        });
    }

    fn find(&mut self, liquid: &Liquid) -> u32 {
        if let Some(known) = self.liquids.iter().position(|known| known == liquid) {
            return known as u32;
        }
        if self.liquids.len() < MAX_LIQUIDS {
            self.liquids.push(*liquid);
        } else if !std::mem::replace(&mut self.warned, true) {
            log::warn!("there can only be {MAX_LIQUIDS} kinds of liquids; others look the same");
        }
        self.liquids.len() as u32 - 1
    }

    fn settings(&self, gravity: Vec3, dt: f32, time: f32, spawned: usize) -> SettingsRaw {
        let mut raw = SettingsRaw {
            gravity: gravity.extend(dt),
            spacing: SPACING,
            reach: REACH,
            rest_density: rest_density(),
            time,
            capacity: CAPACITY,
            spawned: spawned as u32,
            max_stains: MAX_STAINS,
            pad: 0,
            liquids: Zeroable::zeroed(),
        };
        for (raw, liquid) in raw.liquids.iter_mut().zip(&self.liquids) {
            *raw = LiquidRaw {
                density: liquid.density.extend(liquid.viscosity.clamp(0.0, 1.0)),
                color: liquid.color.extend(liquid.stickiness.clamp(0.0, 1.0)),
                stain: liquid.stain,
                times: Vec4::new(
                    liquid.lifetime,
                    // Infinity is not reliable in shaders.
                    liquid.stain_lifetime.clamp(0.001, 1e9),
                    liquid.stain_roughness,
                    0.0,
                ),
            };
        }
        raw
    }

    pub fn run(&self, encoder: &mut wgpu::CommandEncoder, work: Work) {
        if work.steps == 0 && work.spawned == 0 {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("liquid"),
            timestamp_writes: None,
        });
        let mut run = |step: &Pass, groups: Option<u32>| {
            pass.set_pipeline(&step.pipeline);
            pass.set_bind_group(0, &step.bind_group, &[]);
            match groups {
                Some(groups) => pass.dispatch_workgroups(groups, 1, 1),
                None => pass.dispatch_workgroups_indirect(&self.arguments, 0),
            }
        };
        let blocks = CELLS / 256;
        if work.spawned > 0 {
            run(&self.spawn, Some(work.spawned.div_ceil(64)));
        }
        run(&self.prepare, Some(1));
        for _ in 0..work.steps {
            run(&self.clear, Some(blocks));
            run(&self.guess, None);
            run(&self.sum_cells, Some(blocks));
            run(&self.sum_blocks, Some(1));
            run(&self.add_sums, Some(blocks));
            run(&self.sort, None);
            // Those that are gone are at the end now.
            run(&self.count, Some(1));
            run(&self.prepare, Some(1));
            for _ in 0..ITERATIONS {
                run(&self.measure, None);
                run(&self.correct, None);
                run(&self.apply, None);
            }
            run(&self.finish, None);
        }
    }
}

/// What to simulate in a frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Work {
    spawned: u32,
    steps: u32,
}

/// The density that the shader calculates for a particle at rest.
fn rest_density() -> f32 {
    let mut sum = 0.0;
    for x in -2..=2 {
        for y in -2..=2 {
            for z in -2..=2 {
                let offset = Vec3::new(x as f32, y as f32, z as f32) * SPACING / REACH;
                sum += (1.0 - offset.length_squared()).max(0.0).powi(3);
            }
        }
    }
    sum
}

#[cfg(test)]
mod tests;
