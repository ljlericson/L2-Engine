//! What is needed to draw glass and other things that can be seen through.
//!
//! They are drawn after everything else, and one after the other, starting with the
//! farthest. Clear glass changes the color of what is already in the picture, so any number
//! of panes can be behind each other. Glass that bends or blurs what is behind it has to look
//! at the picture instead, which is copied for that whenever something was added to it.
//!
//! The light of the sun takes on the color of the glass that it goes through. Next to each
//! shadow map is another map for that.

use std::ops::Range;

use glam::{Mat4, Vec3};

use crate::{
    Bounds, Material, TextureHandle,
    camera::ViewVolume,
    gpu_util::{
        HDR_FORMAT, bind_group, extent, fullscreen_pipeline, layout, linear_sampler, render_target,
        shader, texture,
    },
    pipelines::{DEPTH_FORMAT, MeshPipeline, Pipelines, SAMPLES, faces, multisample},
    shadows::CASCADES,
};

/// The colors change slowly, so this is smaller than the shadow maps.
const TINT_MAP_SIZE: u32 = 1024;

/// How far beyond a surface the picture is still up to date, relative to its size. Glass
/// can bend light from there. Even farther away, only other glass is missing.
const MARGIN: f32 = 0.15;

/// Above this, glass visibly blurs what is behind it.
const CLEAR_ROUGHNESS: f32 = 0.1;

/// How something is drawn that can be seen through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Transparency {
    /// Covers a part of what is behind it.
    Blended,
    /// Changes the color of what is behind it.
    Clear,
    /// Bends or blurs what is behind it.
    Bending { blurs: bool },
}

impl Transparency {
    /// `None` if the material is opaque.
    pub fn of(material: &Material) -> Option<Self> {
        if material.transmission <= 0.0 || material.metallic >= 1.0 && !has_metal_map(material) {
            return material.blend.then_some(Self::Blended);
        }
        let blurs = material.roughness > CLEAR_ROUGHNESS && material.refractive_index > 1.0;
        Some(match blurs || material.thickness > 0.0 {
            true => Self::Bending { blurs },
            false => Self::Clear,
        })
    }
}

fn has_metal_map(material: &Material<TextureHandle>) -> bool {
    material.metallic_roughness_texture.is_some()
}

/// A part of the picture, from (-1, -1) to (1, 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Area {
    min: [f32; 2],
    max: [f32; 2],
}

impl Area {
    pub const EMPTY: Self = Self {
        min: [0.0; 2],
        max: [0.0; 2],
    };

    /// Contains everything in a transformed box, which is itself within a sphere.
    pub fn of_box(bounds: Bounds, transform: Mat4, sphere: (Vec3, f32), view: &ViewVolume) -> Self {
        /// Closer than this, the position on the screen makes no sense.
        const NEAR: f32 = 0.01;

        let around = Self::of_sphere(sphere, view);
        let mut area = Self {
            min: [f32::INFINITY; 2],
            max: [f32::NEG_INFINITY; 2],
        };
        for corner in bounds.corners() {
            let offset = transform.transform_point3(corner) - view.origin;
            let depth = offset.dot(view.forward);
            if depth.is_nan() || depth < NEAR {
                return around;
            }
            let place = [
                offset.dot(view.right) / (depth * view.tan_x),
                offset.dot(view.up) / (depth * view.tan_y),
            ];
            for (i, place) in place.into_iter().enumerate() {
                area.min[i] = area.min[i].min(place);
                area.max[i] = area.max[i].max(place);
            }
        }
        for i in 0..2 {
            area.min[i] = area.min[i].max(around.min[i]);
            area.max[i] = area.max[i].min(around.max[i]);
        }
        match area.is_empty() {
            true => Self::EMPTY,
            false => area,
        }
    }

    fn is_empty(&self) -> bool {
        (0..2).any(|i| self.min[i] >= self.max[i])
    }

