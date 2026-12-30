//! Stains and decals: thin things on top of other surfaces.
//!
//! They are painted into a map of the screen after the depth pass, and the surfaces look up
//! there what covers them. That way, they are lit exactly like what is below.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec4};

use crate::{
    TextureHandle,
    gpu_util::{bind_group, layout, render_target, shader, uniform_binding},
    liquid::LiquidSimulation,
    solids::Solids,
};

/// A picture on a surface, such as a bullet hole, a sign or a crack.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decal {
    /// Its alpha is how much it covers. Everything if there is none.
    pub texture: Option<TextureHandle>,
    /// Multiplies the texture.
    pub color: Vec4,
    /// Of the surface, where it is covered. From 0 to 1.
    pub roughness: f32,
}

impl Default for Decal {
    fn default() -> Self {
        Self {
            texture: None,
            color: Vec4::ONE,
            roughness: 0.8,
        }
    }
}

/// A decal and where it is.
#[derive(Clone, Copy, Debug)]
pub struct DecalInstance {
    pub decal: Decal,
    /// Moves a cube with a size of 1 to where the picture is. It covers all surfaces inside
    /// that cube which face along its Y axis. The top of the picture is toward -Z.
    pub transform: Mat4,
}

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const FINISH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;

/// Mirrors the inputs of `vs_decal`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DecalRaw {
    /// The first three rows.
    model: [Vec4; 3],
    inverse: [Vec4; 3],
    color: Vec4,
    roughness: Vec4,
}

pub(crate) struct Details {
    stain_pipeline: wgpu::RenderPipeline,
    stain_layout: wgpu::BindGroupLayout,
    decal_pipeline: wgpu::RenderPipeline,
    decal_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    instances: wgpu::Buffer,
}

/// The maps for one screen size.
pub(crate) struct DetailTargets {
    pub color: wgpu::TextureView,
    /// Roughness and opacity.
    pub finish: wgpu::TextureView,
    frame: wgpu::BindGroup,
}

impl Details {
    pub fn new(device: &wgpu::Device) -> Self {
        let common = include_str!("shaders/common.wgsl");
        let details = include_str!("shaders/details.wgsl");
        let stains = shader(
            device,
            "stains",
            &[
                common,
                details,
                include_str!("shaders/liquid_types.wgsl"),
                include_str!("shaders/solids.wgsl"),
                include_str!("shaders/stains.wgsl"),
            ],
        );
        let decals = shader(
            device,
            "decals",
            &[common, details, include_str!("shaders/decals.wgsl")],
        );
        let depth = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: true,
        };
        let storage = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let uniform = uniform_binding(false);
        let stain_layout = layout(
            device,
            "stains",
            both,
            [uniform, depth, uniform, storage, storage],
        );
        let decal_layout = layout(device, "decals", both, [uniform, depth]);
        let texture_layout = layout(
            device,
            "decal texture",
            wgpu::ShaderStages::FRAGMENT,
            [
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ],
        );

        let create = |module: &wgpu::ShaderModule, name: &str, layouts: &[_], buffers: &[_]| {
            let blended = |format| {
                Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(
                    &device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some(name),
                        bind_group_layouts: layouts,
                        ..Default::default()
                    }),
                ),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(&format!("vs_{name}")),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    // Works even if the camera is inside of a decal.
                    cull_mode: (!buffers.is_empty()).then_some(wgpu::Face::Back),
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(&format!("fs_{name}")),
                    compilation_options: Default::default(),
                    targets: &[blended(COLOR_FORMAT), blended(FINISH_FORMAT)],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        const ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4,
        ];
        let instance = Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<DecalRaw>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBUTES,
        });
        Self {
            stain_pipeline: create(&stains, "stain", &[Some(&stain_layout)], &[]),
            decal_pipeline: create(
                &decals,
                "decal",
                &[Some(&decal_layout), Some(&texture_layout)],
                &[instance],
            ),
            stain_layout,
            decal_layout,
            texture_layout,
            instances: create_buffer(device, 64),
        }
    }

    pub fn create_targets(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        frame: &wgpu::Buffer,
        depth: &wgpu::TextureView,
    ) -> DetailTargets {
        let target = |label, format| {
            render_target(device, label, size, 1, format).create_view(&Default::default())
        };
        DetailTargets {
            color: target("detail color", COLOR_FORMAT),
            finish: target("detail finish", FINISH_FORMAT),
            frame: bind_group(
                device,
                "decals",
                &self.decal_layout,
                &[
                    (0, frame.as_entire_binding()),
                    (1, wgpu::BindingResource::TextureView(depth)),
                ],
            ),
        }
    }

    /// `texture` finds the view and sampler of a texture.
    #[expect(clippy::too_many_arguments)]
    pub fn draw<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        targets: &DetailTargets,
        frame: &wgpu::Buffer,
        depth: &wgpu::TextureView,
        decals: &[DecalInstance],
        stains: Option<(&LiquidSimulation, &Solids)>,
        texture: impl Fn(Option<TextureHandle>) -> (&'a wgpu::TextureView, &'a wgpu::Sampler),
    ) {
        use wgpu::BindingResource::{Sampler, TextureView};
        // Those without a size cover nothing.
        let decals = decals.iter().filter(|instance| {
            let size = instance.transform.determinant().abs();
            size.is_finite() && size > 0.0
        });
        let decals: Vec<_> = decals.collect();
        let raw: Vec<_> = decals.iter().map(|decal| DecalRaw::new(decal)).collect();
        if (raw.len() * size_of::<DecalRaw>()) as u64 > self.instances.size() {
            self.instances = create_buffer(device, raw.len().next_power_of_two());
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&raw));

        let attachment = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("details"),
            color_attachments: &[attachment(&targets.color), attachment(&targets.finish)],
            ..Default::default()
        });
        if !decals.is_empty() {
            pass.set_pipeline(&self.decal_pipeline);
            pass.set_bind_group(0, &targets.frame, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            let mut first = 0;
            for group in decals.chunk_by(|a, b| a.decal.texture == b.decal.texture) {
                let (view, sampler) = texture(group[0].decal.texture);
                let resources = [(0, TextureView(view)), (1, Sampler(sampler))];
                let texture = bind_group(device, "decal", &self.texture_layout, &resources);
                pass.set_bind_group(1, &texture, &[]);
                let end = first + group.len() as u32;
                pass.draw(0..36, first..end);
                first = end;
            }
        }
        if let Some((liquid, solids)) = stains {
            let resources = [
                (0, frame.as_entire_binding()),
                (1, TextureView(depth)),
                (2, liquid.settings.as_entire_binding()),
                (3, solids.buffer.as_entire_binding()),
                (4, liquid.stains.as_entire_binding()),
            ];
            let group = bind_group(device, "stains", &self.stain_layout, &resources);
            pass.set_pipeline(&self.stain_pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw_indirect(&liquid.arguments, LiquidSimulation::DRAW_STAINS);
        }
    }
}

impl DecalRaw {
    fn new(instance: &DecalInstance) -> Self {
        let rows = |matrix: Mat4| [matrix.row(0), matrix.row(1), matrix.row(2)];
        Self {
            model: rows(instance.transform),
            inverse: rows(instance.transform.inverse()),
            color: instance.decal.color,
            roughness: Vec4::X * instance.decal.roughness,
        }
    }
}

fn create_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("decals"),
        size: (capacity * size_of::<DecalRaw>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
