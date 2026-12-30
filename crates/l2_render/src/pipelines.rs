//! The pipelines and bind group layouts for drawing meshes and the sky.

use bytemuck::{Pod, Zeroable};
use glam::Mat3;

use crate::{
    Vertex,
    gpu_util::{HDR_FORMAT, shader},
    shadows,
};

pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Samples per pixel, which smooth the edges of objects.
pub(crate) const SAMPLES: u32 = 4;

const MATERIAL_TEXTURES: u32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct InstanceRaw {
    // Not a `Mat4`, whose 16-byte alignment would leave a gap at the end.
    pub model: [[f32; 4]; 4],
    pub normal: Mat3,
}

impl InstanceRaw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
        7 => Float32x3, 8 => Float32x3, 9 => Float32x3,
    ];
}

pub(crate) struct Pipelines {
    pub frame_layout: wgpu::BindGroupLayout,
    pub material_layout: wgpu::BindGroupLayout,
    pub lighting_layout: wgpu::BindGroupLayout,
    /// Indexed by whether the material has holes.
    pub shadow: [wgpu::RenderPipeline; 2],
    /// Indexed by whether the material has holes, whether the transform mirrors
    /// the mesh, and whether the material is double-sided.
    pub depth: [[[wgpu::RenderPipeline; 2]; 2]; 2],
    /// Indexed like `depth`, without the holes.
    pub color: [[wgpu::RenderPipeline; 2]; 2],
    pub sky: wgpu::RenderPipeline,
}

impl Pipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        let frame_layout = create_frame_layout(device);
        let material_layout = create_material_layout(device);
        let lighting_layout = create_lighting_layout(device);
        let common = include_str!("shaders/common.wgsl");
        let mesh = shader(
            device,
            "mesh",
            &[
                common,
                include_str!("shaders/mesh.wgsl"),
                include_str!("shaders/shadows.wgsl"),
                include_str!("shaders/forward.wgsl"),
            ],
        );
        let sky = shader(device, "sky", &[common, include_str!("shaders/sky.wgsl")]);

        let pipeline_layout = |label, layouts: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                ..Default::default()
            })
        };
        let depth_only = pipeline_layout("depth", &[Some(&frame_layout), Some(&material_layout)]);
        let color = pipeline_layout(
            "color",
            &[
                Some(&frame_layout),
                Some(&material_layout),
                Some(&lighting_layout),
            ],
        );

        let create = |desc: MeshPipeline| desc.create(device, &mesh);
        let faces = |mirrored: bool, double_sided: bool| {
            let front = if mirrored {
                wgpu::FrontFace::Cw
            } else {
                wgpu::FrontFace::Ccw
            };
            (front, (!double_sided).then_some(wgpu::Face::Back))
        };
        Self {
            shadow: [false, true].map(|cutout| {
                create(MeshPipeline {
                    label: "shadow",
                    layout: &depth_only,
                    fragment: cutout.then_some(("fs_cutout", &[])),
                    // Both sides of a surface cast shadows.
                    faces: faces(false, true),
                    depth: depth_state(
                        shadows::MAP_FORMAT,
                        wgpu::CompareFunction::Less,
                        // Steep surfaces need more distance from their own shadow.
                        wgpu::DepthBiasState {
                            slope_scale: 1.5,
                            ..Default::default()
                        },
                    ),
                    samples: 1,
                })
            }),
            depth: [false, true].map(|cutout| {
                [false, true].map(|mirrored| {
                    [false, true].map(|double_sided| {
                        create(MeshPipeline {
                            label: "depth",
                            layout: &depth_only,
                            fragment: cutout.then_some(("fs_cutout", &[])),
                            faces: faces(mirrored, double_sided),
                            // Reversed Z: nearer fragments have greater depth.
                            depth: depth_state(
                                DEPTH_FORMAT,
                                wgpu::CompareFunction::Greater,
                                Default::default(),
                            ),
                            samples: SAMPLES,
                        })
                    })
                })
            }),
            color: [false, true].map(|mirrored| {
                [false, true].map(|double_sided| {
                    create(MeshPipeline {
                        label: "color",
                        layout: &color,
                        fragment: Some(("fs_main", &[Some(HDR_FORMAT.into())])),
                        faces: faces(mirrored, double_sided),
                        // The depth pass has already found the visible surfaces.
                        depth: wgpu::DepthStencilState {
                            depth_write_enabled: Some(false),
                            ..depth_state(
                                DEPTH_FORMAT,
                                wgpu::CompareFunction::Equal,
                                Default::default(),
                            )
                        },
                        samples: SAMPLES,
                    })
                })
            }),
            sky: create_sky_pipeline(device, &sky),
            frame_layout,
            material_layout,
            lighting_layout,
        }
    }
}

