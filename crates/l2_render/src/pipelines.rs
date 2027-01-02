//! The pipelines and bind group layouts for drawing meshes and the sky.

use bytemuck::{Pod, Zeroable};
use glam::Mat3;

use crate::{
    Vertex,
    gpu_util::{HDR_FORMAT, layout, shader, uniform_binding},
    materials::TextureAccess,
    shadows,
};

pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Samples per pixel, which smooth the edges of objects.
pub(crate) const SAMPLES: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct InstanceRaw {
    // Not a `Mat4`, whose 16-byte alignment would leave a gap at the end.
    pub model: [[f32; 4]; 4],
    pub normal: Mat3,
    pub material: u32,
}

impl InstanceRaw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
        3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
        7 => Float32x3, 8 => Float32x3, 9 => Float32x3,
        10 => Uint32,
    ];
}

/// The files of a shader that draws the surfaces of meshes.
pub(crate) fn surface_shader(access: TextureAccess) -> Vec<&'static str> {
    let [start, textures] = access.shader();
    vec![
        start,
        include_str!("shaders/common.wgsl"),
        include_str!("shaders/mesh.wgsl"),
        textures,
        include_str!("shaders/shadows.wgsl"),
        include_str!("shaders/lighting.wgsl"),
        include_str!("shaders/forward.wgsl"),
    ]
}

pub(crate) struct Pipelines {
    pub texture_access: TextureAccess,
    pub frame_layout: wgpu::BindGroupLayout,
    pub material_layout: wgpu::BindGroupLayout,
    pub lighting_layout: wgpu::BindGroupLayout,
    /// Indexed by whether the material has holes.
    pub shadow: [wgpu::RenderPipeline; 2],
    /// For what can be seen through. Only dark parts have a shadow.
    pub dark_shadow: wgpu::RenderPipeline,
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
        let texture_access = TextureAccess::of(device);
        let material_layout = texture_access.create_layout(device);
        let lighting_layout = create_lighting_layout(device);
        let common = include_str!("shaders/common.wgsl");
        let mesh = shader(device, "mesh", &surface_shader(texture_access));
        let sky = shader(device, "sky", &[common, include_str!("shaders/sky.wgsl")]);

        let pipeline_layout = |label, layouts: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                ..Default::default()
            })
        };
        // What has no holes does not need its material for this, which allows to draw more of
        // it at once.
        let shape_only = pipeline_layout("shape", &[Some(&frame_layout)]);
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
        let shadow = |fragment: Option<&str>| {
            create(MeshPipeline {
                label: "shadow",
                layout: fragment.map_or(&shape_only, |_| &depth_only),
                vertex: "vs_main",
                fragment: fragment.map(|entry_point| (entry_point, &[][..])),
                // Both sides of a surface cast shadows.
                faces: faces(false, true),
                depth: Some(depth_state(
                    shadows::MAP_FORMAT,
                    wgpu::CompareFunction::Less,
                    // Steep surfaces need more distance from their own shadow.
                    wgpu::DepthBiasState {
                        slope_scale: 1.5,
                        ..Default::default()
                    },
                )),
                samples: 1,
            })
        };
        Self {
            shadow: [shadow(None), shadow(Some("fs_cutout"))],
            dark_shadow: shadow(Some("fs_dark")),
            depth: [false, true].map(|cutout| {
                [false, true].map(|mirrored| {
                    [false, true].map(|double_sided| {
                        create(MeshPipeline {
                            label: "depth",
                            layout: if cutout { &depth_only } else { &shape_only },
                            vertex: "vs_main",
                            fragment: cutout.then_some(("fs_cutout", &[])),
                            faces: faces(mirrored, double_sided),
                            // Reversed Z: nearer fragments have greater depth.
                            depth: Some(depth_state(
                                DEPTH_FORMAT,
                                wgpu::CompareFunction::Greater,
                                Default::default(),
                            )),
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
                        vertex: "vs_main",
                        fragment: Some(("fs_main", &[Some(HDR_FORMAT.into())])),
                        faces: faces(mirrored, double_sided),
                        // The depth pass has already found the visible surfaces.
                        depth: Some(wgpu::DepthStencilState {
                            depth_write_enabled: Some(false),
                            ..depth_state(
                                DEPTH_FORMAT,
                                wgpu::CompareFunction::Equal,
                                Default::default(),
                            )
                        }),
                        samples: SAMPLES,
                    })
                })
            }),
            sky: create_sky_pipeline(device, &sky),
            texture_access,
            frame_layout,
            material_layout,
            lighting_layout,
        }
    }
}

/// Which faces are in front, and which are left out.
pub(crate) fn faces(mirrored: bool, double_sided: bool) -> (wgpu::FrontFace, Option<wgpu::Face>) {
    let front = match mirrored {
        true => wgpu::FrontFace::Cw,
        false => wgpu::FrontFace::Ccw,
    };
    (front, (!double_sided).then_some(wgpu::Face::Back))
}

pub(crate) struct MeshPipeline<'a> {
    pub label: &'a str,
    pub layout: &'a wgpu::PipelineLayout,
    pub vertex: &'a str,
    /// The entry point and color targets, or `None` to only write depth.
    pub fragment: Option<(&'a str, &'a [Option<wgpu::ColorTargetState>])>,
    pub faces: (wgpu::FrontFace, Option<wgpu::Face>),
    pub depth: Option<wgpu::DepthStencilState>,
    pub samples: u32,
}

impl MeshPipeline<'_> {
    pub fn create(
        self,
        device: &wgpu::Device,
        module: &wgpu::ShaderModule,
    ) -> wgpu::RenderPipeline {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(self.label),
            layout: Some(self.layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some(self.vertex),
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
            depth_stencil: self.depth,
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

pub(crate) fn multisample(count: u32) -> wgpu::MultisampleState {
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

fn create_lighting_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    use wgpu::TextureViewDimension::{Cube, CubeArray, D2, D2Array};
    layout(
        device,
        "lighting",
        // Particles are lit once each, not in every pixel.
        wgpu::ShaderStages::VERTEX_FRAGMENT,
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
            texture_binding(FILTERABLE, D2),
            texture_binding(FILTERABLE, D2),
            texture_binding(FILTERABLE, D2Array),
        ],
    )
}
