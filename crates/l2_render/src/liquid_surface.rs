//! Draws liquids as smooth surfaces (screen space fluid rendering, van der Laan et al. 2009).

use crate::{
    gpu_util::{
        HDR_FORMAT, bind_group, extent, fullscreen_pass, layout, render_target, shader, texture,
        uniform_binding,
    },
    liquid::LiquidSimulation,
    pipelines::DEPTH_FORMAT,
};

const DISTANCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;

pub(crate) struct LiquidSurface {
    splat_layout: wgpu::BindGroupLayout,
    front: wgpu::RenderPipeline,
    body: wgpu::RenderPipeline,
    smooth: [wgpu::RenderPipeline; 2],
    surface_layout: wgpu::BindGroupLayout,
    surface: wgpu::RenderPipeline,
    targets: Option<Targets>,
}

/// The textures for one screen size.
struct Targets {
    size: (u32, u32),
    /// The depth buffer of the particles alone.
    depth: wgpu::TextureView,
    /// How far away the surface is, and the same after smoothing it in one direction.
    fronts: [wgpu::TextureView; 2],
    blocked: wgpu::TextureView,
    color: wgpu::TextureView,
    behind: wgpu::Texture,
    smooth: [wgpu::BindGroup; 2],
    surface: wgpu::BindGroup,
}

