use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
}

impl Vertex {
    pub(crate) const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
}

/// Triangle mesh data on the CPU, ready to be uploaded to a renderer.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    /// A cube centered on the origin.
    pub fn cube(size: f32) -> Self {
        let half = size / 2.0;
        let mut mesh = Self::default();
        for normal in [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ] {
            mesh.push_quad(normal * half, normal, Vec2::splat(half));
        }
        mesh
    }

    /// A flat rectangle on the XZ plane, facing +Y.
    pub fn plane(size: Vec2) -> Self {
        let mut mesh = Self::default();
        mesh.push_quad(Vec3::ZERO, Vec3::Y, size / 2.0);
        mesh
    }

    /// Adds a quad facing `normal`, which must be an axis.
    fn push_quad(&mut self, center: Vec3, normal: Vec3, half: Vec2) {
        // Choose u and v so that u × v = normal, giving counter-clockwise winding.
        let u = if normal.x == 0.0 { Vec3::X } else { Vec3::Y };
        let v = normal.cross(u);
        let first = self.vertices.len() as u32;
        for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            self.vertices.push(Vertex {
                position: center + u * su * half.x + v * sv * half.y,
                normal,
            });
        }
        self.indices
            .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_wind_counter_clockwise_around_their_normals() {
        for mesh in [MeshData::cube(2.0), MeshData::plane(Vec2::new(3.0, 5.0))] {
            for triangle in mesh.indices.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[triangle[i] as usize]);
                let face = (b.position - a.position).cross(c.position - a.position);
                assert!(face.normalize().abs_diff_eq(a.normal, 1e-6));
            }
        }
    }

    #[test]
    fn plane_size_is_x_by_z() {
        let mesh = MeshData::plane(Vec2::new(3.0, 5.0));
        assert!(mesh.vertices.iter().all(|v| v.position.x.abs() == 1.5));
        assert!(mesh.vertices.iter().all(|v| v.position.z.abs() == 2.5));
    }
}
