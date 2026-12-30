//! Moves the vertices of characters along with their bones.
//!
//! This happens once per frame, in a compute shader that writes ordinary vertices. All
//! the passes that draw meshes, such as those for shadows, can then use the result
//! without knowing about bones.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use crate::{
    Bounds, MeshData, MeshHandle, Vertex,
    gpu_util::{bind_group, layout, shader, uniform_binding, uniform_buffer},
    scene::SkinInstance,
};

/// What a mesh needs to follow bones.
pub(crate) struct GpuSkin {
    bind_group: wgpu::BindGroup,
    vertex_count: u32,
    /// For each bone that moves anything, a box around what it moves.
    bounds: Vec<(usize, Bounds)>,
}

impl GpuSkin {
    /// The box around the mesh when it follows these bones, which must not be empty.
    pub fn bounds(&self, bones: &[Mat4]) -> Option<Bounds> {
        // Every vertex lies between the places where its bones would take it.
        let corners = self.bounds.iter().flat_map(|(bone, bounds)| {
            let matrix = bones[(*bone).min(bones.len() - 1)];
            bounds
                .corners()
                .map(|corner| matrix.transform_point3(corner))
        });
        Bounds::around(corners)
    }
}

fn bone_bounds(mesh: &MeshData) -> Vec<(usize, Bounds)> {
    let mut bounds: Vec<Option<Bounds>> = Vec::new();
    for (vertex, skin) in mesh.vertices.iter().zip(&mesh.skin) {
        for (bone, weight) in skin.bones.iter().zip(skin.weights) {
            let bone = usize::from(*bone);
            if weight == 0.0 {
                continue;
            }
            if bounds.len() <= bone {
                bounds.resize(bone + 1, None);
            }
            let point = Bounds {
                min: vertex.position,
                max: vertex.position,
            };
            bounds[bone] = Some(bounds[bone].map_or(point, |known| known.union(point)));
        }
    }
    let bounds = bounds.into_iter().enumerate();
    bounds
        .filter_map(|(bone, bounds)| Some((bone, bounds?)))
        .collect()
}

/// Mirrors `Job` in `skinning.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct JobRaw {
    first_bone: u32,
    bone_count: u32,
    first_vertex: u32,
    vertex_count: u32,
}

pub(crate) struct Skinning {
    pipeline: wgpu::ComputePipeline,
    frame_layout: wgpu::BindGroupLayout,
    mesh_layout: wgpu::BindGroupLayout,
    jobs: wgpu::Buffer,
    job_stride: u32,
    bones: wgpu::Buffer,
    /// The moved vertices of all characters in the frame.
    pub vertices: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// What to do in the current frame.
    pending: Vec<(MeshHandle, JobRaw)>,
    vertex_count: u32,
    max_vertices: u32,
    warned: bool,
}

const WORKGROUP_SIZE: u32 = 64;
/// In one direction. Every device can do this many.
const MAX_WORKGROUPS: u32 = 65535;
const VERTEX_SIZE: u64 = size_of::<Vertex>() as u64;