    /// Contains both.
    fn union(self, other: Self) -> Self {
        match (self.is_empty(), other.is_empty()) {
            (true, _) => other,
            (_, true) => self,
            _ => Self {
                min: [0, 1].map(|i| self.min[i].min(other.min[i])),
                max: [0, 1].map(|i| self.max[i].max(other.max[i])),
            },
        }
    }

    pub fn around(areas: impl IntoIterator<Item = Self>) -> Self {
        areas.into_iter().fold(Self::EMPTY, Self::union)
    }

    /// The pixels of a picture that are in it or close to it: the position of the first one,
    /// and the size.
    fn pixels(&self, size: (u32, u32), margin: f32) -> Option<[u32; 4]> {
        if self.is_empty() {
            return None;
        }
        // Rows are counted from the top.
        let sides = [
            (self.min[0], self.max[0], size.0),
            (-self.max[1], -self.min[1], size.1),
        ];
        let [x, y] = sides.map(|(min, max, size)| {
            let place = |x: f32| (x / 2.0 + 0.5).clamp(0.0, 1.0) * size as f32;
            // One more pixel for whatever is only partly in it.
            let start = (place(min - margin) as u32).saturating_sub(1);
            let end = (place(max + margin) as u32 + 2).min(size);
            (start, end.saturating_sub(start))
        });
        (x.1 > 0 && y.1 > 0).then_some([x.0, y.0, x.1, y.1])
    }
    /// Contains everything in a sphere. It is empty if none of it can be seen.
    pub fn of_sphere((center, radius): (Vec3, f32), view: &ViewVolume) -> Self {
        if !view.contains(center, radius) {
            return Self::EMPTY;
        }
        let offset = center - view.origin;
        let nearest = offset.dot(view.forward) - radius;
        let axes = [(view.right, view.tan_x), (view.up, view.tan_y)];
        let sides = axes.map(|(axis, tan)| {
            if nearest <= 0.0 {
                return [-1.0, 1.0];
            }
            let middle = offset.dot(axis);
            // Each side is largest either at the front or at the back.
            let depths = [nearest, nearest + 2.0 * radius].map(|depth| depth * tan);
            let low = depths.map(|depth| (middle - radius) / depth);
            let high = depths.map(|depth| (middle + radius) / depth);
            [low[0].min(low[1]), high[0].max(high[1])]
        });
        Self {
            min: sides.map(|side| side[0]),
            max: sides.map(|side| side[1]),
        }
    }

    fn overlaps(&self, other: &Self) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && (0..2).all(|i| self.min[i] < other.max[i] && other.min[i] < self.max[i])
    }
}

/// How far the nearest point of a transformed box is from another point.
///
/// This decides what is drawn first. The center would be wrong for things that are close to
/// the side of a large pane.
pub(crate) fn distance_to_box(point: Vec3, bounds: Bounds, transform: Mat4) -> f32 {
    let local = transform.inverse().transform_point3(point);
    let nearest = match local.is_finite() {
        true => local.clamp(bounds.min, bounds.max),
        false => bounds.center(),
    };
    transform.transform_point3(nearest).distance(point)
}

/// Splits things into steps, before each of which the picture has to be copied. `things` are
/// where each one is, and whether it looks at the picture, from the farthest to the nearest.
/// If there would be more than `most` steps, some glass is missing when it is seen through
/// other glass.
pub(crate) fn steps(things: &[(Area, bool)], most: usize) -> Vec<Range<usize>> {
    let mut steps = Vec::new();
    let mut start = 0;
    for (i, (area, looks)) in things.iter().enumerate() {
        let is_covered = |(other, _): &(Area, bool)| other.overlaps(area);
        if *looks && steps.len() + 1 < most && things[start..i].iter().any(is_covered) {
            steps.push(start..i);
            start = i;
        }
    }
    if start < things.len() {
        steps.push(start..things.len());
    }
    steps
}

/// The pipelines that draw something one after the other, indexed by whether the transform
/// mirrors the mesh, and whether the material is double-sided.
type Passes = [[Vec<wgpu::RenderPipeline>; 2]; 2];