struct MeshPipeline<'a> {
    label: &'a str,
    layout: &'a wgpu::PipelineLayout,
    /// The entry point and color targets, or `None` to only write depth.
    fragment: Option<(&'a str, &'a [Option<wgpu::ColorTargetState>])>,
    faces: (wgpu::FrontFace, Option<wgpu::Face>),
    depth: wgpu::DepthStencilState,
    samples: u32,
}

impl MeshPipeline<'_> {
    fn create(self, device: &wgpu::Device, module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(self.label),
            layout: Some(self.layout),
            vertex: wgpu::VertexState {
                module,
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
                front_face: self.faces.0,
                cull_mode: self.faces.1,
                ..Default::default()
            },
            depth_stencil: Some(self.depth),
            multisample: multisample(self.samples),
            fragment: self
                .fragment
                .map(|(entry_point, targets)| wgpu::FragmentState {
                    module,
                    entry_point: Some(entry_point),
                    compilation_options: Default::default(),
                    targets,
                }),
            multiview_mask: None,
            cache: None,
        })
    }
}

fn create_sky_pipeline(device: &wgpu::Device, module: &wgpu::ShaderModule) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("sky"),
        layout: None,
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        // Only where nothing else was drawn.
        depth_stencil: Some(wgpu::DepthStencilState {
            depth_write_enabled: Some(false),
            ..depth_state(
                DEPTH_FORMAT,
                wgpu::CompareFunction::Equal,
                Default::default(),
            )
        }),
        multisample: multisample(SAMPLES),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fs_sky"),
            compilation_options: Default::default(),
            targets: &[Some(HDR_FORMAT.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn multisample(count: u32) -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count,
        ..Default::default()
    }
}

fn depth_state(
    format: wgpu::TextureFormat,
    compare: wgpu::CompareFunction,
    bias: wgpu::DepthBiasState,
) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format,
        depth_write_enabled: Some(true),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias,
    }
}

fn layout(
    device: &wgpu::Device,
    label: &str,
    visibility: wgpu::ShaderStages,
    bindings: impl IntoIterator<Item = wgpu::BindingType>,
) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = (0..)
        .zip(bindings)
        .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        })
        .collect();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries,
    })
}

fn uniform_binding(has_dynamic_offset: bool) -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset,
        min_binding_size: None,
    }
}

fn texture_binding(
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindingType {
    wgpu::BindingType::Texture {
        sample_type,
        view_dimension,
        multisampled: false,
    }
}

const FILTERABLE: wgpu::TextureSampleType = wgpu::TextureSampleType::Float { filterable: true };

fn create_frame_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    layout(
        device,
        "frame",
        wgpu::ShaderStages::VERTEX_FRAGMENT,
        [uniform_binding(false), uniform_binding(true)],
    )
}

fn create_material_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture = [
        texture_binding(FILTERABLE, wgpu::TextureViewDimension::D2),
        wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
    ];
    let textures = (0..MATERIAL_TEXTURES).flat_map(|_| texture);
    layout(
        device,
        "material",
        wgpu::ShaderStages::FRAGMENT,
        std::iter::once(uniform_binding(false)).chain(textures),
    )
}

fn create_lighting_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::TextureViewDimension::{Cube, CubeArray, D2, D2Array};
    layout(
        device,
        "lighting",
        wgpu::ShaderStages::FRAGMENT,
        [
            texture_binding(wgpu::TextureSampleType::Depth, D2Array),
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            texture_binding(FILTERABLE, Cube),
            texture_binding(FILTERABLE, Cube),
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            texture_binding(FILTERABLE, D2),
            texture_binding(FILTERABLE, D2),
            uniform_binding(false),
            texture_binding(wgpu::TextureSampleType::Depth, CubeArray),
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
        ],
    )
}
