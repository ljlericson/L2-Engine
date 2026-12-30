//! Shadow maps for the sun.
//!
//! The view is split by distance into cascades that each get a map of the same
//! size, so that shadows close to the camera are sharper than distant ones.

use glam::{Mat4, Vec3, Vec4};

use crate::{Bounds, Camera, gpu_util::extent};

pub(crate) const CASCADES: usize = 4;
pub(crate) const MAP_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Shadows this close to the camera share the first cascade.
const FIRST_SPLIT_NEAR: f32 = 1.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Cascade {
    /// World to shadow map, with depth from 0 near the sun to 1.
    pub matrix: Mat4,
    /// The area covered, in meters.
    pub width: f32,
    pub depth_range: f32,
    /// The size of the map in pixels.
    map_size: u32,
}

impl Cascade {
    pub fn texel_size(&self) -> f32 {
        self.width / self.map_size as f32
    }

    /// Whether any part of a sphere may be on the map. What is behind everything that is
    /// visible, as seen from the sun, does not matter.
    pub fn contains(&self, center: Vec3, radius: f32) -> bool {
        let place = self.matrix.transform_point3(center);
        let reach = 1.0 + 2.0 * radius / self.width;
        place.x.abs() <= reach
            && place.y.abs() <= reach
            && place.z <= 1.0 + radius / self.depth_range
    }
}

pub(crate) struct Cascades {
    /// The direction of the maps' axes.
    pub right: Vec3,
    pub up: Vec3,
    pub cascades: [Cascade; CASCADES],
}

impl Cascades {
    /// Fits shadow maps that are `map_size` pixels wide to the view up to `distance`.
    /// `casters` holds a bounding sphere for everything that casts shadows.
    pub fn new(
        camera: &Camera,
        aspect: f32,
        to_sun: Vec3,
        distance: f32,
        map_size: u32,
        casters: impl Iterator<Item = (Vec3, f32)>,
    ) -> Self {
        let forward = -to_sun;
        let reference = if to_sun.y.abs() > 0.99 {
            Vec3::X
        } else {
            Vec3::Y
        };
        let right = forward.cross(reference).normalize();
        let up = right.cross(forward);
        // Casters between the sun and the view matter even if out of sight.
        let nearest_caster = casters
            .map(|(center, radius)| forward.dot(center) - radius)
            .fold(f32::INFINITY, f32::min);

        let tan_y = (camera.fov_y / 2.0).tan();
        // Squared distance from the view axis to a corner, at distance 1.
        let corner = tan_y * tan_y * (1.0 + aspect * aspect);
        let mut near = camera.near;
        let cascades = std::array::from_fn(|i| {
            let fraction = (i + 1) as f32 / CASCADES as f32;
            let logarithmic = FIRST_SPLIT_NEAR * (distance / FIRST_SPLIT_NEAR).powf(fraction);
            let uniform = distance * fraction;
            let far = logarithmic * 0.8 + uniform * 0.2;

            // A sphere has the same size however the camera turns, which keeps
            // shadow edges from shimmering.
            let along = ((near + far) / 2.0 * (1.0 + corner)).min(far);
            let radius = (corner * far * far + (far - along).powi(2)).sqrt();
            let center = camera.position + camera.rotation * Vec3::NEG_Z * along;
            near = far;

            // Leave room for the blur, which reads beyond the edge.
            let width = 2.0 * radius * 1.15;
            // Moving in whole texels also prevents shimmering.
            let texel = width / map_size as f32;
            let snap = |axis: Vec3| (axis.dot(center) / texel).floor() * texel;
            let (x, y) = (snap(right), snap(up));
            let middle = forward.dot(center);
            let start = (middle - radius).min(nearest_caster);
            let depth_range = middle + radius - start;

            let scale = 2.0 / width;
            let matrix = Mat4::from_cols(
                (right * scale).extend(-x * scale),
                (up * scale).extend(-y * scale),
                (forward / depth_range).extend(-start / depth_range),
                Vec4::W,
            )
            .transpose();
            Cascade {
                matrix,
                width,
                depth_range,
                map_size,
            }
        });
        Self {
            right,
            up,
            cascades,
        }
    }
}

