//! Makes simpler versions of a mesh, to be shown when it is far away.
//!
//! Again and again, a vertex is moved onto one of its neighbors, where that changes the shape
//! the least. How much it does is measured by the distance to the planes of all triangles
//! that were there before (Garland and Heckbert 1997). The simpler versions use some of the
//! same vertices, so they only need indices of their own, and still follow bones.

use std::collections::HashMap;

use glam::{DMat3, DVec3, Vec3};

use crate::{MeshData, Vertex};

/// Meshes with fewer triangles are not worth it.
const FEWEST: usize = 200;
/// Each version has this share of the triangles of the one before.
const SHARE: f32 = 0.45;
const VERSIONS: usize = 5;

/// Versions of a mesh with fewer and fewer triangles, for when it is far away.
///
/// Making them takes much longer than uploading the mesh. This does not need the renderer,
/// so another thread can do it while the game goes on.
#[derive(Clone, Debug, Default)]
pub struct MeshVersions(pub(crate) Vec<Simpler>);

impl MeshVersions {
    pub fn new(mesh: &MeshData) -> Self {
        Self(simplify(mesh))
    }
}

/// A simpler version of a mesh.
#[derive(Clone, Debug)]
pub(crate) struct Simpler {
    pub indices: Vec<u32>,
    /// About how far any part of it is from the original, at most, in the units of the mesh.
    pub error: f32,
}

/// Measures how far a point is from a number of planes.
#[derive(Clone, Copy)]
struct Planes {
    square: DMat3,
    linear: DVec3,
    constant: f64,
    weight: f64,
}

impl Planes {
    /// Without any planes.
    const NONE: Self = Self {
        square: DMat3::ZERO,
        linear: DVec3::ZERO,
        constant: 0.0,
        weight: 0.0,
    };

    fn new(normal: DVec3, point: DVec3, weight: f64) -> Self {
        let distance = -normal.dot(point);
        Self {
            square: DMat3::from_cols(normal * normal.x, normal * normal.y, normal * normal.z)
                * weight,
            linear: normal * distance * weight,
            constant: distance * distance * weight,
            weight,
        }
    }

    fn add(&mut self, other: &Self) {
        self.square += other.square;
        self.linear += other.linear;
        self.constant += other.constant;
        self.weight += other.weight;
    }

    /// The average squared distance.
    fn error(&self, point: DVec3) -> f64 {
        let sum = point.dot(self.square * point) + 2.0 * self.linear.dot(point) + self.constant;
        (sum / self.weight.max(f64::MIN_POSITIVE)).max(0.0)
    }
}

/// Returns versions with fewer and fewer triangles.
fn simplify(mesh: &MeshData) -> Vec<Simpler> {
    let count = mesh.indices.len() / 3;
    if count < FEWEST || mesh.vertices.iter().any(|v| !v.position.is_finite()) {
        return Vec::new();
    }
    let mut work = Work::new(mesh);
    let mut versions = Vec::new();
    let mut target = count;
    for _ in 0..VERSIONS {
        target = (target as f32 * SHARE) as usize;
        let before = work.triangles.len();
        work.reduce(target.max(FEWEST / 8));
        // It cannot get much simpler.
        if work.triangles.len() as f32 > before as f32 * 0.8 {
            break;
        }
        versions.push(Simpler {
            indices: work.triangles.iter().flatten().copied().collect(),
            // That was an average. Measured on spheres, the worst places are off by twice as much.
            error: 2.0 * work.error.sqrt() as f32,
        });
    }
    versions
}

struct Work<'a> {
    vertices: &'a [Vertex],
    /// Each place once, though several vertices with different normals may be there.
    places: Vec<DVec3>,
    place_of: Vec<u32>,
    vertices_at: Vec<Vec<u32>>,
    planes: Vec<Planes>,
    /// Indices of vertices.
    triangles: Vec<[u32; 3]>,
    /// The largest squared one so far.
    error: f64,
}

