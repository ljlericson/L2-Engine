use glam::Quat;

use super::*;
use crate::{GpuContext, Solid, SolidShape};

const DT: f32 = 1.0 / 60.0;

struct Harness {
    gpu: GpuContext,
    simulation: LiquidSimulation,
    solids: Solids,
    scene: Vec<Solid>,
    time: f32,
}

impl Harness {
    /// An empty world with a floor at height 0.
    fn new() -> Self {
        let gpu = GpuContext::headless().expect("these tests need a graphics adapter");
        let solids = Solids::new(&gpu.device);
        Self {
            simulation: LiquidSimulation::new(&gpu.device, &solids),
            solids,
            gpu,
            scene: vec![solid(1, SolidShape::HalfSpace, Vec3::ZERO)],
            time: 0.0,
        }
    }

    fn step(&mut self, bursts: &[LiquidBurst]) {
        let queue = &self.gpu.queue;
        self.time += DT;
        let gravity = Vec3::Y * -9.81;
        let work = self
            .simulation
            .update(queue, bursts, gravity, self.time, DT);
        self.solids
            .update(queue, &self.scene, self.simulation.region());
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.simulation.run(&mut encoder, work);
        queue.submit([encoder.finish()]);
    }

    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds / DT).round() as u32 {
            self.step(&[]);
        }
    }

    fn read<T: Pod>(&self, buffer: &wgpu::Buffer) -> Vec<T> {
        let device = &self.gpu.device;
        let copy = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: buffer.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(buffer, 0, &copy, 0, buffer.size());
        self.gpu.queue.submit([encoder.finish()]);
        copy.slice(..)
            .map_async(wgpu::MapMode::Read, |result| result.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = copy.slice(..).get_mapped_range().unwrap();
        bytemuck::pod_collect_to_vec(&data)
    }

    fn particles(&self) -> Vec<ParticleRaw> {
        let counts: Vec<u32> = self.read(&self.simulation.counts);
        let mut particles: Vec<ParticleRaw> = self.read(&self.simulation.particles);
        particles.truncate(counts[0] as usize);
        particles
    }

    fn stains(&self) -> u32 {
        // Those that stay and those that fade.
        let counts: Vec<u32> = self.read(&self.simulation.counts);
        counts[1] + counts[2]
    }
}

fn solid(id: u64, shape: SolidShape, position: Vec3) -> Solid {
    Solid {
        id,
        shape,
        position,
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        spin: Vec3::ZERO,
    }
}

fn center(particles: &[ParticleRaw]) -> Vec3 {
    particles.iter().map(|p| p.position).sum::<Vec3>() / particles.len() as f32
}

/// The usual distance from a particle to the closest other one.
fn usual_gap(particles: &[ParticleRaw]) -> f32 {
    let gap = |p: &ParticleRaw| {
        let others = particles.iter().map(|q| q.position.distance(p.position));
        others.filter(|d| *d > 0.0).fold(f32::INFINITY, f32::min)
    };
    let mut gaps: Vec<_> = particles.iter().map(gap).collect();
    gaps.sort_by(f32::total_cmp);
    gaps[gaps.len() / 2]
}

#[test]
fn drops_fall_like_everything_else() {
    let mut sim = Harness::new();
    sim.step(&[LiquidBurst {
        amount: 0.05,
        position: Vec3::Y * 10.0,
        velocity: Vec3::X,
        ..Default::default()
    }]);
    let count = sim.particles().len();
    assert!((97..=99).contains(&count), "{count}");
    sim.run(1.0 - DT);
    let particles = sim.particles();
    assert_eq!(particles.len(), count);
    let center = center(&particles);
    assert!(
        (center - Vec3::new(0.97, 5.2, 0.0)).length() < 0.1,
        "{center}"
    );
    // The surface tension keeps it together.
    let far = particles.iter().map(|p| p.position.distance(center));
    let far = far.fold(0.0, f32::max);
    assert!(far < 0.06, "{far}");
    assert_eq!(sim.stains(), 0);
}

#[test]
fn liquids_spread_on_the_floor_without_being_pressed_together() {
    let mut sim = Harness::new();
    sim.step(&[LiquidBurst {
        amount: 1.0,
        position: Vec3::Y * 0.3,
        ..Default::default()
    }]);
    sim.run(3.0);
    let particles = sim.particles();
    assert!(
        (1950..=1955).contains(&particles.len()),
        "{}",
        particles.len()
    );
    let highest = particles.iter().map(|p| p.position.y).fold(0.0, f32::max);
    let lowest = particles.iter().map(|p| p.position.y).fold(1.0, f32::min);
    assert!(
        lowest > 0.2 * SPACING && highest < 0.05,
        "{lowest} {highest}"
    );
    let gap = usual_gap(&particles);
    assert!((0.6..1.3).contains(&(gap / SPACING)), "{gap}");
    let fastest = particles.iter().map(|p| p.velocity.length());
    let average = fastest.sum::<f32>() / particles.len() as f32;
    assert!(average < 0.15, "{average}");
    assert!(sim.stains() > 500, "{}", sim.stains());
}

