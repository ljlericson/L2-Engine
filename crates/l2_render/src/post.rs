//! Bloom, the conversion of the finished scene to screen colors, and smoothing its edges.

use crate::gpu_util::{
    HDR_FORMAT, bind_group, fullscreen_pass, fullscreen_pipeline, linear_sampler, render_target,
    shader,
};

const MAX_BLOOM_MIPS: u32 = 7;
/// For square roots of colors. With 8 bits, there would be bands in the sky.
const PICTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgb10a2Unorm;

pub(crate) struct PostProcessing {
    first_downsample: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    /// Does everything at once if edges are not smoothed.
    finish: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    tone_map: wgpu::RenderPipeline,
    smooth: wgpu::RenderPipeline,
    smooth_and_finish: wgpu::RenderPipeline,
    enlarge: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

/// What the scene consists of.
pub(crate) struct Source<'a> {
    pub size: (u32, u32),
    pub frame: &'a wgpu::Buffer,
    pub scene: &'a wgpu::TextureView,
    /// With several samples per pixel.
    pub multisampled: &'a wgpu::TextureView,
    pub smooth_edges: bool,
    /// Whether the screen has more pixels.
    pub enlarged: bool,
}

/// The textures for one screen size.
pub(crate) struct PostTargets {
    /// Ever smaller and blurrier versions of the scene.
    mips: Vec<wgpu::TextureView>,
    /// `downsample[i]` reads what comes before mip `i`.
    downsample: Vec<wgpu::BindGroup>,
    /// `upsample[i]` reads mip `i + 1`.
    upsample: Vec<wgpu::BindGroup>,
    finish: Finish,
}

/// How to get the picture onto the screen.
enum Finish {
    Direct(wgpu::BindGroup),
    Smooth {
        resolve: wgpu::BindGroup,
        tone_map: wgpu::BindGroup,
        tone_mapped: wgpu::TextureView,
        smooth: wgpu::BindGroup,
        /// The smooth picture and how to read it, if it has to be enlarged.
        enlarge: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    },
}