impl<'a> Work<'a> {
    fn new(mesh: &'a MeshData) -> Self {
        let mut places = Vec::new();
        let mut vertices_at: Vec<Vec<u32>> = Vec::new();
        let mut known = HashMap::new();
        let mut place_of = Vec::new();
        for (i, vertex) in mesh.vertices.iter().enumerate() {
            // Adding zero turns -0 into 0.
            let key = (vertex.position + 0.0).to_array().map(f32::to_bits);
            let place = *known.entry(key).or_insert_with(|| {
                places.push(vertex.position.as_dvec3());
                vertices_at.push(Vec::new());
                places.len() as u32 - 1
            });
            place_of.push(place);
            vertices_at[place as usize].push(i as u32);
        }
        let triangles = mesh.indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]);
        let mut work = Self {
            vertices: &mesh.vertices,
            planes: vec![Planes::NONE; places.len()],
            places,
            place_of,
            vertices_at,
            triangles: triangles.collect(),
            error: 0.0,
        };
        work.triangles
            .retain(|t| is_triangle(t.map(|v| work.place_of[v as usize])));
        work.measure();
        work
    }

    fn corners(&self, triangle: &[u32; 3]) -> [u32; 3] {
        triangle.map(|vertex| self.place_of[vertex as usize])
    }

    fn points(&self, corners: [u32; 3]) -> [DVec3; 3] {
        corners.map(|place| self.places[place as usize])
    }

    /// Finds the planes around each place.
    fn measure(&mut self) {
        // How many triangles are on each edge, and a normal of one.
        let mut edges: HashMap<(u32, u32), (u32, DVec3)> = HashMap::new();
        for triangle in &self.triangles {
            let corners = self.corners(triangle);
            let [a, b, c] = self.points(corners);
            let cross = (b - a).cross(c - a);
            let normal = cross.normalize_or_zero();
            let planes = Planes::new(normal, a, cross.length() / 2.0);
            for i in 0..3 {
                self.planes[corners[i] as usize].add(&planes);
                let edge = (corners[i], corners[(i + 1) % 3]);
                let edge = (edge.0.min(edge.1), edge.0.max(edge.1));
                edges.entry(edge).or_insert((0, normal)).0 += 1;
            }
        }
        // Where the mesh ends, a plane that stands on it keeps the outline.
        for ((a, b), (count, normal)) in edges {
            if count == 1 {
                let (from, to) = (self.places[a as usize], self.places[b as usize]);
                let along = to - from;
                let side = along.cross(normal).normalize_or_zero();
                let planes = Planes::new(side, from, along.length_squared());
                self.planes[a as usize].add(&planes);
                self.planes[b as usize].add(&planes);
            }
        }
    }

    /// Goes on until there are no more triangles than this, or nothing can be removed.
    fn reduce(&mut self, target: usize) {
        while self.triangles.len() > target {
            let mut around = vec![Vec::new(); self.places.len()];
            let mut moves = Vec::new();
            for (i, triangle) in self.triangles.iter().enumerate() {
                let corners = self.corners(triangle);
                for k in 0..3 {
                    around[corners[k] as usize].push(i as u32);
                    // Both directions are found, if not here then in the next triangle.
                    for (from, to) in [
                        (corners[k], corners[(k + 1) % 3]),
                        (corners[(k + 1) % 3], corners[k]),
                    ] {
                        let mut planes = self.planes[from as usize];
                        planes.add(&self.planes[to as usize]);
                        moves.push((planes.error(self.places[to as usize]), from, to));
                    }
                }
            }
            moves.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));

            // Only the better half, because better ones may follow from these.
            let limit = moves[moves.len() / 2].0;
            let mut touched = vec![false; self.places.len()];
            let mut destination: Vec<u32> = (0..self.places.len() as u32).collect();
            let mut left = self.triangles.len();
            for (error, from, to) in moves {
                if left <= target || error > limit {
                    break;
                }
                if touched[from as usize] || touched[to as usize] {
                    continue;
                }
                let nearby = &around[from as usize];
                if nearby.iter().any(|i| self.flips(*i, from, to)) {
                    continue;
                }
                for i in nearby {
                    let corners = self.corners(&self.triangles[*i as usize]);
                    corners.iter().for_each(|c| touched[*c as usize] = true);
                    left -= usize::from(corners.contains(&to));
                }
                destination[from as usize] = to;
                let planes = self.planes[from as usize];
                self.planes[to as usize].add(&planes);
                self.error = self.error.max(error);
            }

            let before = self.triangles.len();
            for i in 0..before {
                let triangle = self.triangles[i];
                self.triangles[i] = triangle.map(|vertex| {
                    let place = self.place_of[vertex as usize];
                    match destination[place as usize] {
                        to if to == place => vertex,
                        to => self.most_similar(vertex, to),
                    }
                });
            }
            let place_of = &self.place_of;
            self.triangles
                .retain(|t| is_triangle(t.map(|vertex| place_of[vertex as usize])));
            if self.triangles.len() == before {
                break;
            }
        }
    }

    /// Whether a triangle would face another way after moving one of its corners.
    fn flips(&self, triangle: u32, from: u32, to: u32) -> bool {
        let corners = self.corners(&self.triangles[triangle as usize]);
        if corners.contains(&to) {
            // It disappears.
            return false;
        }
        let normal = |[a, b, c]: [DVec3; 3]| (b - a).cross(c - a);
        let before = normal(self.points(corners));
        let after = normal(self.points(corners.map(|c| if c == from { to } else { c })));
        // Many small turns would add up, so also compare with how it is supposed to look.
        let vertices = self.triangles[triangle as usize].map(|i| self.vertices[i as usize]);
        let lit = vertices.iter().map(|vertex| vertex.normal).sum::<Vec3>();
        let lit = lit.as_dvec3().normalize_or_zero();
        before.dot(after) <= 0.3 * before.length() * after.length()
            || before.dot(lit) > 0.0 && after.dot(lit) <= 0.3 * after.length()
    }

    /// The vertex at a place that looks the most like another one. Textures and hard edges
    /// would otherwise be mixed up.
    fn most_similar(&self, vertex: u32, place: u32) -> u32 {
        let wanted = &self.vertices[vertex as usize];
        let difference = |i: &u32| {
            let other = &self.vertices[*i as usize];
            other.uv.distance_squared(wanted.uv) * 4.0
                + other.normal.distance_squared(wanted.normal)
        };
        let vertices = self.vertices_at[place as usize].iter();
        let best = vertices.min_by(|a, b| difference(a).total_cmp(&difference(b)));
        *best.expect("every place has a vertex")
    }
}

