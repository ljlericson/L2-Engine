//! Point lights and their shadow maps.
//!
//! Each light that casts shadows looks in all six directions along the axes and
//! draws what it sees onto the sides of a cube.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::{
    LightInstance, Quality,
    camera::ViewVolume,
    gpu_util::{extent, texture},
    shadows::MAP_FORMAT,
};

/// Lights in view. Must match the array in `shadows.wgsl`.
pub(crate) const MAX_LIGHTS: usize = 256;
/// Lights in view that cast shadows.
pub(crate) const MAX_SHADOWED: usize = Quality::MAX_LAMP_SHADOWS as usize;
pub(crate) const FACES: usize = 6;

/// Mirrors `PointLight` in `shadows.wgsl`, which explains the fields.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct LightRaw {
    position: [f32; 4],
    color: [f32; 4],
    shadow: [f32; 4],
}

/// Chooses the lights to draw, most important first.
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

/// The lights of a selection that get a shadow map, of which there are at most `count`.
pub(crate) fn shadowed<'a>(
    selected: &'a [&'a LightInstance],
    count: u32,
) -> impl Iterator<Item = &'a LightInstance> {
    let casts = selected.iter().filter(|instance| instance.light.shadows);
    casts.take((count as usize).min(MAX_SHADOWED)).copied()
}

/// `maps` are the shadow maps of the first lights that cast shadows.
pub(crate) fn to_raw(selected: &[&LightInstance], maps: &[usize]) -> Vec<LightRaw> {
    let mut maps = maps.iter();
    selected
        .iter()
        .map(|instance| {
            let light = &instance.light;
            let map = light.shadows.then(|| maps.next()).flatten();
            LightRaw {
                position: instance.position.extend(light.range).to_array(),
                color: light.color.extend(light.radius.max(0.0)).to_array(),
                shadow: [
                    map.map_or(-1.0, |map| *map as f32),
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

/// What a shadow map shows depends on this part of a light.
type Source = (Vec3, f32);

/// The light and the objects that it sees.
type Contents = (Source, u64);

pub(crate) struct LightShadowMaps {
    size: u32,
    /// The light of each cube.
    sources: Vec<Option<Source>>,
    /// What was drawn onto each side.
    contents: Vec<Option<Contents>>,
    /// One view per side of each cube.
    pub sides: Vec<wgpu::TextureView>,
    pub all: wgpu::TextureView,
    /// Reads exact depths.
    pub sampler: wgpu::Sampler,
}

impl LightShadowMaps {
    /// `size` is the width of each side in pixels.
    pub fn new(device: &wgpu::Device, size: u32) -> Self {
        // Something has to be bound even if there are no lights.
        let (sides, all) = create_maps(device, 1, 1);
        Self {
            size,
            sources: Vec::new(),
            contents: Vec::new(),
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
        if count <= self.sources.len() {
            return false;
        }
        let count = count.next_power_of_two().min(MAX_SHADOWED);
        (self.sides, self.all) = create_maps(device, self.size, count as u32);
        self.sources = vec![None; count];
        self.contents = vec![None; count * FACES];
        true
    }

    /// Chooses a map for each light, which are no more than there is room for. A light keeps
    /// its map for as long as it does not move, so that it may not have to be drawn again.
    pub fn assign(&mut self, lights: &[&LightInstance]) -> Vec<usize> {
        let sources = lights
            .iter()
            .map(|light| (light.position, near_plane(light)));
        let sources: Vec<_> = sources.collect();
        let mut free = vec![true; self.sources.len()];
        let mut keep = |source: &Source| {
            let is_same = |i: &usize| free[*i] && self.sources[*i] == Some(*source);
            let map = (0..free.len()).find(is_same)?;
            free[map] = false;
            Some(map)
        };
        let maps: Vec<_> = sources.iter().map(&mut keep).collect();
        let mut free = (0..free.len()).filter(|i| free[*i]);
        let maps = maps.into_iter().zip(sources).map(|(map, source)| {
            let map = map.or_else(|| free.next()).expect("there is enough room");
            self.sources[map] = Some(source);
            map
        });
        maps.collect()
    }

    /// Notes what is about to be drawn onto a side, or `None` if that changes all the time.
    /// Returns `false` if it is already there.
    pub fn needs(&mut self, side: usize, objects: Option<u64>) -> bool {
        let source = self.sources[side / FACES];
        let contents = source.zip(objects);
        let is_known = contents.is_some() && contents == self.contents[side];
        self.contents[side] = contents;
        !is_known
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
    fn a_limited_number_of_lights_get_shadow_maps() {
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
        let raw = to_raw(&selected, &[2, 0, 1]);
        let maps: Vec<_> = raw.iter().map(|raw| raw.shadow[0]).collect();
        assert_eq!(maps[..5], [2.0, -1.0, 0.0, -1.0, 1.0]);
        assert_eq!(maps[5..], [-1.0; 15]);
        assert_eq!(shadowed(&selected, 3).count(), 3);
        assert_eq!(shadowed(&selected, 100).count(), MAX_SHADOWED);
    }

    #[test]
    fn shadow_maps_are_only_drawn_again_when_they_changed() {
        let gpu = crate::GpuContext::headless().expect("this test needs a graphics adapter");
        let mut maps = LightShadowMaps::new(&gpu.device, 16);
        assert!(maps.reserve(&gpu.device, 3) && !maps.reserve(&gpu.device, 4));
        let [a, b, c] = [1.0, 2.0, 3.0].map(|x| light(Vec3::X * x, PointLight::default()));
        assert_eq!(maps.assign(&[&a, &b]), [0, 1]);
        assert!(maps.needs(6, Some(7)) && !maps.needs(6, Some(7)));
        // Another order, and a new light.
        assert_eq!(maps.assign(&[&c, &b, &a]), [2, 1, 0]);
        assert!(!maps.needs(6, Some(7)) && maps.needs(6, Some(8)));
        // What always changes is always drawn, also once afterwards.
        assert!(maps.needs(6, None) && maps.needs(6, None) && maps.needs(6, Some(8)));
        // The map belongs to another light now.
        let moved = light(Vec3::Y, PointLight::default());
        assert_eq!(maps.assign(&[&a, &moved, &c]), [0, 1, 2]);
        assert!(maps.needs(6, Some(8)));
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