impl PostProcessing {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let common = include_str!("shaders/common.wgsl");
        let bloom = shader(
            device,
            "bloom",
            &[common, include_str!("shaders/bloom.wgsl")],
        );
        let last_steps = include_str!("shaders/finish.wgsl");
        let post = shader(
            device,
            "post",
            &[common, last_steps, include_str!("shaders/post.wgsl")],
        );
        let smooth = shader(
            device,
            "smooth",
            &[common, last_steps, include_str!("shaders/smooth.wgsl")],
        );
        let resolve = shader(
            device,
            "resolve",
            &[
                common,
                include_str!("shaders/resolve.wgsl"),
                include_str!("shaders/resolve_scene.wgsl"),
            ],
        );
        // Each mip becomes the average of itself and everything smaller.
        let half = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::OneMinusConstant,
            operation: wgpu::BlendOperation::Add,
        };
        let blended = wgpu::ColorTargetState {
            format: HDR_FORMAT,
            blend: Some(wgpu::BlendState {
                color: half,
                alpha: half,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let bloom_pipeline =
            |entry_point, target| fullscreen_pipeline(device, &bloom, entry_point, target);
        Self {
            first_downsample: bloom_pipeline("fs_first_downsample", HDR_FORMAT.into()),
            downsample: bloom_pipeline("fs_downsample", HDR_FORMAT.into()),
            upsample: bloom_pipeline("fs_upsample", blended),
            finish: fullscreen_pipeline(device, &post, "fs_post", target_format.into()),
            resolve: fullscreen_pipeline(device, &resolve, "fs_resolve", HDR_FORMAT.into()),
            tone_map: fullscreen_pipeline(device, &post, "fs_tone_map", PICTURE_FORMAT.into()),
            smooth: fullscreen_pipeline(device, &smooth, "fs_smooth", PICTURE_FORMAT.into()),
            smooth_and_finish: fullscreen_pipeline(
                device,
                &smooth,
                "fs_smooth_and_finish",
                target_format.into(),
            ),
            enlarge: fullscreen_pipeline(device, &smooth, "fs_enlarge", target_format.into()),
            sampler: linear_sampler(device, wgpu::AddressMode::ClampToEdge),
        }
    }

    pub fn create_targets(&self, device: &wgpu::Device, source: &Source) -> PostTargets {
        use wgpu::BindingResource::{Sampler, TextureView};
        let Source { scene, .. } = *source;
        let (width, height) = source.size;
        let size = (width.div_ceil(2), height.div_ceil(2));
        let count = (size.0.min(size.1).ilog2() + 1).min(MAX_BLOOM_MIPS);
        let texture = render_target(device, "bloom", size, count, HDR_FORMAT);
        let mips: Vec<_> = (0..count)
            .map(|mip| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let bloom_bind_group = |pipeline: &wgpu::RenderPipeline, source| {
            bind_group(
                device,
                "bloom",
                &pipeline.get_bind_group_layout(0),
                &[(0, TextureView(source)), (1, Sampler(&self.sampler))],
            )
        };
        let mut downsample = vec![bloom_bind_group(&self.first_downsample, scene)];
        downsample.extend(
            mips[..mips.len() - 1]
                .iter()
                .map(|source| bloom_bind_group(&self.downsample, source)),
        );
        PostTargets {
            downsample,
            upsample: mips[1..]
                .iter()
                .map(|source| bloom_bind_group(&self.upsample, source))
                .collect(),
            finish: self.create_finish(device, source, &mips[0]),
            mips,
        }
    }

    fn create_finish(
        &self,
        device: &wgpu::Device,
        source: &Source,
        bloom: &wgpu::TextureView,
    ) -> Finish {
        use wgpu::BindingResource::{Sampler, TextureView};
        // Not a closure, because each call borrows something else.
        fn group(
            device: &wgpu::Device,
            pipeline: &wgpu::RenderPipeline,
            resources: &[(u32, wgpu::BindingResource)],
        ) -> wgpu::BindGroup {
            bind_group(
                device,
                "post",
                &pipeline.get_bind_group_layout(0),
                resources,
            )
        }
        let frame = || (0, source.frame.as_entire_binding());
        let sampler = || (3, Sampler(&self.sampler));
        let scene = [
            frame(),
            (1, TextureView(source.scene)),
            (2, TextureView(bloom)),
            sampler(),
        ];
        if !source.smooth_edges {
            return Finish::Direct(group(device, &self.finish, &scene));
        }
        let picture = |label| {
            render_target(device, label, source.size, 1, PICTURE_FORMAT)
                .create_view(&Default::default())
        };
        let tone_mapped = picture("tone mapped");
        let smooth = match source.enlarged {
            // It does not need the settings of the frame.
            true => group(
                device,
                &self.smooth,
                &[(1, TextureView(&tone_mapped)), sampler()],
            ),
            false => group(
                device,
                &self.smooth_and_finish,
                &[frame(), (1, TextureView(&tone_mapped)), sampler()],
            ),
        };
        let enlarge = source.enlarged.then(|| {
            let smooth = picture("smooth");
            let bind_group = group(
                device,
                &self.enlarge,
                &[frame(), (1, TextureView(&smooth)), sampler()],
            );
            (smooth, bind_group)
        });
        Finish::Smooth {
            resolve: group(
                device,
                &self.resolve,
                &[frame(), (1, TextureView(source.multisampled))],
            ),
            tone_map: group(device, &self.tone_map, &scene),
            tone_mapped,
            smooth,
            enlarge,
        }
    }

    /// Averages the samples of all pixels, if that was not done while drawing them.
    pub fn resolve(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &PostTargets,
        scene: &wgpu::TextureView,
    ) {
        if let Finish::Smooth { resolve, .. } = &targets.finish {
            let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
            fullscreen_pass(encoder, "resolve", scene, clear, &self.resolve, resolve);
        }
    }

    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &PostTargets,
        output: &wgpu::TextureView,
    ) {
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        for (i, (mip, bind_group)) in targets.mips.iter().zip(&targets.downsample).enumerate() {
            let pipeline = if i == 0 {
                &self.first_downsample
            } else {
                &self.downsample
            };
            fullscreen_pass(encoder, "bloom down", mip, clear, pipeline, bind_group);
        }
        for (mip, bind_group) in targets.mips.iter().zip(&targets.upsample).rev() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("bloom up"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: mip,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.upsample);
            pass.set_blend_constant(wgpu::Color {
                r: 0.6,
                g: 0.6,
                b: 0.6,
                a: 0.6,
            });
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        let mut run = |label, target, pipeline, bind_group| {
            fullscreen_pass(encoder, label, target, clear, pipeline, bind_group);
        };
        match &targets.finish {
            Finish::Direct(bind_group) => run("post", output, &self.finish, bind_group),
            Finish::Smooth {
                tone_map,
                tone_mapped,
                smooth,
                enlarge,
                ..
            } => {
                run("tone mapping", tone_mapped, &self.tone_map, tone_map);
                match enlarge {
                    Some((picture, enlarge)) => {
                        run("smoothing", picture, &self.smooth, smooth);
                        run("enlarging", output, &self.enlarge, enlarge);
                    }
                    None => run("smoothing", output, &self.smooth_and_finish, smooth),
                }
            }
        }
    }
}
