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
