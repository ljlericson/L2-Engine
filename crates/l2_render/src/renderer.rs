use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Mat4, Vec3};
use wgpu::util::DeviceExt;

use crate::{GpuContext, MeshData, Scene, Vertex};

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Refers to a mesh uploaded with [`Renderer::add_mesh`]. Only valid for the
/// renderer that returned it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MeshHandle(u32);

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

/// Mirrors `Globals` in `forward.wgsl`, where each vec3 is aligned to 16 bytes.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_projection: Mat4,
    to_sun: Vec3,
    _pad0: f32,
    sun_color: Vec3,
    _pad1: f32,
    ambient: Vec3,
    _pad2: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: Mat4,
    normal: Mat3,
    color: Vec3,
}

impl InstanceRaw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
        2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4,
        6 => Float32x3, 7 => Float32x3, 8 => Float32x3,
        9 => Float32x3,
    ];
}

/// Draws scenes with a single forward pass.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    meshes: Vec<GpuMesh>,
    instances: wgpu::Buffer,
    depth: Option<wgpu::Texture>,
}

impl Renderer {
    /// Creates a renderer that draws into targets of the given format.
    pub fn new(gpu: &GpuContext, target_format: wgpu::TextureFormat) -> Self {
        let device = gpu.device.clone();

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });

        let pipeline = create_pipeline(&device, &globals_layout, target_format);
        let instances = create_instance_buffer(&device, 64);

        Self {
            device,
            queue: gpu.queue.clone(),
            pipeline,
            globals,
            globals_bind_group,
            meshes: Vec::new(),
            instances,
            depth: None,
        }
    }

    pub fn add_mesh(&mut self, mesh: &MeshData) -> MeshHandle {
        let buffer = |label, contents, usage| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage,
                })
        };
        let gpu_mesh = GpuMesh {
            vertices: buffer(
                "mesh vertices",
                bytemuck::cast_slice(&mesh.vertices),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                "mesh indices",
                bytemuck::cast_slice(&mesh.indices),
                wgpu::BufferUsages::INDEX,
            ),
            index_count: mesh.indices.len() as u32,
        };
        self.meshes.push(gpu_mesh);
        MeshHandle(self.meshes.len() as u32 - 1)
    }

    /// Draws `scene` into `target`, whose size in pixels must be `size`.
    pub fn render(&mut self, target: &wgpu::TextureView, size: (u32, u32), scene: &Scene) {
        let aspect = size.0 as f32 / size.1 as f32;
        let globals = Globals {
            view_projection: scene.camera.view_projection(aspect),
            to_sun: -scene.sun.direction.normalize_or_zero(),
            sun_color: scene.sun.color,
            ambient: scene.ambient,
            ..Zeroable::zeroed()
        };
        self.queue
            .write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        // Group instances by mesh so each mesh needs only one draw call.
        let mut sorted: Vec<_> = scene.instances.iter().collect();
        sorted.sort_by_key(|instance| instance.mesh);
        self.upload_instances(
            &sorted
                .iter()
                .map(|instance| InstanceRaw {
                    model: instance.transform,
                    normal: normal_matrix(instance.transform),
                    color: instance.color,
                })
                .collect::<Vec<_>>(),
        );

        let depth_view = self.depth_view(size);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("forward"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color(scene.clear_color)),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        // Reversed Z: 0 is infinitely far away.
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });

            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
            pass.set_vertex_buffer(1, self.instances.slice(..));

            let mut first = 0;
            for batch in sorted.chunk_by(|a, b| a.mesh == b.mesh) {
                let mesh = &self.meshes[batch[0].mesh.0 as usize];
                let end = first + batch.len() as u32;
                if mesh.index_count > 0 {
                    pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.index_count, 0, first..end);
                }
                first = end;
            }
        }
        self.queue.submit([encoder.finish()]);
    }

    fn upload_instances(&mut self, instances: &[InstanceRaw]) {
        let bytes: &[u8] = bytemuck::cast_slice(instances);
        if bytes.len() as u64 > self.instances.size() {
            // Growing geometrically keeps reallocation rare as a scene fills up.
            self.instances =
                create_instance_buffer(&self.device, instances.len().next_power_of_two());
        }
        self.queue.write_buffer(&self.instances, 0, bytes);
    }

    /// Returns a depth buffer matching `size`, recreating it after a resize.
    fn depth_view(&mut self, (width, height): (u32, u32)) -> wgpu::TextureView {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        self.depth
            .take_if(|depth| depth.width() != width || depth.height() != height);
        self.depth
            .get_or_insert_with(|| {
                self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("depth"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: DEPTH_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
            })
            .create_view(&Default::default())
    }
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("instances"),
        size: (capacity * size_of::<InstanceRaw>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_pipeline(
    device: &wgpu::Device,
    globals_layout: &wgpu::BindGroupLayout,
    target_format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::include_wgsl!("forward.wgsl"));
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("forward"),
        bind_group_layouts: &[Some(globals_layout)],
        ..Default::default()
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("forward"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &Vertex::ATTRIBUTES,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<InstanceRaw>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &InstanceRaw::ATTRIBUTES,
                }),
            ],
        },
        primitive: wgpu::PrimitiveState {
            cull_mode: Some(wgpu::Face::Back),
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            // Reversed Z: nearer fragments have greater depth.
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(target_format.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn clear_color(color: Vec3) -> wgpu::Color {
    let [r, g, b] = color.to_array().map(f64::from);
    wgpu::Color { r, g, b, a: 1.0 }
}

/// The matrix that keeps normals perpendicular to surfaces under non-uniform
/// scale. This is the inverse transpose up to a positive factor (the shader
/// normalizes), built from cross products so that flattening an axis to zero
/// does not divide by zero.
fn normal_matrix(transform: Mat4) -> Mat3 {
    let m = Mat3::from_mat4(transform);
    let sign = if m.determinant() < 0.0 { -1.0 } else { 1.0 };
    Mat3::from_cols(
        m.y_axis.cross(m.z_axis) * sign,
        m.z_axis.cross(m.x_axis) * sign,
        m.x_axis.cross(m.y_axis) * sign,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn normal_matrix_matches_inverse_transpose_direction() {
        for scale in [Vec3::new(1.0, 4.0, 0.5), Vec3::new(-2.0, 1.0, 3.0)] {
            let transform = Mat4::from_scale_rotation_translation(
                scale,
                Quat::from_rotation_y(0.7),
                Vec3::new(5.0, 6.0, 7.0),
            );
            let n = Vec3::new(1.0, 2.0, 3.0);
            let expected = Mat3::from_mat4(transform).inverse().transpose() * n;
            let actual = normal_matrix(transform) * n;
            assert!(actual.normalize().abs_diff_eq(expected.normalize(), 1e-5));
        }
    }
}