fn is_triangle([a, b, c]: [u32; 3]) -> bool {
    a != b && b != c && c != a
}

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;

    #[test]
    fn spheres_stay_round() {
        let sphere = MeshData::sphere(2.0);
        let versions = simplify(&sphere);
        assert!(versions.len() >= 3);
        let mut last = (sphere.indices.len(), 0.0);
        for version in &versions {
            assert!(version.indices.len() < last.0 * 2 / 3 && version.error >= last.1);
            last = (version.indices.len(), version.error);
            for triangle in version.indices.chunks_exact(3) {
                let [a, b, c] = [0, 1, 2].map(|i| sphere.vertices[triangle[i] as usize].position);
                let middle = (a + b + c) / 3.0;
                // It still faces outward, and is as close as promised.
                assert!((b - a).cross(c - a).dot(middle) > 0.0);
                let off = 2.0 - middle.length();
                assert!(off < 1.1 * version.error, "{off}, {}", version.error);
            }
        }
        assert!(versions[1].error < 0.03, "{}", versions[1].error);
    }

    #[test]
    fn flat_surfaces_need_few_triangles_and_keep_their_outline() {
        const SIZE: u32 = 20;
        let mut grid = MeshData::default();
        for i in 0..(SIZE + 1) * (SIZE + 1) {
            let uv = Vec2::new((i % (SIZE + 1)) as f32, (i / (SIZE + 1)) as f32) / SIZE as f32;
            grid.vertices.push(Vertex {
                position: Vec3::new(uv.x, 0.0, uv.y),
                normal: Vec3::Y,
                uv,
            });
        }
        for i in (0..SIZE * SIZE).map(|i| i + i / SIZE) {
            let below = i + SIZE + 1;
            grid.indices
                .extend([i, below, i + 1, i + 1, below, below + 1]);
        }
        let versions = simplify(&grid);
        let last = versions.last().unwrap();
        assert!(last.indices.len() < grid.indices.len() / 10 && last.error < 1e-6);
        let area: f32 = last
            .indices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|i| grid.vertices[t[i] as usize].position);
                (b - a).cross(c - a).y / 2.0
            })
            .sum();
        assert!((area - 1.0).abs() < 1e-5, "{area}");
    }

    #[test]
    fn small_and_broken_meshes_are_left_alone() {
        assert!(simplify(&MeshData::cube(1.0)).is_empty());
        assert!(simplify(&MeshData::default()).is_empty());
        let mut broken = MeshData::sphere(1.0);
        broken.vertices[7].position.x = f32::NAN;
        assert!(simplify(&broken).is_empty());
    }
}