impl LiquidSurface {
    pub fn new(
        device: &wgpu::Device,
        frame_layout: &wgpu::BindGroupLayout,
        lighting_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let common = include_str!("shaders/common.wgsl");
        let splat = shader(
            device,
            "liquid splats",
            &[
                common,
                include_str!("shaders/liquid_types.wgsl"),
                include_str!("shaders/liquid_splat.wgsl"),
            ],
        );
        let smooth = shader(
            device,
            "liquid smoothing",
            &[common, include_str!("shaders/liquid_smooth.wgsl")],
        );
        let surface = shader(
            device,
            "liquid surface",
            &[
                common,
                include_str!("shaders/shadows.wgsl"),
                include_str!("shaders/lighting.wgsl"),
                include_str!("shaders/liquid_surface.wgsl"),
            ],
        );
        let splat_layout = layout(
            device,
            "liquid splats",
            wgpu::ShaderStages::VERTEX_FRAGMENT,
            [
                uniform_binding(false),
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: true,
                },
                uniform_binding(false),
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ],
        );
        let unfiltered = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: false },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let surface_layout = layout(
            device,
            "liquid surface",
            wgpu::ShaderStages::FRAGMENT,
            [unfiltered; 4],
        );

        let pipeline_layout = |label, layouts: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                ..Default::default()
            })
        };
        let splats = pipeline_layout("liquid splats", &[Some(&splat_layout)]);
        let surfaces = pipeline_layout(
            "liquid surface",
            &[
                Some(frame_layout),
                Some(&surface_layout),
                Some(lighting_layout),
            ],
        );
        let create = |module, layout, vertex, fragment, targets: &[_], depth| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout,
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: depth,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets,
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let nearest = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            // Reversed Z: nearer fragments have greater depth.
            depth_compare: Some(wgpu::CompareFunction::Greater),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let sum = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let summed = Some(wgpu::ColorTargetState {
            format: HDR_FORMAT,
            blend: Some(wgpu::BlendState {
                color: sum,
                alpha: sum,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        });
        let distance = Some(wgpu::ColorTargetState::from(DISTANCE_FORMAT));
        Self {
            front: create(
                &splat,
                Some(&splats),
                "vs_splat",
                "fs_front",
                std::slice::from_ref(&distance),
                Some(nearest),
            ),
            body: create(
                &splat,
                Some(&splats),
                "vs_splat",
                "fs_body",
                &[summed.clone(), summed],
                None,
            ),
            smooth: ["fs_smooth_x", "fs_smooth_y"].map(|entry_point| {
                create(
                    &smooth,
                    None,
                    "fullscreen",
                    entry_point,
                    std::slice::from_ref(&distance),
                    None,
                )
            }),
            surface: create(
                &surface,
                Some(&surfaces),
                "fullscreen",
                "fs_surface",
                &[Some(HDR_FORMAT.into())],
                None,
            ),
            splat_layout,
            surface_layout,
            targets: None,
        }
    }

    fn create_targets(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        frame: &wgpu::Buffer,
    ) -> Targets {
        use wgpu::BindingResource::TextureView;
        let target = |label, format| {
            render_target(device, label, size, 1, format).create_view(&Default::default())
        };
        let fronts =
            ["liquid front", "smoothed liquid front"].map(|label| target(label, DISTANCE_FORMAT));
        let blocked = target("light blocked by liquid", HDR_FORMAT);
        let color = target("liquid color", HDR_FORMAT);
        let behind = texture(
            device,
            "behind liquid",
            extent(size.0, size.1, 1),
            1,
            HDR_FORMAT,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let smooth = |index: usize| {
            bind_group(
                device,
                "liquid smoothing",
                &self.smooth[index].get_bind_group_layout(0),
                &[
                    (0, frame.as_entire_binding()),
                    (1, TextureView(&fronts[index])),
                ],
            )
        };
        let surface = bind_group(
            device,
            "liquid surface",
            &self.surface_layout,
            &[
                (0, TextureView(&fronts[0])),
                (1, TextureView(&blocked)),
                (2, TextureView(&color)),
                (3, TextureView(&behind.create_view(&Default::default()))),
            ],
        );
        Targets {
            size,
            depth: target("liquid depth", DEPTH_FORMAT),
            smooth: [smooth(0), smooth(1)],
            surface,
            fronts,
            blocked,
            color,
            behind,
        }
    }

    /// How far away the surface was in each pixel that was drawn last, or 0.
    pub fn front(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref().map(|targets| &targets.fronts[0])
    }

    /// Draws on top of `scene`. `view` is the bind group of the camera with its offset, and
    /// `lighting` the one that meshes use.
    #[expect(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        liquid: &LiquidSimulation,
        frame: &wgpu::Buffer,
        depth: &wgpu::TextureView,
        scene: (&wgpu::Texture, &wgpu::TextureView),
        view: &wgpu::BindGroup,
        lighting: &wgpu::BindGroup,
    ) {
        let size = (scene.0.width(), scene.0.height());
        let targets = match self.targets.take() {
            Some(targets) if targets.size == size => targets,
            _ => self.create_targets(device, size, frame),
        };
        let splats = bind_group(
            device,
            "liquid splats",
            &self.splat_layout,
            &[
                (0, frame.as_entire_binding()),
                (1, wgpu::BindingResource::TextureView(depth)),
                (2, liquid.settings.as_entire_binding()),
                (3, liquid.particles.as_entire_binding()),
            ],
        );
        let empty = |view| {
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
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("liquid front"),
                color_attachments: &[empty(&targets.fronts[0])],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.front);
            pass.set_bind_group(0, &splats, &[]);
            pass.draw_indirect(&liquid.arguments, LiquidSimulation::DRAW_PARTICLES);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("liquid body"),
                color_attachments: &[empty(&targets.blocked), empty(&targets.color)],
                ..Default::default()
            });
            pass.set_pipeline(&self.body);
            pass.set_bind_group(0, &splats, &[]);
            pass.draw_indirect(&liquid.arguments, LiquidSimulation::DRAW_PARTICLES);
        }
        for _ in 0..2 {
            for direction in 0..2 {
                fullscreen_pass(
                    encoder,
                    "liquid smoothing",
                    &targets.fronts[1 - direction],
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    &self.smooth[direction],
                    &targets.smooth[direction],
                );
            }
        }
        encoder.copy_texture_to_texture(
            scene.0.as_image_copy(),
            targets.behind.as_image_copy(),
            extent(size.0, size.1, 1),
        );
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("liquid surface"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: scene.1,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.surface);
            pass.set_bind_group(0, view, &[0]);
            pass.set_bind_group(1, &targets.surface, &[]);
            pass.set_bind_group(2, lighting, &[]);
            pass.draw(0..3, 0..1);
        }
        self.targets = Some(targets);
    }
}
