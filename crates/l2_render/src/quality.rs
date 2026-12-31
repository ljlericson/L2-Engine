use serde::{Deserialize, Serialize};

use crate::GpuContext;

/// How much work the renderer puts into a picture.
///
/// Start with one of the presets, from [`LOW`](Self::LOW) for processors with built-in
/// graphics to [`HIGH`](Self::HIGH).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Quality {
    /// The share of the screen's width and height in which the scene is drawn, from 0.25 to
    /// 1. It is then enlarged to fill the screen. This has the largest effect of all. The
    /// [canvas](crate::Canvas) always has the full resolution.
    pub resolution: f32,
    /// Every pixel always has four samples, which smooths the outlines of objects. This also
    /// smooths outlines next to bright lights, reflections, the edges of shadows and what is
    /// seen through glass.
    pub smooth_edges: bool,
    /// The width of each of the sun's shadow maps in pixels. More make shadows sharper.
    pub sun_shadow_size: u32,
    /// The width of each side of the shadow maps of lamps.
    pub lamp_shadow_size: u32,
    /// How many lamps cast shadows. Those that light up the most are chosen, but never more
    /// than [`MAX_LAMP_SHADOWS`](Self::MAX_LAMP_SHADOWS).
    pub lamp_shadows: u32,
    /// How often shadow maps are looked at for each pixel. Fewer make soft shadows grainy.
    pub shadow_samples: u32,
    /// Whether corners and creases become darker.
    pub ambient_occlusion: bool,
    /// How many steps are taken through the clouds.
    pub cloud_steps: u32,
    /// How often glass that bends or blurs may show other glass behind it.
    pub glass_layers: u32,
    /// How far a mesh may be off when it is replaced by a simpler one, in pixels.
    pub mesh_error: f32,
}

impl Quality {
    pub const MAX_LAMP_SHADOWS: u32 = 8;

    pub const LOW: Self = Self {
        resolution: 0.7,
        smooth_edges: true,
        sun_shadow_size: 1024,
        lamp_shadow_size: 256,
        lamp_shadows: 2,
        shadow_samples: 10,
        ambient_occlusion: false,
        cloud_steps: 32,
        glass_layers: 1,
        mesh_error: 1.5,
    };

    pub const MEDIUM: Self = Self {
        resolution: 0.85,
        smooth_edges: true,
        sun_shadow_size: 1536,
        lamp_shadow_size: 384,
        lamp_shadows: 4,
        shadow_samples: 16,
        ambient_occlusion: true,
        cloud_steps: 48,
        glass_layers: 2,
        mesh_error: 0.8,
    };

    pub const HIGH: Self = Self {
        resolution: 1.0,
        smooth_edges: true,
        sun_shadow_size: 2048,
        lamp_shadow_size: 512,
        lamp_shadows: Self::MAX_LAMP_SHADOWS,
        shadow_samples: 32,
        ambient_occlusion: true,
        cloud_steps: 72,
        glass_layers: 5,
        mesh_error: 0.4,
    };

    /// A preset that most likely suits a GPU: [`HIGH`](Self::HIGH) for graphics cards, and
    /// [`LOW`](Self::LOW) for those that are built into processors.
    pub fn for_gpu(gpu: &GpuContext) -> Self {
        match gpu.adapter.get_info().device_type {
            wgpu::DeviceType::DiscreteGpu => Self::HIGH,
            wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => Self::MEDIUM,
            wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::Cpu => Self::LOW,
        }
    }

    /// Replaces what makes no sense.
    pub(crate) fn valid(self) -> Self {
        let resolution = match self.resolution.is_finite() {
            true => self.resolution.clamp(0.25, 1.0),
            false => 1.0,
        };
        Self {
            resolution,
            sun_shadow_size: self.sun_shadow_size.clamp(256, 4096),
            lamp_shadow_size: self.lamp_shadow_size.clamp(64, 2048),
            lamp_shadows: self.lamp_shadows.min(Self::MAX_LAMP_SHADOWS),
            shadow_samples: self.shadow_samples.clamp(4, 64),
            cloud_steps: self.cloud_steps.clamp(8, 128),
            glass_layers: self.glass_layers.clamp(1, 16),
            mesh_error: self.mesh_error.max(0.0),
            ..self
        }
    }

    /// The size of the scene for a screen. `factor` is multiplied by the resolution.
    pub(crate) fn scale(&self, (width, height): (u32, u32), factor: f32) -> (u32, u32) {
        let resolution = (self.resolution * factor).clamp(0.1, 1.0);
        let scale = |size: u32| ((size as f32 * resolution).round() as u32).clamp(1, size);
        (scale(width), scale(height))
    }
}

impl Default for Quality {
    fn default() -> Self {
        Self::HIGH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenes_are_never_larger_than_the_screen_or_empty() {
        let quality = |resolution| Quality {
            resolution,
            ..Quality::LOW
        };
        assert_eq!(quality(1.0).scale((1921, 3), 1.0), (1921, 3));
        assert_eq!(quality(0.5).scale((1920, 1080), 0.5), (480, 270));
        assert_eq!(quality(0.5).scale((3, 1), 0.5), (1, 1));
        assert_eq!(quality(7.0).valid().scale((100, 50), 9.0), (100, 50));
        assert_eq!(quality(f32::NAN).valid().resolution, 1.0);
        for preset in [Quality::LOW, Quality::MEDIUM, Quality::HIGH] {
            assert_eq!(preset.valid(), preset);
        }
    }
}