/// A sphere around a transformed box.
pub(crate) fn bounding_sphere(bounds: Bounds, transform: Mat4) -> (Vec3, f32) {
    let half = bounds.size() / 2.0;
    let [x, y, z] = [
        transform.x_axis * half.x,
        transform.y_axis * half.y,
        transform.z_axis * half.z,
    ]
    .map(Vec4::truncate);
    // The four corners on one side. Those on the other side are as far away.
    let corners = [x + y + z, x + y - z, x - y + z, x - y - z];
    let radius = corners.map(Vec3::length_squared).into_iter();
    let radius = radius.fold(0.0, f32::max).sqrt();
    (transform.transform_point3(bounds.center()), radius)
}

pub(crate) struct ShadowMaps {
    pub layers: [wgpu::TextureView; CASCADES],
    pub all: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
}

impl ShadowMaps {
    pub fn new(device: &wgpu::Device, size: u32) -> Self {
        let texture = crate::gpu_util::texture(
            device,
            "shadow maps",
            extent(size, size, CASCADES as u32),
            1,
            MAP_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let layers = std::array::from_fn(|i| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2),
                base_array_layer: i as u32,
                array_layer_count: Some(1),
                ..Default::default()
            })
        });
        Self {
            layers,
            all: texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("shadow comparison"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                compare: Some(wgpu::CompareFunction::LessEqual),
                ..Default::default()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn cascades_cover_the_view_and_all_casters() {
        let camera = Camera {
            position: Vec3::new(3.0, 2.0, -7.0),
            rotation: Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.3),
            ..Default::default()
        };
        let aspect = 16.0 / 9.0;
        let to_sun = Vec3::new(0.3, 0.8, -0.2).normalize();
        let caster = camera.position + to_sun * 500.0;
        let cascades = Cascades::new(
            &camera,
            aspect,
            to_sun,
            100.0,
            2048,
            [(caster, 2.0)].into_iter(),
        );

        let tan = (camera.fov_y / 2.0).tan();
        for depth in [0.1, 1.0, 5.0, 20.0, 60.0, 99.0] {
            for (x, y) in [(0.0, 0.0), (1.0, 1.0), (-1.0, 1.0), (1.0, -1.0)] {
                let view = Vec3::new(x * tan * aspect, y * tan, -1.0) * depth;
                let point = camera.position + camera.rotation * view;
                let covered = cascades.cascades.iter().any(|cascade| {
                    let p = cascade.matrix.project_point3(point);
                    p.x.abs() < 0.95 && p.y.abs() < 0.95 && (0.0..=1.0).contains(&p.z)
                });
                assert!(covered, "nothing covers {point}");
            }
        }
        for cascade in &cascades.cascades {
            assert!(cascade.matrix.project_point3(caster).z >= 0.0);
        }
        // Each cascade is sharper than the next.
        assert!(cascades.cascades.is_sorted_by(|a, b| a.width < b.width));
    }

    #[test]
    fn bounding_spheres_touch_the_farthest_corner() {
        let bounds = Bounds {
            min: Vec3::new(-1.0, 0.0, 2.0),
            max: Vec3::new(3.0, 1.0, 2.5),
        };
        // Turning after scaling unevenly also shears whatever was turned before.
        let transform = Mat4::from_translation(Vec3::new(5.0, 6.0, 7.0))
            * Mat4::from_scale(Vec3::new(1.0, 3.0, -0.5))
            * Mat4::from_rotation_z(0.8);
        let (center, radius) = bounding_sphere(bounds, transform);
        let corners = bounds.corners().map(|p| transform.transform_point3(p));
        let farthest = corners.map(|corner| corner.distance(center));
        let farthest = farthest.into_iter().fold(0.0, f32::max);
        assert!((radius - farthest).abs() < 1e-4, "{radius} {farthest}");
    }

    #[test]
    fn small_camera_movements_do_not_shift_texels_by_fractions() {
        let to_sun = Vec3::new(0.3, 0.8, -0.2).normalize();
        let origin_in_texels = |x: f32| {
            let camera = Camera {
                position: Vec3::X * x,
                ..Default::default()
            };
            let cascades = Cascades::new(&camera, 1.0, to_sun, 100.0, 2048, std::iter::empty());
            cascades.cascades[0].matrix.project_point3(Vec3::ZERO).x * 1024.0
        };
        let shift = origin_in_texels(0.0123) - origin_in_texels(0.0);
        assert!((shift - shift.round()).abs() < 0.01, "shifted by {shift}");
    }
}
