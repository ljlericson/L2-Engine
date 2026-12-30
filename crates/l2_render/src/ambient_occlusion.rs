//! Darkens creases and corners, where nearby surfaces block the sky.

use crate::gpu_util::{bind_group, fullscreen_pass, fullscreen_pipeline, render_target, shader};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub(crate) struct AmbientOcclusion {
    occlusion: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
}

/// The textures for one screen size.
pub(crate) struct AmbientOcclusionTargets {
    noisy: wgpu::TextureView,
    pub result: wgpu::TextureView,
    occlusion_bind_group: wgpu::BindGroup,
    blur_bind_group: wgpu::BindGroup,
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
        let pipeline =
            |entry_point| fullscreen_pipeline(device, &module, entry_point, FORMAT.into());
        Self {
            occlusion: pipeline("fs_occlusion"),
            blur: pipeline("fs_blur"),
        }
    }

    pub fn create_targets(
        &self,
        device: &wgpu::Device,
        size: (u32, u32),
        frame: &wgpu::Buffer,
        depth: &wgpu::TextureView,
    ) -> AmbientOcclusionTargets {
        use wgpu::BindingResource::TextureView;
        let target =
            |label| render_target(device, label, size, 1, FORMAT).create_view(&Default::default());
        let noisy = target("ambient occlusion with noise");
        AmbientOcclusionTargets {
            occlusion_bind_group: bind_group(
                device,
                "ambient occlusion",
                &self.occlusion.get_bind_group_layout(0),
                &[(0, frame.as_entire_binding()), (1, TextureView(depth))],
            ),
            blur_bind_group: bind_group(
                device,
                "ambient occlusion blur",
                &self.blur.get_bind_group_layout(0),
                &[(1, TextureView(depth)), (2, TextureView(&noisy))],
            ),
            result: target("ambient occlusion"),
            noisy,
        }
    }

    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, targets: &AmbientOcclusionTargets) {
        let load = wgpu::LoadOp::Clear(wgpu::Color::WHITE);
        fullscreen_pass(
            encoder,
            "ambient occlusion",
            &targets.noisy,
            load,
            &self.occlusion,
            &targets.occlusion_bind_group,
        );
        fullscreen_pass(
            encoder,
            "ambient occlusion blur",
            &targets.result,
            load,
            &self.blur,
            &targets.blur_bind_group,
        );
    }
}