#[test]
fn a_box_holds_water() {
    let mut sim = Harness::new();
    // Four thin walls and a bottom.
    let (long, short) = (0.3, 0.004);
    let wall =
        |id, x: f32, z: f32, size| solid(id, SolidShape::Cuboid { size }, Vec3::new(x, 1.15, z));
    let across = Vec3::new(short, long, 0.2);
    let along = Vec3::new(0.2, long, short);
    sim.scene.extend([
        wall(2, -0.1, 0.0, across),
        wall(3, 0.1, 0.0, across),
        wall(4, 0.0, -0.1, along),
        wall(5, 0.0, 0.1, along),
        solid(
            6,
            SolidShape::Cuboid {
                size: Vec3::new(0.2, 0.004, 0.2),
            },
            Vec3::Y,
        ),
    ]);
    sim.step(&[LiquidBurst {
        amount: 2.0,
        position: Vec3::Y * 1.12,
        velocity: Vec3::NEG_Y,
        ..Default::default()
    }]);
    sim.run(3.0);
    let particles = sim.particles();
    let inside = particles.iter().filter(|p| p.position.y > 1.0);
    let inside: Vec<_> = inside.copied().collect();
    assert!(
        inside.len() * 100 >= particles.len() * 99,
        "{}",
        inside.len()
    );
    // Two liters in a box of 19 by 19 cm are about 5 cm deep.
    let height = center(&inside).y - 1.002;
    assert!((0.02..0.04).contains(&height), "{height}");
}

#[test]
fn blood_runs_down_walls_and_water_falls_off() {
    let fallen = |liquid: Liquid| {
        let mut sim = Harness::new();
        let size = Vec3::new(1.0, 4.0, 4.0);
        sim.scene.push(solid(
            2,
            SolidShape::Cuboid { size },
            Vec3::new(1.5, 2.0, 0.0),
        ));
        sim.step(&[LiquidBurst {
            liquid,
            amount: 0.05,
            position: Vec3::new(0.7, 1.5, 0.0),
            velocity: Vec3::X * 4.0,
            spread: 0.8,
            ..Default::default()
        }]);
        sim.run(1.5);
        let particles = sim.particles();
        assert!(particles.iter().all(|p| p.position.x < 1.0));
        let low = particles.iter().filter(|p| p.position.y < 0.05);
        (low.count() as f32 / particles.len() as f32, sim.stains())
    };
    let (blood, stains) = fallen(Liquid::blood());
    let (water, _) = fallen(Liquid::water());
    assert!(blood < 0.4 && water > blood + 0.2, "{blood} {water}");
    assert!(stains > 100, "{stains}");
}

#[test]
fn liquids_stick_to_moving_things() {
    let mut sim = Harness::new();
    let size = Vec3::new(1.0, 0.1, 1.0);
    let plate = solid(2, SolidShape::Cuboid { size }, Vec3::Y);
    sim.scene.push(plate);
    sim.step(&[LiquidBurst {
        liquid: Liquid::blood(),
        amount: 0.02,
        position: Vec3::Y * 1.08,
        ..Default::default()
    }]);
    sim.run(1.0);
    let velocity = Vec3::X * 0.5;
    for _ in 0..60 {
        sim.scene[1].velocity = velocity;
        sim.scene[1].position += velocity * DT;
        sim.step(&[]);
    }
    let center = center(&sim.particles());
    assert!(center.x > 0.35 && center.y > 1.05, "{center}");
}

#[test]
fn liquids_dry_up_and_make_room() {
    let mut sim = Harness::new();
    let liquid = Liquid {
        lifetime: 0.5,
        ..Liquid::water()
    };
    let burst = LiquidBurst {
        liquid,
        amount: 4.0,
        position: Vec3::Y,
        ..Default::default()
    };
    sim.step(&[burst]);
    assert!(sim.simulation.is_active());
    sim.run(0.8);
    assert_eq!(sim.particles().len(), 0);
    assert!(!sim.simulation.is_active());
    // Nonsense is ignored.
    sim.step(&[
        LiquidBurst {
            amount: f32::NAN,
            ..burst
        },
        LiquidBurst {
            amount: -1.0,
            ..burst
        },
        LiquidBurst {
            position: Vec3::NAN,
            ..burst
        },
    ]);
    assert!(!sim.simulation.is_active());

    // Far more than fits.
    let burst = LiquidBurst {
        liquid: Liquid::water(),
        ..burst
    };
    for i in 0..12 {
        let position = Vec3::new(i as f32 * 0.4, 1.0, 0.0);
        sim.step(&[LiquidBurst { position, ..burst }]);
        sim.run(0.1);
    }
    let count = sim.particles().len();
    assert!((12_000..=CAPACITY as usize).contains(&count), "{count}");
    // The latest is still there.
    let latest = sim
        .particles()
        .iter()
        .filter(|p| p.position.x > 4.1)
        .count();
    assert!(latest > 6000, "{latest}");
}
