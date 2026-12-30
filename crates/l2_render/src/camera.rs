use glam::{Mat4, Quat, Vec3, camera::rh::proj::directx::perspective_infinite_reverse};

/// A perspective camera. With an identity rotation it looks down -Z.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub position: Vec3,
    pub rotation: Quat,
    /// Vertical field of view in radians.
    pub fov_y: f32,
    /// Distance to the near plane. There is no far plane.
    pub near: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            fov_y: 60_f32.to_radians(),
            near: 0.1,
        }
    }
}

impl Camera {
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        let view = Mat4::from_rotation_translation(self.rotation, self.position).inverse();
        // Reversed Z (near = 1, infinity = 0) spreads floating-point depth
        // precision evenly over distance, which avoids z-fighting far away.
        perspective_infinite_reverse(self.fov_y, aspect, self.near) * view
    }
}

/// The part of space that is visible from a point.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ViewVolume {
    pub origin: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    /// Tangents of half the angle of view.
    pub tan_x: f32,
    pub tan_y: f32,
}

impl ViewVolume {
    pub fn of_camera(camera: &Camera, aspect: f32) -> Self {
        let tan_y = (camera.fov_y / 2.0).tan();
        Self {
            origin: camera.position,
            right: camera.rotation * Vec3::X,
            up: camera.rotation * Vec3::Y,
            forward: camera.rotation * Vec3::NEG_Z,
            tan_x: tan_y * aspect,
            tan_y,
        }
    }

    /// Whether any part of a sphere may be visible.
    pub fn contains(&self, center: Vec3, radius: f32) -> bool {
        let offset = center - self.origin;
        let depth = offset.dot(self.forward);
        // The distance to the two planes that limit the view along an axis.
        let inside = |axis: Vec3, tan: f32| {
            let outside = offset.dot(axis).abs() - depth * tan;
            outside <= radius * (1.0 + tan * tan).sqrt()
        };
        depth >= -radius && inside(self.right, self.tan_x) && inside(self.up, self.tan_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_is_one_at_near_plane_and_falls_with_distance() {
        let vp = Camera::default().view_projection(1.0);
        let depth = |z: f32| vp.project_point3(Vec3::new(0.0, 0.0, z)).z;
        assert!((depth(-0.1) - 1.0).abs() < 1e-5);
        assert!(depth(-1.0) > depth(-10.0));
        assert!(depth(-10_000.0) > 0.0);
    }

    #[test]
    fn view_volume_agrees_with_the_projection() {
        let camera = Camera {
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_y(0.8) * Quat::from_rotation_x(0.4),
            ..Default::default()
        };
        let volume = ViewVolume::of_camera(&camera, 1.5);
        let matrix = camera.view_projection(1.5);
        for i in 0..1000 {
            let coordinate = |n: i32| ((i * n) % 101) as f32 / 5.0 - 10.0;
            let point = Vec3::new(coordinate(7), coordinate(13), coordinate(29));
            let clip = matrix * point.extend(1.0);
            let visible = clip.w > 0.0 && clip.x.abs() <= clip.w && clip.y.abs() <= clip.w;
            assert_eq!(volume.contains(point, 0.0), visible, "{point}");
            assert!(volume.contains(point, 30.0));
        }
    }

    #[test]
    fn right_and_up_map_to_positive_ndc() {
        let camera = Camera {
            position: Vec3::new(0.0, 0.0, 5.0),
            ..Default::default()
        };
        let p = camera
            .view_projection(1.0)
            .project_point3(Vec3::new(1.0, 1.0, 0.0));
        assert!(p.x > 0.0 && p.y > 0.0);
    }
}
