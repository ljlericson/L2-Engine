use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub position: Vec3,
    pub normal: Vec3,
    pub uv: Vec2,
}

impl Vertex {
    pub(crate) const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
}

/// An axis-aligned box.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}

impl Bounds {
    /// The smallest box around some points, or `None` if there are none.
    pub fn around(points: impl IntoIterator<Item = Vec3>) -> Option<Self> {
        points
            .into_iter()
            .map(|point| Self {
                min: point,
                max: point,
            })
            .reduce(|a, b| a.union(b))
    }

    /// The smallest box around both.
    pub fn union(&self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn corners(&self) -> [Vec3; 8] {
        std::array::from_fn(|i| {
            let upper = glam::BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0);
            Vec3::select(upper, self.max, self.min)
        })
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) / 2.0
    }

    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }
}

/// Which bones a vertex follows, and how much each of them matters.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct VertexSkin {
    /// Indices into the list given to [`Scene::add_skin`](crate::Scene::add_skin).
    pub bones: [u16; 4],
    /// These add up to 1.
    pub weights: [f32; 4],
}

/// Triangle mesh data on the CPU, ready to be uploaded to a renderer.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    /// One for each vertex, or empty if the mesh does not bend.
    pub skin: Vec<VertexSkin>,
}

impl MeshData {
    /// A cube centered on the origin. Every face shows the whole texture.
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
            mesh.push_quad(normal * half, normal, Vec2::splat(half), Vec2::ONE);
        }
        mesh
    }

    /// A flat rectangle on the XZ plane, facing +Y. The texture covers one unit
    /// and repeats.
    pub fn plane(size: Vec2) -> Self {
        let mut mesh = Self::default();
        mesh.push_quad(Vec3::ZERO, Vec3::Y, size / 2.0, size);
        mesh
    }

    /// A smooth sphere centered on the origin.
    pub fn sphere(radius: f32) -> Self {
        const RINGS: u32 = 48;
        const SEGMENTS: u32 = 96;
        let mut mesh = Self::default();
        for ring in 0..=RINGS {
            let v = ring as f32 / RINGS as f32;
            let (ring_radius, y) = (v * std::f32::consts::PI).sin_cos();
            for segment in 0..=SEGMENTS {
                let u = segment as f32 / SEGMENTS as f32;
                let (sin, cos) = (u * std::f32::consts::TAU).sin_cos();
                let normal = Vec3::new(ring_radius * sin, y, ring_radius * cos);
                mesh.vertices.push(Vertex {
                    position: normal * radius,
                    normal,
                    uv: Vec2::new(u, v),
                });
            }
        }
        for ring in 0..RINGS {
            for segment in 0..SEGMENTS {
                let a = ring * (SEGMENTS + 1) + segment;
                let b = a + SEGMENTS + 1;
                // At the poles, one of the two triangles would have no area.
                if ring > 0 {
                    mesh.indices.extend([a, b, a + 1]);
                }
                if ring < RINGS - 1 {
                    mesh.indices.extend([a + 1, b, b + 1]);
                }
            }
        }
        mesh
    }

    /// The box around all vertices, or `None` if there are none.
    pub fn bounds(&self) -> Option<Bounds> {
        Bounds::around(self.vertices.iter().map(|vertex| vertex.position))
    }

    /// Adds a quad facing `normal`, which must be an axis, with texture
    /// coordinates from zero to `uv_size`.
    fn push_quad(&mut self, center: Vec3, normal: Vec3, half: Vec2, uv_size: Vec2) {
        // The quad's own right and up. Sides stay upright, and the top continues
        // from the front. right × up = normal gives counter-clockwise winding.
        let up = if normal.y == 0.0 {
            Vec3::Y
        } else {
            Vec3::NEG_Z * normal.y
        };
        let right = up.cross(normal);
        let first = self.vertices.len() as u32;
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            self.vertices.push(Vertex {
                position: center + right * x * half.x + up * y * half.y,
                normal,
                uv: Vec2::new(1.0 + x, 1.0 - y) / 2.0 * uv_size,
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
    fn sphere_faces_outward() {
        let mesh = MeshData::sphere(2.0);
        for triangle in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[triangle[i] as usize].position);
            let face = (b - a).cross(c - a);
            assert!(face.dot(a + b + c) > 0.0, "{a} {b} {c}");
        }
    }

    #[test]
    fn plane_size_is_x_by_z() {
        let mesh = MeshData::plane(Vec2::new(3.0, 5.0));
        assert!(mesh.vertices.iter().all(|v| v.position.x.abs() == 1.5));
        assert!(mesh.vertices.iter().all(|v| v.position.z.abs() == 2.5));
    }
}
