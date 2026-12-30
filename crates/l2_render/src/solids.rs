//! Simple shapes that particles and liquids bounce off, on the GPU.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3};

/// Something that liquids and particles cannot enter. It is not visible itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Solid {
    /// Must be the same in every frame, and different for every solid of the scene. Stains
    /// stick to it, and disappear along with it.
    pub id: u64,
    pub shape: SolidShape,
    pub position: Vec3,
    pub rotation: Quat,
    /// In m/s.
    pub velocity: Vec3,
    /// The rotation axis, with radians per second as its length.
    pub spin: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SolidShape {
    Sphere {
        radius: f32,
    },
    /// Extends along Y. The length is that of the straight part.
    Capsule {
        radius: f32,
        length: f32,
    },
    /// A box with the given side lengths.
    Cuboid {
        size: Vec3,
    },
    /// Everything below the XZ plane, without end.
    HalfSpace,
}

impl SolidShape {
    /// How far it extends from its center.
    fn reach(&self) -> f32 {
        match self {
            Self::Sphere { radius } => *radius,
            Self::Capsule { radius, length } => radius + length / 2.0,
            Self::Cuboid { size } => size.length() / 2.0,
            Self::HalfSpace => f32::INFINITY,
        }
    }
}

/// Mirrors the constant in `solids.wgsl`.
const MAX_SOLIDS: usize = 1024;

/// Mirrors `Solid` in `solids.wgsl`, which explains the fields.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SolidRaw {
    rotation: [f32; 4],
    position: [f32; 3],
    kind: u32,
    size: [f32; 3],
    radius: f32,
    velocity: [f32; 3],
    reach: f32,
    spin: [f32; 3],
    generation: u32,
}

/// The number of solids that matter, followed by where they are.
const LIST_WORDS: usize = 4 + MAX_SOLIDS;

/// Gives each solid a place that it keeps for as long as it is in the scene.
pub(crate) struct Solids {
    pub buffer: wgpu::Buffer,
    places: HashMap<u64, usize>,
    free: Vec<usize>,
    raw: Vec<SolidRaw>,
    warned: bool,
}

impl Solids {
    pub fn new(device: &wgpu::Device) -> Self {
        let size = LIST_WORDS * size_of::<u32>() + MAX_SOLIDS * size_of::<SolidRaw>();
        Self {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("solids"),
                size: size as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            places: HashMap::new(),
            free: (0..MAX_SOLIDS).rev().collect(),
            raw: vec![SolidRaw::zeroed(); MAX_SOLIDS],
            warned: false,
        }
    }

    /// `near` is a box that contains everything that could touch a solid. The others are
    /// only kept for their stains.
    pub fn update(&mut self, queue: &wgpu::Queue, solids: &[Solid], near: Option<[Vec3; 2]>) {
        let known: std::collections::HashSet<_> = solids.iter().map(|solid| solid.id).collect();
        self.places.retain(|id, place| {
            let keep = known.contains(id);
            if !keep {
                self.free.push(*place);
                self.raw[*place].kind = 0;
            }
            keep
        });

        let mut list = vec![0; LIST_WORDS];
        let mut count = 0;
        for solid in solids {
            let place = match self.places.get(&solid.id) {
                Some(place) => *place,
                None => {
                    let Some(place) = self.free.pop() else {
                        if !std::mem::replace(&mut self.warned, true) {
                            log::warn!("liquids ignore some objects: there are over {MAX_SOLIDS}");
                        }
                        continue;
                    };
                    // Stains of whatever was here before do not belong to this one.
                    self.raw[place].generation = self.raw[place].generation.wrapping_add(1);
                    self.places.insert(solid.id, place);
                    place
                }
            };
            let generation = self.raw[place].generation;
            self.raw[place] = SolidRaw::new(solid, generation);
            let matters = near.is_some_and(|[min, max]| {
                let closest = solid.position.clamp(min, max);
                closest.distance(solid.position) <= solid.shape.reach()
            });
            if matters {
                list[4 + count] = place as u32;
                count += 1;
            }
        }
        list[0] = count as u32;
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&list));
        let offset = (LIST_WORDS * size_of::<u32>()) as u64;
        queue.write_buffer(&self.buffer, offset, bytemuck::cast_slice(&self.raw));
    }
}

impl SolidRaw {
    fn new(solid: &Solid, generation: u32) -> Self {
        let (kind, size, radius) = match solid.shape {
            SolidShape::Sphere { radius } => (1, Vec3::ZERO, radius),
            SolidShape::Capsule { radius, length } => (1, Vec3::Y * length / 2.0, radius),
            SolidShape::Cuboid { size } => (2, size / 2.0, 0.0),
            SolidShape::HalfSpace => (3, Vec3::ZERO, 0.0),
        };
        Self {
            rotation: solid.rotation.normalize().to_array(),
            position: solid.position.to_array(),
            kind,
            size: size.to_array(),
            radius,
            velocity: solid.velocity.to_array(),
            reach: solid.shape.reach().min(1e30),
            spin: solid.spin.to_array(),
            generation,
        }
    }
}