/// Created when there is first something to see through.
pub(crate) struct TransparencyRenderer {
    blended: Passes,
    clear: Passes,
    bending: Passes,
    copy: wgpu::RenderPipeline,
    copy_samples: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
    shrink: wgpu::RenderPipeline,
    fill: wgpu::RenderPipeline,
    pub sun_tint: wgpu::RenderPipeline,
    pub tint_maps: TintMaps,
    behind_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    no_liquid: wgpu::TextureView,
}

/// The textures for one screen size.
pub(crate) struct TransparencyTargets {
    /// The depth of the nearest of these surfaces.
    pub front: wgpu::TextureView,
    behind: wgpu::TextureView,
    mips: Vec<wgpu::TextureView>,
    size: (u32, u32),
    copy: wgpu::BindGroup,
    copy_samples: wgpu::BindGroup,
    finish: wgpu::BindGroup,
    /// Each makes the next mip.
    shrink: Vec<wgpu::BindGroup>,
    fill: wgpu::BindGroup,
}

/// What the picture consists of so far.
#[derive(Clone, Copy)]
pub(crate) struct Picture<'a> {
    pub scene: &'a wgpu::TextureView,
    /// With several samples per pixel. This is where glass is drawn.
    pub multisampled: &'a wgpu::TextureView,
    pub depth: &'a wgpu::TextureView,
}

pub(crate) struct TintMaps {
    pub layers: Vec<wgpu::TextureView>,
    pub all: wgpu::TextureView,
}

impl TintMaps {
    fn new(device: &wgpu::Device, size: u32, layers: u32) -> Self {
        let texture = render_target_array(device, size, layers);
        let view = |dimension, first, count| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(dimension),
                base_array_layer: first,
                array_layer_count: Some(count),
                ..Default::default()
            })
        };
        Self {
            layers: (0..layers)
                .map(|i| view(wgpu::TextureViewDimension::D2, i, 1))
                .collect(),
            all: view(wgpu::TextureViewDimension::D2Array, 0, layers),
        }
    }

    /// For when there is no glass.
    pub fn none(device: &wgpu::Device) -> Self {
        Self::new(device, 1, 1)
    }
}

fn render_target_array(device: &wgpu::Device, size: u32, layers: u32) -> wgpu::Texture {
    texture(
        device,
        "colors of sunlight",
        extent(size, size, layers),
        1,
        HDR_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    )
}

