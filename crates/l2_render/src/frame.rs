//! Per-frame data shared by all passes.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::{
    Scene, ToneMapping,
    clouds::{CloudShadow, SHADOW_WIDTH},
    shadows::{CASCADES, Cascades},
};

/// Mirrors `Frame` in `common.wgsl`, which explains the fields.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct FrameRaw {
    view_projection: Mat4,
    previous_view_projection: Mat4,
    camera_right: [f32; 4],
    camera_up: [f32; 4],
    camera_forward: [f32; 4],
    camera_position: [f32; 4],
    to_sun: [f32; 4],
    sun_color: [f32; 4],
    sun_right: [f32; 4],
    sun_up: [f32; 4],
    cascade_matrices: [Mat4; CASCADES],
    cascade_info: [[f32; 4]; CASCADES],
    cloud_shadow: [f32; 4],
    cloud_slope: [f32; 4],
    post: [f32; 4],
    screen: [f32; 4],
    fog_color: [f32; 4],
    fog_shape: [f32; 4],
}

pub(crate) struct FrameInputs<'a> {
    pub scene: &'a Scene,
    pub aspect: f32,
    pub previous_view_projection: Mat4,
    pub to_sun: Vec3,
    /// Sunlight at the ground.
    pub sun_color: Vec3,
    /// `None` if the sun does not light the scene.
    pub cascades: Option<&'a Cascades>,
    /// For each cascade, whether some of the light goes through glass.
    pub tinted: [bool; CASCADES],
    pub cloud_shadow: Option<&'a CloudShadow>,
    /// Of the scene in pixels.
    pub size: (u32, u32),
    /// Whether the screen has more pixels than that.
    pub enlarged: bool,
    pub shadow_samples: u32,
    pub smooth_edges: bool,
    /// Counts up, to vary noise between frames.
    pub number: u32,
}

impl FrameRaw {
    pub fn new(inputs: &FrameInputs) -> Self {
        let scene = inputs.scene;
        let camera = &scene.camera;
        let tan_y = (camera.fov_y / 2.0).tan();
        let tan_x = tan_y * inputs.aspect;
        let with = |v: Vec3, w: f32| v.extend(w).to_array();

        let mut raw = Self {
            view_projection: camera.view_projection(inputs.aspect),
            previous_view_projection: inputs.previous_view_projection,
            camera_right: with(camera.rotation * Vec3::X * tan_x, tan_x),
            camera_up: with(camera.rotation * Vec3::Y * tan_y, tan_y),
            camera_forward: with(camera.rotation * Vec3::NEG_Z, camera.near),
            // Small numbers keep the noise precise.
            camera_position: with(camera.position, (inputs.number % 1024) as f32),
            to_sun: with(inputs.to_sun, scene.sun.angular_radius.max(1e-4).tan()),
            sun_color: with(inputs.sun_color, 0.0),
            post: [
                scene.exposure,
                scene.bloom,
                match scene.tone_mapping {
                    ToneMapping::None => 0.0,
                    ToneMapping::Filmic => 1.0,
                },
                f32::from(inputs.enlarged),
            ],
            screen: [
                inputs.size.0 as f32,
                inputs.size.1 as f32,
                inputs.shadow_samples as f32,
                f32::from(inputs.smooth_edges),
            ],
            ..Zeroable::zeroed()
        };
        if let Some(cascades) = inputs.cascades {
            raw.sun_color[3] = 1.0;
            raw.sun_right = with(cascades.right, 0.0);
            raw.sun_up = with(cascades.up, 0.0);
            raw.cascade_matrices = cascades.cascades.map(|cascade| cascade.matrix);
            raw.cascade_info = std::array::from_fn(|i| {
                let cascade = &cascades.cascades[i];
                [
                    cascade.width,
                    cascade.depth_range,
                    cascade.texel_size(),
                    f32::from(inputs.tinted[i]),
                ]
            });
        }
        if let Some(shadow) = inputs.cloud_shadow {
            raw.cloud_shadow = [
                shadow.center.x,
                shadow.center.y,
                SHADOW_WIDTH,
                shadow.bottom,
            ];
            raw.cloud_slope = [shadow.slope.x, shadow.slope.y, 0.0, 0.0];
        }
        if let Some(fog) = scene.fog {
            raw.fog_color = with(fog.color, fog.density.clamp(0.0, 1.0));
            let start = fog.start.max(0.0);
            raw.fog_shape = [
                start,
                // It always takes some distance, so that nothing is divided by zero.
                (fog.end - start).max(1e-3),
                fog.falloff.max(0.0),
                0.0,
            ];
        }
        raw
    }
}
