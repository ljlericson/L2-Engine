//! Point lights and their shadow maps.
//!
//! Each light that casts shadows looks in all six directions along the axes and
//! draws what it sees onto the sides of a cube.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::{
    LightInstance,
    camera::ViewVolume,
    gpu_util::{extent, texture},
    shadows::MAP_FORMAT,
};

/// Lights in view. Must match the array in `shadows.wgsl`.
pub(crate) const MAX_LIGHTS: usize = 256;
/// Lights in view that cast shadows.
pub(crate) const MAX_SHADOWED: usize = 8;
pub(crate) const FACES: usize = 6;

const MAP_SIZE: u32 = 512;

/// Mirrors `PointLight` in `shadows.wgsl`, which explains the fields.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct LightRaw {
    position: [f32; 4],
    color: [f32; 4],
    shadow: [f32; 4],
}

/// Chooses the lights to draw, most important first. Those that cast shadows are
/// assigned consecutive shadow maps.
pub(crate) fn select<'a>(lights: &'a [LightInstance], view: &ViewVolume) -> Vec<&'a LightInstance> {
    let importance = |instance: &LightInstance| {
        let distance = instance.position.distance_squared(view.origin);
        instance.light.color.max_element() / distance.max(1.0)
    };
    let mut visible: Vec<_> = lights
        .iter()
        .filter(|instance| {
            let light = &instance.light;
            light.color.max_element() > 0.0
                && light.range > 0.0
                && view.contains(instance.position, light.range)
        })
        .collect();
    visible.sort_by(|a, b| importance(b).total_cmp(&importance(a)));
    visible.truncate(MAX_LIGHTS);
    visible
}

/// The lights of a selection that get a shadow map, in the order of the maps.
pub(crate) fn shadowed<'a>(
    selected: &'a [&'a LightInstance],
) -> impl Iterator<Item = &'a LightInstance> {
    let casts = selected.iter().filter(|instance| instance.light.shadows);
    casts.take(MAX_SHADOWED).copied()
}

pub(crate) fn to_raw(selected: &[&LightInstance]) -> Vec<LightRaw> {
    let mut maps = 0..MAX_SHADOWED;
    selected
        .iter()
        .map(|instance| {
            let light = &instance.light;
            let map = light.shadows.then(|| maps.next()).flatten();
            LightRaw {
                position: instance.position.extend(light.range).to_array(),
                color: light.color.extend(light.radius.max(0.0)).to_array(),
                shadow: [
                    map.map_or(-1.0, |map| map as f32),
                    near_plane(instance),
                    0.0,
                    0.0,
                ],
            }
        })
        .collect()
}

/// Leaves out whatever surrounds the light, such as the glass of a lamp.
fn near_plane(instance: &LightInstance) -> f32 {
    instance.light.radius.max(0.02)
}

/// What a light sees through each side of the cube, as laid out by the GPU: the
/// directions to the right, up and forward.
const SIDES: [(Vec3, Vec3, Vec3); FACES] = [
    (Vec3::NEG_Z, Vec3::Y, Vec3::X),
    (Vec3::Z, Vec3::Y, Vec3::NEG_X),
    (Vec3::X, Vec3::NEG_Z, Vec3::Y),
    (Vec3::X, Vec3::Z, Vec3::NEG_Y),
    (Vec3::X, Vec3::Y, Vec3::Z),
    (Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z),
];

/// The view-projection matrix of each side, and what it covers.
pub(crate) fn sides(instance: &LightInstance) -> [(Mat4, ViewVolume); FACES] {
    let position = instance.position;
    let near = near_plane(instance);
    SIDES.map(|(right, up, forward)| {
        let row = |axis: Vec3| axis.extend(-axis.dot(position));
        // Depth is 0 at the near plane and approaches 1 at infinity.
        let depth = row(forward) - glam::Vec4::W * near;
        let matrix = Mat4::from_cols(row(right), row(up), depth, row(forward)).transpose();
        let volume = ViewVolume {
            origin: position,
            right,
            up,
            forward,
            tan_x: 1.0,
            tan_y: 1.0,
        };
        (matrix, volume)
    })
}

