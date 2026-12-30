use std::sync::{Arc, OnceLock};

use glam::{Quat, Vec3};
use l2_assets::ModelData;
use l2_render::{MeshData, SolidShape};
use rapier3d::{
    parry::{
        self,
        shape::{ConvexPolyhedron, SharedShape, TriMesh, TriMeshFlags, TypedShape},
    },
    prelude::{Pose, Rotation, Vector},
};

use super::{from_vector, vector};
use crate::shared::Shared;

/// The outline of a [`Collider`](super::Collider), in the entity's local space.
/// It is scaled along with the entity.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Uneven scaling uses the largest axis, because a sphere stays a sphere.
    Sphere { radius: f32 },
    /// A box with the given side lengths.
    Cuboid { size: Vec3 },
    /// An upright cylinder with round ends. The height includes the ends.
    Capsule { radius: f32, height: f32 },
    /// The smallest convex shape around the geometry, as if shrink-wrapped.
    /// Holes and dents are filled in.
    ConvexHull(Geometry),
    /// The exact triangles. They have no inside, so this cannot be used for
    /// dynamic bodies. Meant for level geometry.
    Mesh(Geometry),
    /// Everything below the local XZ plane, without end. Only for entities that
    /// never move.
    HalfSpace,
}

/// Triangles to collide with. Clones share the data, and compare equal only if
/// they do.
#[derive(Clone, Debug)]
pub struct Geometry(Shared<Data>);

#[derive(Debug)]
pub(super) struct Data {
    positions: Vec<Vec3>,
    indices: Vec<u32>,
    // Slow to compute, so entities share these.
    hull: OnceLock<Option<ConvexPolyhedron>>,
    mesh: OnceLock<Option<TriMesh>>,
}

impl PartialEq for Geometry {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_as(&other.0)
    }
}

impl Geometry {
    /// Every three indices form a triangle. Convex hulls use only the positions.
    pub fn new(positions: Vec<Vec3>, indices: Vec<u32>) -> Self {
        Self(Shared::new(Data {
            positions,
            indices,
            hull: OnceLock::new(),
            mesh: OnceLock::new(),
        }))
    }

    /// Changes the shape of this geometry and all its clones, and so of every
    /// collider that uses it.
    pub fn replace(&self, other: &Self) {
        self.0.set(other.0.get());
    }

    pub(super) fn data(&self) -> Arc<Data> {
        self.0.get()
    }

    /// All parts of a model, in the pose they have while nothing moves.
    pub fn from_model(model: &ModelData) -> Self {
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        for part in &model.parts {
            let mesh = &model.meshes[part.mesh];
            let first = positions.len() as u32;
            positions.extend(model.positions(part));
            indices.extend(mesh.indices.iter().map(|i| first + i));
        }
        Self::new(positions, indices)
    }
}

impl Data {
    fn hull(&self) -> Option<&ConvexPolyhedron> {
        let compute = || {
            let points: Vec<_> = self.positions.iter().copied().map(vector).collect();
            // The hull algorithm needs at least one tetrahedron.
            (points.len() >= 4)
                .then(|| ConvexPolyhedron::from_convex_hull(&points))
                .flatten()
        };
        self.hull.get_or_init(compute).as_ref()
    }

    fn mesh(&self) -> Option<&TriMesh> {
        let compute = || {
            let (triangles, rest) = self.indices.as_chunks::<3>();
            let count = self.positions.len();
            if !rest.is_empty() || self.indices.iter().any(|i| *i as usize >= count) {
                return None;
            }
            let positions = self.positions.iter().copied().map(vector).collect();
            // Without this, objects trip over the edges between flat triangles.
            // Two-sided, because imported models are not always closed.
            let flags = TriMeshFlags::FIX_INTERNAL_EDGES_TWO_SIDED;
            TriMesh::with_flags(positions, triangles.to_vec(), flags).ok()
        };
        self.mesh.get_or_init(compute).as_ref()
    }
}

impl From<&MeshData> for Geometry {
    fn from(mesh: &MeshData) -> Self {
        let positions = mesh.vertices.iter().map(|v| v.position).collect();
        Self::new(positions, mesh.indices.clone())
    }
}

