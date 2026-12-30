//! Bloom and the conversion of the finished scene to screen colors.

use crate::gpu_util::{
    HDR_FORMAT, bind_group, fullscreen_pass, fullscreen_pipeline, linear_sampler, render_target,
    shader,
};

const MAX_BLOOM_MIPS: u32 = 7;

pub(crate) struct PostProcessing {
    first_downsample: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
    upsample: wgpu::RenderPipeline,
    finish: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

/// The textures for one screen size.
pub(crate) struct PostTargets {
    /// Ever smaller and blurrier versions of the scene.
    mips: Vec<wgpu::TextureView>,
    /// `downsample[i]` reads what comes before mip `i`.
    downsample: Vec<wgpu::BindGroup>,
    /// `upsample[i]` reads mip `i + 1`.
    upsample: Vec<wgpu::BindGroup>,
    finish: wgpu::BindGroup,
}

impl PostProcessing {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let common = include_str!("shaders/common.wgsl");
        let bloom = shader(
            device,
            "bloom",
            &[common, include_str!("shaders/bloom.wgsl")],
        );
        let post = shader(device, "post", &[common, include_str!("shaders/post.wgsl")]);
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
            sampler: linear_sampler(device, wgpu::AddressMode::ClampToEdge),
        }
    }

    pub fn create_targets(
        &self,
        device: &wgpu::Device,
        (width, height): (u32, u32),
        frame: &wgpu::Buffer,
        scene: &wgpu::TextureView,
    ) -> PostTargets {
        use wgpu::BindingResource::{Sampler, TextureView};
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
            finish: bind_group(
                device,
                "post",
                &self.finish.get_bind_group_layout(0),
                &[
                    (0, frame.as_entire_binding()),
                    (1, TextureView(scene)),
                    (2, TextureView(&mips[0])),
                    (3, Sampler(&self.sampler)),
                ],
            ),
            mips,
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
        fullscreen_pass(
            encoder,
            "post",
            output,
            clear,
            &self.finish,
            &targets.finish,
        );
    }
}