pub(crate) struct LightShadowMaps {
    /// One view per side of each cube.
    pub sides: Vec<wgpu::TextureView>,
    pub all: wgpu::TextureView,
    /// Reads exact depths.
    pub sampler: wgpu::Sampler,
}

impl LightShadowMaps {
    pub fn new(device: &wgpu::Device) -> Self {
        // Something has to be bound even if there are no lights.
        let (sides, all) = create_maps(device, 1, 1);
        Self {
            sides,
            all,
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("nearest"),
                ..Default::default()
            }),
        }
    }

    /// Makes room for a number of lights. Returns whether that replaced the maps.
    pub fn reserve(&mut self, device: &wgpu::Device, count: usize) -> bool {
        let is_placeholder = self.all.texture().width() < MAP_SIZE;
        if count == 0 || (!is_placeholder && count * FACES <= self.sides.len()) {
            return false;
        }
        let count = count.next_power_of_two().min(MAX_SHADOWED);
        (self.sides, self.all) = create_maps(device, MAP_SIZE, count as u32);
        true
    }
}

fn create_maps(
    device: &wgpu::Device,
    size: u32,
    count: u32,
) -> (Vec<wgpu::TextureView>, wgpu::TextureView) {
    let layers = count * FACES as u32;
    let texture = texture(
        device,
        "point light shadow maps",
        extent(size, size, layers),
        1,
        MAP_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let sides = (0..layers)
        .map(|layer| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    let all = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::CubeArray),
        ..Default::default()
    });
    (sides, all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, PointLight};

    fn light(position: Vec3, light: PointLight) -> LightInstance {
        LightInstance { position, light }
    }

    #[test]
    fn important_lights_come_first_and_invisible_ones_are_left_out() {
        let bright = |color: f32| PointLight {
            color: Vec3::splat(color),
            range: 5.0,
            ..Default::default()
        };
        let lights = [
            light(Vec3::Z * -50.0, bright(10.0)),
            light(Vec3::Z * -5.0, bright(10.0)),
            light(Vec3::Z * -5.0, bright(20.0)),
            light(Vec3::Z * -5.0, bright(0.0)),
            // Behind the camera, but the second one reaches into view.
            light(Vec3::Z * 20.0, bright(10.0)),
            light(Vec3::Z * 4.0, bright(10.0)),
        ];
        let view = ViewVolume::of_camera(&Camera::default(), 1.0);
        let selected = select(&lights, &view);
        let expected = [&lights[2], &lights[5], &lights[1], &lights[0]];
        assert!(std::iter::zip(&selected, expected).all(|(a, b)| std::ptr::eq(*a, b)));
        assert_eq!(selected.len(), expected.len());
    }

    #[test]
    fn a_limited_number_of_lights_get_consecutive_shadow_maps() {
        let lights: Vec<_> = (0..20)
            .map(|i| {
                let shadows = i % 2 == 0;
                light(
                    Vec3::ZERO,
                    PointLight {
                        shadows,
                        ..Default::default()
                    },
                )
            })
            .collect();
        let selected: Vec<_> = lights.iter().collect();
        let maps: Vec<_> = to_raw(&selected).iter().map(|raw| raw.shadow[0]).collect();
        assert_eq!(maps[..5], [0.0, -1.0, 1.0, -1.0, 2.0]);
        assert_eq!(maps[14..], [7.0, -1.0, -1.0, -1.0, -1.0, -1.0]);
        assert_eq!(shadowed(&selected).count(), MAX_SHADOWED);
    }

    #[test]
    fn every_direction_is_covered_by_the_side_it_points_to() {
        let position = Vec3::new(3.0, -2.0, 7.0);
        let light = light(position, PointLight::default());
        let sides = sides(&light);
        for (i, (_, _, forward)) in SIDES.iter().enumerate() {
            let (right, up, _) = SIDES[i];
            let point = position + (forward + right * 0.5 - up * 0.25) * 4.0;
            let p = sides[i].0.project_point3(point);
            let depth = 1.0 - near_plane(&light) / 4.0;
            assert!(p.abs_diff_eq(Vec3::new(0.5, -0.25, depth), 1e-4), "{p}");
            for (j, (_, volume)) in sides.iter().enumerate() {
                assert_eq!(volume.contains(point, 0.1), i == j);
            }
        }
    }
}