impl Shape {
    pub(super) fn geometry(&self) -> Option<&Geometry> {
        match self {
            Self::ConvexHull(geometry) | Self::Mesh(geometry) => Some(geometry),
            Self::Sphere { .. } | Self::Cuboid { .. } | Self::Capsule { .. } | Self::HalfSpace => {
                None
            }
        }
    }

    /// Converts to rapier's representation, or explains why that is impossible.
    pub(super) fn build(&self, scale: Vec3, dynamic: bool) -> Result<SharedShape, &'static str> {
        let size = scale.abs();
        let positive = |lengths: &[f32]| {
            if lengths.iter().all(|l| l.is_finite() && *l > 0.0) {
                Ok(())
            } else {
                Err("its size must be more than zero in every direction")
            }
        };
        positive(&size.to_array())?;
        match self {
            Self::Sphere { radius } => {
                let radius = radius * size.max_element();
                positive(&[radius])?;
                Ok(SharedShape::ball(radius))
            }
            Self::Cuboid { size: sides } => {
                let half = *sides * size / 2.0;
                positive(&half.to_array())?;
                Ok(SharedShape::cuboid(half.x, half.y, half.z))
            }
            Self::Capsule { radius, height } => {
                let radius = radius * size.x.max(size.z);
                let height = height * size.y;
                positive(&[radius, height])?;
                Ok(SharedShape::capsule_y(
                    (height / 2.0 - radius).max(0.0),
                    radius,
                ))
            }
            Self::ConvexHull(geometry) => geometry
                .data()
                .hull()
                .and_then(|hull| hull.clone().scaled(vector(scale)))
                .map(SharedShape::new)
                .ok_or("its points do not enclose a volume"),
            Self::Mesh(_) if dynamic => {
                Err("a triangle mesh has no inside; use a convex hull for dynamic bodies")
            }
            Self::Mesh(geometry) => geometry
                .data()
                .mesh()
                .map(|mesh| SharedShape::new(mesh.clone().scaled(vector(scale))))
                .ok_or("its triangles are missing or invalid"),
            Self::HalfSpace if dynamic => Err("a half-space is endless and cannot move"),
            Self::HalfSpace => Ok(SharedShape::halfspace(vector(Vec3::Y))),
        }
    }
}

/// The shape that effects use instead of this one, and its pose relative to it.
pub(super) fn simplify(shape: &dyn parry::shape::Shape) -> Option<(SolidShape, Pose)> {
    let cuboid = |half: Vector| SolidShape::Cuboid {
        size: 2.0 * from_vector(half),
    };
    let same = |shape| Some((shape, Pose::IDENTITY));
    match shape.as_typed_shape() {
        TypedShape::Ball(ball) => same(SolidShape::Sphere {
            radius: ball.radius,
        }),
        TypedShape::Cuboid(shape) => same(cuboid(shape.half_extents)),
        TypedShape::RoundCuboid(shape) => {
            let edge = Vector::splat(shape.border_radius);
            same(cuboid(shape.inner_shape.half_extents + edge))
        }
        TypedShape::Capsule(capsule) => {
            let [a, b] = [capsule.segment.a, capsule.segment.b].map(from_vector);
            let shape = SolidShape::Capsule {
                radius: capsule.radius,
                length: a.distance(b),
            };
            let turn = Quat::from_rotation_arc(Vec3::Y, (b - a).try_normalize().unwrap_or(Vec3::Y));
            Some((shape, pose((a + b) / 2.0, turn)))
        }
        TypedShape::HalfSpace(plane) => {
            let turn = Quat::from_rotation_arc(Vec3::Y, from_vector(plane.normal));
            Some((SolidShape::HalfSpace, pose(Vec3::ZERO, turn)))
        }
        TypedShape::TriMesh(_) => None,
        _ => {
            let bounds = shape.compute_local_aabb();
            let center = from_vector(bounds.center());
            Some((cuboid(bounds.half_extents()), pose(center, Quat::IDENTITY)))
        }
    }
}

fn pose(center: Vec3, turn: Quat) -> Pose {
    Pose::from_parts(vector(center), Rotation::from_array(turn.to_array()))
}
