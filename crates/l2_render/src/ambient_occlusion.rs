//! Darkens creases and corners, where nearby surfaces block the sky.

use crate::gpu_util::{bind_group, fullscreen_pass, fullscreen_pipeline, render_target, shader};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// The blur needs the depth, too, and finds it faster in the same texture.
const WITH_DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;

pub(crate) struct AmbientOcclusion {
    depth: wgpu::RenderPipeline,
    occlusion: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    enlarge: wgpu::RenderPipeline,
}

/// The textures for one screen size.
pub(crate) struct AmbientOcclusionTargets {
    /// Each draws into a texture for the next, and the last one into `result`.
    passes: [(wgpu::TextureView, wgpu::BindGroup); 3],
    enlarge: wgpu::BindGroup,
    pub result: wgpu::TextureView,
}

impl AmbientOcclusion {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = shader(
            device,
            "ambient occlusion",
            &[
                include_str!("shaders/common.wgsl"),
                include_str!("shaders/ambient_occlusion.wgsl"),
            ],
        );
        let pipeline = |entry_point, format: wgpu::TextureFormat| {
            fullscreen_pipeline(device, &module, entry_point, format.into())
        };
        Self {
            depth: pipeline("fs_depth", DEPTH_FORMAT),
            occlusion: pipeline("fs_occlusion", WITH_DEPTH_FORMAT),
            blur: pipeline("fs_blur", WITH_DEPTH_FORMAT),
            enlarge: pipeline("fs_enlarge", FORMAT),
        }
    }

    pub fn create_targets(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        frame: &wgpu::Buffer,
        full_depth: &wgpu::TextureView,
    ) -> AmbientOcclusionTargets {
        use wgpu::BindingResource::TextureView;
        let target = |label, size, format| {
            render_target(device, label, size, 1, format).create_view(&Default::default())
        };
        let group = |pipeline: &wgpu::RenderPipeline, resources: &[_]| {
            let layout = pipeline.get_bind_group_layout(0);
            bind_group(device, "ambient occlusion", &layout, resources)
        };
        let half = (size.0.div_ceil(2), size.1.div_ceil(2));
        let depth = target("half of the depth", half, DEPTH_FORMAT);
        let noisy = target("ambient occlusion with noise", half, WITH_DEPTH_FORMAT);
        let smooth = target("smooth ambient occlusion", half, WITH_DEPTH_FORMAT);
        let from_full = group(&self.depth, &[(1, TextureView(full_depth))]);
        let from_depth = group(
            &self.occlusion,
            &[(0, frame.as_entire_binding()), (2, TextureView(&depth))],
        );
        let from_noisy = group(&self.blur, &[(3, TextureView(&noisy))]);
        AmbientOcclusionTargets {
            enlarge: group(
                &self.enlarge,
                &[(1, TextureView(full_depth)), (3, TextureView(&smooth))],
            ),
            passes: [
                (depth, from_full),
                (noisy, from_depth),
                (smooth, from_noisy),
            ],
            result: target("ambient occlusion", size, FORMAT),
        }
    }

    /// If it is not `enabled`, nothing is dark.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &AmbientOcclusionTargets,
        enabled: bool,
    ) {
        let clear = wgpu::LoadOp::Clear(wgpu::Color::WHITE);
        if !enabled {
            clear_pass(encoder, "no ambient occlusion", &targets.result, clear);
            return;
        }
        let pipelines = [&self.depth, &self.occlusion, &self.blur];
        for (pipeline, (target, bind_group)) in pipelines.into_iter().zip(&targets.passes) {
            fullscreen_pass(
                encoder,
                "ambient occlusion",
                target,
                clear,
                pipeline,
                bind_group,
            );
        }
        fullscreen_pass(
            encoder,
            "ambient occlusion",
            &targets.result,
            clear,
            &self.enlarge,
            &targets.enlarge,
        );
    }
}

fn clear_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
}