impl TransparencyRenderer {
    pub fn new(device: &wgpu::Device, pipelines: &Pipelines) -> Self {
        let common = include_str!("shaders/common.wgsl");
        let mesh = shader(
            device,
            "transparent",
            &[
                common,
                include_str!("shaders/mesh.wgsl"),
                include_str!("shaders/shadows.wgsl"),
                include_str!("shaders/lighting.wgsl"),
                include_str!("shaders/forward.wgsl"),
                include_str!("shaders/transparent.wgsl"),
            ],
        );
        let behind = shader(
            device,
            "behind glass",
            &[
                common,
                include_str!("shaders/resolve.wgsl"),
                include_str!("shaders/behind.wgsl"),
            ],
        );
        let picture = |filterable| wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let behind_layout = layout(
            device,
            "behind glass",
            wgpu::ShaderStages::FRAGMENT,
            [picture(true), picture(false)],
        );
        let pipeline_layout = |label, layouts: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: layouts,
                ..Default::default()
            })
        };
        let material_only = pipeline_layout(
            "colors of sunlight",
            &[
                Some(&pipelines.frame_layout),
                Some(&pipelines.material_layout),
            ],
        );
        let everything = pipeline_layout(
            "transparent",
            &[
                Some(&pipelines.frame_layout),
                Some(&pipelines.material_layout),
                Some(&pipelines.lighting_layout),
                Some(&behind_layout),
            ],
        );

        use wgpu::{BlendFactor::*, BlendOperation::*};
        let component = |src_factor, dst_factor, operation| wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation,
        };
        let target = |color, alpha| {
            Some(wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend: Some(wgpu::BlendState { color, alpha }),
                write_mask: wgpu::ColorWrites::ALL,
            })
        };
        let keep = component(Zero, One, Add);
        let cover = component(One, OneMinusSrcAlpha, Add);
        let multiply = component(Zero, Src, Add);
        let covering = [target(cover, keep)];
        let multiplied = [target(multiply, keep)];
        let added = [target(component(One, One, Add), keep)];

        let create = |entry_point, targets, writes_depth, mirrored, cull| {
            let (front, _) = faces(mirrored, true);
            MeshPipeline {
                label: "transparent",
                layout: &everything,
                vertex: "vs_transparent",
                fragment: Some((entry_point, targets)),
                faces: (front, cull),
                depth: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(writes_depth),
                    // Reversed Z: nearer fragments have greater depth.
                    depth_compare: Some(wgpu::CompareFunction::Greater),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                samples: SAMPLES,
            }
            .create(device, &mesh)
        };
        let variants = |passes: &dyn Fn(bool, bool) -> Vec<wgpu::RenderPipeline>| {
            [false, true].map(|mirrored| [false, true].map(|double| passes(mirrored, double)))
        };
        // The far side comes first.
        let sides = |double_sided| match double_sided {
            true => vec![Some(wgpu::Face::Front), Some(wgpu::Face::Back)],
            false => vec![Some(wgpu::Face::Back)],
        };
        Self {
            blended: variants(&|mirrored, double_sided| {
                let sides = sides(double_sided).into_iter();
                let pass = |cull| create("fs_blend", &covering, false, mirrored, cull);
                sides.map(pass).collect()
            }),
            clear: variants(&|mirrored, double_sided| {
                let sides = sides(double_sided).into_iter();
                let passes = |cull| {
                    [
                        create("fs_through", &multiplied, false, mirrored, cull),
                        create("fs_added", &added, false, mirrored, cull),
                    ]
                };
                sides.flat_map(passes).collect()
            }),
            // This hides what is behind it, so the order of the sides does not matter.
            bending: variants(&|mirrored, double_sided| {
                let cull = (!double_sided).then_some(wgpu::Face::Back);
                vec![create("fs_refract", &covering, true, mirrored, cull)]
            }),
            copy: fullscreen_pipeline(device, &behind, "fs_copy", HDR_FORMAT.into()),
            copy_samples: fullscreen_pipeline(
                device,
                &behind,
                "fs_copy_samples",
                HDR_FORMAT.into(),
            ),
            finish: fullscreen_pipeline(device, &behind, "fs_finish", HDR_FORMAT.into()),
            shrink: fullscreen_pipeline(device, &behind, "fs_shrink", HDR_FORMAT.into()),
            fill: create_fill_pipeline(device, &behind),
            sun_tint: MeshPipeline {
                label: "colors of sunlight",
                layout: &material_only,
                vertex: "vs_main",
                fragment: Some(("fs_sun_tint", &[target(multiply, component(One, One, Min))])),
                faces: faces(false, true),
                depth: None,
                samples: 1,
            }
            .create(device, &mesh),
            tint_maps: TintMaps::new(device, TINT_MAP_SIZE, CASCADES as u32),
            behind_layout,
            sampler: linear_sampler(device, wgpu::AddressMode::ClampToEdge),
            no_liquid: render_target(device, "no liquid", (1, 1), 1, HDR_FORMAT)
                .create_view(&Default::default()),
        }
    }

    /// The pipelines to draw something with, one after the other.
    pub fn passes(
        &self,
        transparency: Transparency,
        mirrored: bool,
        double_sided: bool,
    ) -> &[wgpu::RenderPipeline] {
        let passes = match transparency {
            Transparency::Blended => &self.blended,
            Transparency::Clear => &self.clear,
            Transparency::Bending { .. } => &self.bending,
        };
        &passes[usize::from(mirrored)][usize::from(double_sided)]
    }

    pub fn create_targets(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        frame: &wgpu::Buffer,
        picture: Picture,
    ) -> TransparencyTargets {
        use wgpu::BindingResource::{Sampler, TextureView};
        let front = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth of the first glass"),
            size: extent(size.0, size.1, 1),
            mip_level_count: 1,
            sample_count: SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        // Down to a few pixels. The widest blur does not need less.
        let count = size.0.max(size.1).ilog2().saturating_sub(2).max(1);
        let count = count.min(size.0.min(size.1).ilog2() + 1);
        let behind = render_target(device, "behind glass", size, count, HDR_FORMAT);
        let mips: Vec<_> = (0..count)
            .map(|mip| {
                behind.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let group = |pipeline: &wgpu::RenderPipeline, resources: &[_]| {
            let layout = pipeline.get_bind_group_layout(0);
            bind_group(device, "behind glass", &layout, resources)
        };
        let shrink = mips[..mips.len() - 1].iter().map(|source| {
            let resources = [(1, TextureView(source)), (3, Sampler(&self.sampler))];
            group(&self.shrink, &resources)
        });
        TransparencyTargets {
            front: front.create_view(&Default::default()),
            copy: group(
                &self.copy,
                &[
                    (0, frame.as_entire_binding()),
                    (1, TextureView(picture.scene)),
                    (2, TextureView(picture.depth)),
                ],
            ),
            copy_samples: group(
                &self.copy_samples,
                &[
                    (0, frame.as_entire_binding()),
                    (2, TextureView(picture.depth)),
                    (4, TextureView(picture.multisampled)),
                ],
            ),
            finish: group(
                &self.finish,
                &[
                    (0, frame.as_entire_binding()),
                    (4, TextureView(picture.multisampled)),
                ],
            ),
            size,
            shrink: shrink.collect(),
            fill: group(&self.fill, &[(1, TextureView(&mips[0]))]),
            behind: behind.create_view(&Default::default()),
            mips,
        }
    }

    /// What the shader needs to know about the picture. `liquid` is how far away liquids
    /// are, if there are any.
    pub fn bind(
        &self,
        device: &wgpu::Device,
        targets: &TransparencyTargets,
        liquid: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        use wgpu::BindingResource::TextureView;
        let liquid = liquid.unwrap_or(&self.no_liquid);
        let resources = [(0, TextureView(&targets.behind)), (1, TextureView(liquid))];
        bind_group(device, "behind glass", &self.behind_layout, &resources)
    }

    /// Copies the picture for glass that looks at it. The first time, all of it is copied, and
    /// after that only what is close to `area`. `blurs` is whether anything needs a blurred
    /// copy.
    pub fn copy(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &TransparencyTargets,
        is_first: bool,
        area: Area,
        blurs: bool,
    ) {
        let (width, height) = targets.size;
        let part = match is_first {
            true => Some([0, 0, width, height]),
            false => area.pixels(targets.size, MARGIN),
        };
        let Some([x, y, width, height]) = part else {
            return;
        };
        let (pipeline, source) = match is_first {
            true => (&self.copy, &targets.copy),
            false => (&self.copy_samples, &targets.copy_samples),
        };
        let mut pass = begin_pass(encoder, &targets.mips[0], is_first);
        pass.set_scissor_rect(x, y, width, height);
        draw_fullscreen(&mut pass, pipeline, source);
        drop(pass);
        let count = if blurs { targets.mips.len() } else { 1 };
        for (i, source) in (1..count).zip(&targets.shrink) {
            let size = targets.mips[i].texture().size();
            let size = [size.width, size.height].map(|size| (size >> i).max(1));
            let mut pass = begin_pass(encoder, &targets.mips[i], is_first);
            // Every pixel that has any of the changed ones in it.
            let [x, y] =
                [(x, width, size[0]), (y, height, size[1])].map(|(start, length, size)| {
                    let end = ((start + length) >> i).saturating_add(2).min(size);
                    let start = (start >> i).saturating_sub(1).min(size - 1);
                    (start, end - start)
                });
            pass.set_scissor_rect(x.0, y.0, x.1, y.1);
            draw_fullscreen(&mut pass, &self.shrink, source);
        }
    }

    /// Begins to draw on top of the picture, all of which is within `area`. The picture must
    /// have been [copied](Self::copy) before the first time.
    pub fn begin<'a>(
        &self,
        encoder: &'a mut wgpu::CommandEncoder,
        targets: &TransparencyTargets,
        picture: Picture,
        is_first: bool,
        area: Area,
    ) -> wgpu::RenderPass<'a> {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("transparent"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: picture.multisampled,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: match is_first {
                        true => wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        false => wgpu::LoadOp::Load,
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: picture.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if is_first && let Some([x, y, width, height]) = area.pixels(targets.size, MARGIN) {
            pass.set_scissor_rect(x, y, width, height);
            draw_fullscreen(&mut pass, &self.fill, &targets.fill);
            pass.set_scissor_rect(0, 0, targets.size.0, targets.size.1);
        }
        pass
    }

    /// Turns the samples of what was drawn within `area` into the picture.
    pub fn finish(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &TransparencyTargets,
        picture: Picture,
        area: Area,
    ) {
        if let Some([x, y, width, height]) = area.pixels(targets.size, 0.0) {
            let mut pass = begin_pass(encoder, picture.scene, false);
            pass.set_scissor_rect(x, y, width, height);
            draw_fullscreen(&mut pass, &self.finish, &targets.finish);
        }
    }
}