impl Skinning {
    pub fn new(device: &wgpu::Device) -> Self {
        let storage = |read_only| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let compute = wgpu::ShaderStages::COMPUTE;
        let frame_layout = layout(
            device,
            "skinning",
            compute,
            [uniform_binding(true), storage(true), storage(false)],
        );
        let mesh_layout = layout(device, "skin", compute, [storage(true), storage(true)]);
        let module = shader(device, "skinning", &[include_str!("shaders/skinning.wgsl")]);
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("skinning"),
            layout: Some(
                &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("skinning"),
                    bind_group_layouts: &[Some(&frame_layout), Some(&mesh_layout)],
                    ..Default::default()
                }),
            ),
            module: &module,
            entry_point: Some("cs_skin"),
            compilation_options: Default::default(),
            cache: None,
        });

        let limits = device.limits();
        let job_stride = (size_of::<JobRaw>() as u32)
            .next_multiple_of(limits.min_uniform_buffer_offset_alignment);
        let largest = limits
            .max_buffer_size
            .min(u64::from(limits.max_storage_buffer_binding_size));
        // Something has to be bound even if there are no characters.
        let jobs = uniform_buffer(device, "skinning jobs", u64::from(job_stride));
        let bones = create_bone_buffer(device, 1);
        let vertices = create_vertex_buffer(device, 1);
        Self {
            bind_group: bind(device, &frame_layout, &jobs, &bones, &vertices),
            pipeline,
            frame_layout,
            mesh_layout,
            jobs,
            job_stride,
            bones,
            vertices,
            pending: Vec::new(),
            vertex_count: 0,
            max_vertices: u32::try_from(largest / VERTEX_SIZE).unwrap_or(u32::MAX),
            warned: false,
        }
    }

    /// Both buffers must be usable as storage and must not be empty.
    pub fn create_skin(
        &self,
        device: &wgpu::Device,
        mesh: &MeshData,
        vertices: &wgpu::Buffer,
        skin: &wgpu::Buffer,
    ) -> GpuSkin {
        let resources = [
            (0, vertices.as_entire_binding()),
            (1, skin.as_entire_binding()),
        ];
        GpuSkin {
            bind_group: bind_group(device, "skin", &self.mesh_layout, &resources),
            vertex_count: mesh.vertices.len() as u32,
            bounds: bone_bounds(mesh),
        }
    }

    /// Forgets the previous frame.
    pub fn start(&mut self) {
        self.pending.clear();
        self.vertex_count = 0;
    }

    /// Returns where the vertices will be in `vertices`, or `None` if there is no more
    /// room.
    pub fn add(&mut self, mesh: MeshHandle, skin: &GpuSkin, bones: SkinInstance) -> Option<i32> {
        let first_vertex = self.vertex_count;
        let end = first_vertex.checked_add(skin.vertex_count);
        let Some(end) = end.filter(|end| *end <= self.max_vertices) else {
            if !std::mem::replace(&mut self.warned, true) {
                let limit = self.max_vertices;
                log::warn!("some characters are missing: this GPU can move {limit} vertices");
            }
            return None;
        };
        self.vertex_count = end;
        let job = JobRaw {
            first_bone: bones.first,
            bone_count: bones.count,
            first_vertex,
            vertex_count: skin.vertex_count,
        };
        self.pending.push((mesh, job));
        i32::try_from(first_vertex).ok()
    }

    /// Uploads what the frame needs.
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bones: &[Mat4]) {
        if self.pending.is_empty() {
            return;
        }
        let stride = self.job_stride as usize;
        let mut jobs = vec![0; stride * self.pending.len()];
        for ((_, job), slot) in self.pending.iter().zip(jobs.chunks_exact_mut(stride)) {
            slot[..size_of::<JobRaw>()].copy_from_slice(bytemuck::bytes_of(job));
        }
        let bones: &[u8] = bytemuck::cast_slice(bones);

        // Growing geometrically keeps reallocation rare as a scene fills up.
        let mut replaced = false;
        if jobs.len() as u64 > self.jobs.size() {
            let capacity = self.pending.len().next_power_of_two();
            self.jobs = uniform_buffer(device, "skinning jobs", (stride * capacity) as u64);
            replaced = true;
        }
        if bones.len() as u64 > self.bones.size() {
            let capacity = (bones.len() / size_of::<Mat4>()).next_power_of_two();
            self.bones = create_bone_buffer(device, capacity as u64);
            replaced = true;
        }
        if u64::from(self.vertex_count) * VERTEX_SIZE > self.vertices.size() {
            let capacity = self.vertex_count.checked_next_power_of_two();
            let capacity = capacity.map_or(self.max_vertices, |c| c.min(self.max_vertices));
            self.vertices = create_vertex_buffer(device, capacity);
            replaced = true;
        }
        if replaced {
            let layout = &self.frame_layout;
            self.bind_group = bind(device, layout, &self.jobs, &self.bones, &self.vertices);
        }
        queue.write_buffer(&self.jobs, 0, &jobs);
        queue.write_buffer(&self.bones, 0, bones);
    }

    pub fn run<'a>(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        skin: impl Fn(MeshHandle) -> Option<&'a GpuSkin>,
    ) {
        if self.pending.is_empty() {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("skinning"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        for (i, (mesh, job)) in self.pending.iter().enumerate() {
            let Some(skin) = skin(*mesh) else {
                continue;
            };
            pass.set_bind_group(0, &self.bind_group, &[i as u32 * self.job_stride]);
            pass.set_bind_group(1, &skin.bind_group, &[]);
            let groups = job.vertex_count.div_ceil(WORKGROUP_SIZE);
            let rows = groups.div_ceil(MAX_WORKGROUPS);
            pass.dispatch_workgroups(groups.min(MAX_WORKGROUPS), rows, 1);
        }
    }
}

fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    jobs: &wgpu::Buffer,
    bones: &wgpu::Buffer,
    vertices: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let job = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer: jobs,
        offset: 0,
        size: wgpu::BufferSize::new(size_of::<JobRaw>() as u64),
    });
    let resources = [
        (0, job),
        (1, bones.as_entire_binding()),
        (2, vertices.as_entire_binding()),
    ];
    bind_group(device, "skinning", layout, &resources)
}

fn create_bone_buffer(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("bones"),
        size: capacity * size_of::<Mat4>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_vertex_buffer(device: &wgpu::Device, capacity: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("moved vertices"),
        size: u64::from(capacity) * VERTEX_SIZE,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    })
}