/// `clears` is whether all of it is going to be drawn.
fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    clears: bool,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("copy for glass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: match clears {
                    true => wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    false => wgpu::LoadOp::Load,
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

fn draw_fullscreen(
    pass: &mut wgpu::RenderPass,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

/// Copies the picture to all samples of each pixel.
fn create_fill_pipeline(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("fs_fill"),
        layout: None,
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("fullscreen"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: multisample(SAMPLES),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fs_fill"),
            compilation_options: Default::default(),
            targets: &[Some(HDR_FORMAT.into())],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Camera;

    #[test]
    fn the_picture_is_only_copied_when_glass_is_seen_through_glass() {
        let area = |min: f32, max: f32| Area {
            min: [min, -0.5],
            max: [max, 0.5],
        };
        let [left, middle, right] = [area(-1.0, -0.5), area(-0.6, 0.6), area(0.5, 1.0)];
        const MOST: usize = 6;
        let steps = |things: &[_]| steps(things, MOST);
        assert_eq!(steps(&[]), []);
        // Beside each other.
        assert_eq!(steps(&[(left, true), (right, true)]), [0..2]);
        // Clear glass does not look at the picture.
        assert_eq!(steps(&[(left, true), (middle, false)]), [0..2]);
        // In front of something else.
        assert_eq!(steps(&[(left, false), (middle, true)]), [0..1, 1..2]);
        let row = [(left, true), (middle, true), (right, false), (left, true)];
        assert_eq!(steps(&row), [0..1, 1..3, 3..4]);
        // There is a limit, but nothing is left out.
        let many = steps(&[(middle, true); 50]);
        assert_eq!(many.len(), MOST);
        assert_eq!(many.last(), Some(&(MOST - 1..50)));
    }

    #[test]
    fn areas_contain_the_whole_sphere() {
        let camera = Camera::default();
        let view = ViewVolume::of_camera(&camera, 1.5);
        let matrix = camera.view_projection(1.5);
        let (center, radius) = (Vec3::new(1.0, -0.5, -4.0), 1.2);
        let area = Area::of_sphere((center, radius), &view);
        for i in 0..500 {
            let (y, angle) = (i as f32 / 250.0 - 1.0, i as f32 * 2.4);
            let flat = (1.0 - y * y).sqrt();
            let normal = Vec3::new(flat * angle.cos(), y, flat * angle.sin());
            let place = matrix.project_point3(center + normal * radius);
            for axis in 0..2 {
                assert!(place[axis] >= area.min[axis] && place[axis] <= area.max[axis]);
            }
        }
        // Not much larger than needed.
        assert!(area.min[0] > -0.4 && area.max[0] < 1.0, "{area:?}");
        // The camera is inside.
        let around = Area::of_sphere((Vec3::Z * 0.5, 1.0), &view);
        assert_eq!((around.min, around.max), ([-1.0; 2], [1.0; 2]));
        // What is behind it does not cover anything.
        let behind = Area::of_sphere((Vec3::Z * 5.0, 1.0), &view);
        assert!(!behind.overlaps(&around) && !around.overlaps(&behind));
    }

    #[test]
    fn areas_of_boxes_are_tight() {
        let camera = Camera::default();
        let view = ViewVolume::of_camera(&camera, 1.0);
        let bounds = Bounds {
            min: Vec3::splat(-0.5),
            max: Vec3::splat(0.5),
        };
        let area = |place: Vec3, size: Vec3| {
            let transform = Mat4::from_translation(place) * Mat4::from_scale(size);
            let sphere = crate::shadows::bounding_sphere(bounds, transform);
            Area::of_box(bounds, transform, sphere, &view)
        };
        // A post that is as high as the picture, but not as wide.
        let post = area(Vec3::Z * -4.0, Vec3::new(0.4, 5.0, 0.4));
        assert!(post.min[0] > -0.1 && post.max[0] < 0.1 && post.max[1] >= 1.0);
        let pixels = post.pixels((100, 50), 0.0).unwrap();
        assert!(pixels[0] >= 44 && pixels[2] <= 12, "{pixels:?}");
        assert_eq!((pixels[1], pixels[3]), (0, 50));
        // The higher something is, the smaller are the numbers of its rows.
        let high = area(Vec3::new(0.0, 1.0, -4.0), Vec3::splat(0.5));
        let [_, y, _, height] = high.pixels((100, 100), 0.0).unwrap();
        assert!(y > 5 && y + height < 45, "{y} {height}");
        // The camera is inside, or it is behind the camera.
        assert_eq!(area(Vec3::ZERO, Vec3::ONE).max, [1.0; 2]);
        assert_eq!(area(Vec3::Z * 9.0, Vec3::ONE), Area::EMPTY);
        assert_eq!(Area::EMPTY.pixels((100, 100), 0.5), None);
        assert_eq!(Area::around([Area::EMPTY, post, Area::EMPTY]), post);
    }

    #[test]
    fn a_large_pane_is_as_far_away_as_its_nearest_point() {
        let bounds = Bounds {
            min: Vec3::splat(-0.5),
            max: Vec3::splat(0.5),
        };
        let pane = Mat4::from_translation(Vec3::new(4.0, 0.0, -2.0))
            * Mat4::from_scale(Vec3::new(10.0, 3.0, 0.2));
        assert!((distance_to_box(Vec3::ZERO, bounds, pane) - 1.9).abs() < 1e-4);
        // Without a thickness, there is still an answer.
        let flat = pane * Mat4::from_scale(Vec3::new(1.0, 1.0, 0.0));
        assert!(distance_to_box(Vec3::ZERO, bounds, flat).is_finite());
    }

    #[test]
    fn materials_are_drawn_in_the_simplest_way_that_fits() {
        let glass = Material::glass(Vec3::ONE);
        let of = |material| Transparency::of(&material);
        assert_eq!(of(Material::default()), None);
        assert_eq!(of(glass), Some(Transparency::Clear));
        let blended = Material {
            blend: true,
            ..Default::default()
        };
        assert_eq!(of(blended), Some(Transparency::Blended));
        let thick = Material {
            thickness: 0.1,
            ..glass
        };
        assert_eq!(of(thick), Some(Transparency::Bending { blurs: false }));
        let frosted = Material {
            roughness: 0.5,
            ..glass
        };
        assert_eq!(of(frosted), Some(Transparency::Bending { blurs: true }));
        let metal = Material {
            metallic: 1.0,
            ..glass
        };
        assert_eq!(of(metal), None);
    }
}
