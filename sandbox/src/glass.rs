//! Panes of glass that break into pieces.

use std::collections::{HashMap, VecDeque};

use l2_engine::{
    BoxError, Engine, MeshRenderer, Transform,
    audio::{Place, Playback, Sound},
    ecs::{Component, Entity},
    hierarchy::world_transform,
    math::{Mat3, Quat, Vec2, Vec3, Vec4},
    multiplayer::{Mirrored, NetId},
    physics::{Collider, Geometry, RigidBody, Shape, Velocity},
    render::{MaterialHandle, MeshData, MeshHandle, ParticleBurst, ParticleLook, Vertex},
    scene::{LoadContext, Local, SaveContext, SceneComponent, SceneId},
    senses::Noise,
};
use serde::{Deserialize, Serialize};

use crate::{
    bullets::Surface,
    online::{self, News},
    random::Random,
    systems::{ImpactSound, Lifetime},
};

/// When there are more, the oldest pieces disappear.
const MOST_SHARDS: usize = 150;
/// In square meters. Anything smaller is only a glittering particle.
const SMALLEST: f32 = 0.0006;
/// How far away it can be heard.
const NOISE_RANGE: f32 = 20.0;

/// Makes a cube with a size of 1, stretched to a thin sheet, break when something hits it.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Pane {
    /// The momentum it takes to break it, in kg·m/s.
    pub strength: f32,
}
impl Component for Pane {}

impl Default for Pane {
    fn default() -> Self {
        Self { strength: 5.0 }
    }
}

/// A piece that is still held by the frame.
#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Stuck;
impl Component for Stuck {}

/// A piece of a pane. Its mesh and collider are made from this.
#[derive(Clone)]
pub struct Shard {
    /// The corners around its center.
    outline: Vec<Vec2>,
    thickness: f32,
    material: MaterialHandle,
}
impl Component for Shard {}

/// How a [`Shard`] is written in scene files.
#[derive(Serialize, Deserialize)]
#[serde(rename = "Shard", deny_unknown_fields)]
pub struct ShardData {
    outline: Vec<Vec2>,
    thickness: f32,
    /// One of the scene's materials.
    material: String,
}

impl SceneComponent for Shard {
    type Data = ShardData;

    const MAKES: &'static [&'static str] = &["mesh", "collider"];

    fn load(data: ShardData, context: &mut LoadContext) -> Result<Self, BoxError> {
        if data.outline.len() < 3 {
            return Err("a piece needs at least three corners".into());
        }
        Ok(Self {
            outline: data.outline,
            thickness: data.thickness,
            material: context.material(&data.material)?,
        })
    }

    fn save(&self, context: &SaveContext) -> Option<ShardData> {
        Some(ShardData {
            outline: self.outline.clone(),
            thickness: self.thickness,
            material: context.material_name(self.material)?,
        })
    }
}

pub struct Glass {
    breaking: Sound,
    pub landing: Sound,
    /// From the oldest to the newest. Meshes are used again for new pieces.
    shards: VecDeque<(MeshHandle, Entity)>,
    unused: Vec<MeshHandle>,
    /// How fast things were before the latest step.
    velocities: HashMap<Entity, Vec3>,
    /// The panes of the host. When a guest gets to know that one has broken, it is gone
    /// already.
    panes: HashMap<NetId, (Transform, MaterialHandle)>,
    random: Random,
}

impl Glass {
    pub fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let mut sound = |name| engine.load_sound(engine.files.asset(format!("sounds/{name}.wav")));
        Ok(Self {
            breaking: sound("glass_break")?,
            landing: sound("hit_glass")?,
            shards: VecDeque::new(),
            unused: Vec::new(),
            velocities: HashMap::new(),
            panes: HashMap::new(),
            random: Random::new(77),
        })
    }

    /// Breaks what was hit in the latest step.
    pub fn update(&mut self, engine: &mut Engine, scene: SceneId) {
        /// How much of its speed something keeps that breaks a pane.
        const KEPT: f32 = 0.75;

        // Guests only take care of their own pieces.
        let is_guest = engine.multiplayer.is_guest();
        if is_guest {
            self.remember_panes(engine);
        }
        let mut hits = Vec::new();
        for collision in engine.physics.collisions() {
            let Some(impact) = collision.impact else {
                continue;
            };
            let [a, b] = collision.entities;
            for (entity, other) in [(a, b), (b, a)] {
                let world = &engine.world;
                let momentum = engine.physics.mass(other).unwrap_or(0.0) * impact.speed;
                let pane = world.get::<Pane>(entity).filter(|_| !is_guest);
                let pane = pane.map(|pane| pane.strength);
                let stuck = world.get::<Stuck>(entity).map(|_| 0.5);
                if pane.or(stuck).is_some_and(|strength| momentum > strength) {
                    hits.push((entity, other, impact.position));
                }
            }
        }
        for (entity, other, point) in hits {
            if engine.world.get::<Stuck>(entity).is_some() {
                self.loosen(engine, entity);
                continue;
            }
            let velocity = self.velocities.get(&other).copied().unwrap_or_default();
            // It already bounced off, as if the pane had been a wall.
            if self.shatter(engine, scene, entity, point, velocity * 0.6)
                && let Some(mut current) = engine.world.get_mut::<Velocity>(other)
                && velocity != Vec3::ZERO
            {
                current.linear = velocity * KEPT;
            }
        }

        self.velocities.clear();
        if engine.world.query::<&Pane>().iter().next().is_some() {
            let mut moving = engine.world.query::<(Entity, &Velocity)>();
            let moving = moving
                .iter()
                .map(|(entity, moving)| (entity, moving.linear));
            self.velocities.extend(moving);
        }
    }

    /// Breaks everything near an explosion.
    pub fn blast(&mut self, engine: &mut Engine, scene: SceneId, center: Vec3) {
        const RADIUS: f32 = 4.0;
        let mut panes = Vec::new();
        for (entity, _) in engine.world.query::<(Entity, &Pane)>().iter() {
            let Some(place) = world_transform(&engine.world, entity) else {
                continue;
            };
            let local = place.rotation.inverse() * (center - place.translation);
            let half = place.scale.abs() / 2.0;
            let point = place.translation + place.rotation * local.clamp(-half, half);
            if point.distance(center) < RADIUS {
                panes.push((entity, point));
            }
        }
        for (entity, point) in panes {
            let away = point - center;
            let speed = 7.0 * (1.0 - away.length() / RADIUS);
            self.shatter(
                engine,
                scene,
                entity,
                point,
                away.normalize_or(Vec3::Y) * speed,
            );
        }
    }

    /// Something hits an entity at a point, and the pieces near it are pushed with this
    /// velocity. Returns whether it was glass that breaks.
    pub fn shatter(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        entity: Entity,
        point: Vec3,
        push: Vec3,
    ) -> bool {
        let world = &mut engine.world;
        if world.get::<Stuck>(entity).is_some() {
            self.loosen(engine, entity);
            return true;
        }
        let place = world_transform(world, entity).filter(|_| world.get::<Pane>(entity).is_some());
        let look = world.get::<MeshRenderer>(entity).map(|mesh| mesh.material);
        let (Some(place), Some(material)) = (place, look) else {
            return false;
        };
        let _ = world.despawn(entity);
        let seed = self.random.between(0.0, 1e6) as u32;
        if let Some(pane) = engine.multiplayer.net_id(entity) {
            let news = News::Shatter {
                pane,
                point,
                push,
                seed,
            };
            online::tell(engine, &news);
        }
        self.break_up(engine, scene, &place, material, point, push, seed);
        true
    }

    /// Breaks a pane that has just broken for the host.
    pub fn shatter_known(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        pane: NetId,
        point: Vec3,
        push: Vec3,
        seed: u32,
    ) {
        if let Some((place, material)) = self.panes.remove(&pane) {
            self.break_up(engine, scene, &place, material, point, push, seed);
        }
    }

    fn remember_panes(&mut self, engine: &Engine) {
        let world = &engine.world;
        let mut query = world.query::<(Entity, &Mirrored, &Pane, &MeshRenderer)>();
        for (entity, Mirrored(id), _, mesh) in query.iter() {
            if let Some(place) = world_transform(world, entity) {
                self.panes.insert(*id, (place, mesh.material));
            }
        }
    }

    /// Lets the own pieces fall that a bullet of someone has hit.
    pub fn loosen_along(&mut self, engine: &mut Engine, from: Vec3, direction: Vec3, reach: f32) {
        for _ in 0..4 {
            let is_stuck = |entity| engine.world.get::<Stuck>(entity).is_some();
            let physics = &engine.physics;
            let Some(hit) = physics.raycast_where(from, direction, reach, is_stuck) else {
                return;
            };
            self.loosen(engine, hit.entity);
        }
    }

    /// Replaces a pane with its pieces.
    #[expect(clippy::too_many_arguments)]
    fn break_up(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        place: &Transform,
        material: MaterialHandle,
        point: Vec3,
        push: Vec3,
        seed: u32,
    ) {
        self.random = Random::new(u64::from(seed) + 1);
        let sheet = Sheet::new(place);
        let hit = sheet.flat(point);
        let pieces = crack(sheet.size, hit, &mut self.random);
        for piece in pieces {
            let center = centroid(&piece);
            let distance = center.distance(hit);
            let position = sheet.point(center);
            let pushed = push * (-distance / 0.35).exp() * self.random.between(0.5, 1.0);
            if area(&piece) < SMALLEST {
                engine.effects.particles(glitter(position, pushed, 2));
                continue;
            }
            let is_at_edge = piece.iter().any(|corner| {
                let to_edge = sheet.size / 2.0 - corner.abs();
                to_edge.min_element() < 1e-3
            });
            let holds = is_at_edge
                && distance > 0.3 * sheet.size.max_element()
                && self.random.between(0.0, 1.0) < 0.5;

            let form = Shard {
                outline: piece.iter().map(|corner| *corner - center).collect(),
                thickness: sheet.thickness,
                material,
            };
            let transform = Transform {
                translation: position,
                rotation: sheet.rotation,
                ..Default::default()
            };
            let sound = ImpactSound {
                sound: self.landing.clone(),
                volume: 0.35,
                speed: self.random.between(0.8, 1.3),
            };
            let shard = (transform, form.clone(), Surface::Glass, sound);
            let shard = engine.world.spawn(shard);
            engine.add_to_scene(shard, scene);
            if engine.multiplayer.is_online() {
                // Everyone has their own.
                let _ = engine.world.insert(shard, Local);
            }
            self.build(engine, shard, &form);
            if holds {
                let _ = engine.world.insert(shard, Stuck);
                continue;
            }
            let outward = sheet.rotation * (center - hit).normalize_or_zero().extend(0.0);
            let velocity = Velocity {
                linear: pushed + outward * 0.5 + self.vector() * 0.25,
                angular: self.vector() * (1.0 + 1.5 * pushed.length()),
            };
            let expires = Lifetime(self.random.between(25.0, 40.0));
            let _ = engine.world.insert(shard, (loose(), velocity, expires));
        }

        engine.effects.particles(glitter(point, push * 0.7, 40));
        let playback = Playback {
            volume: 0.9,
            speed: self.random.between(0.92, 1.08),
            place: Some(Place {
                radius: 2.0,
                ..Place::new(point)
            }),
            ..Default::default()
        };
        engine.audio.play_with(&self.breaking, playback);
        engine.noises.make(Noise {
            position: point,
            range: NOISE_RANGE,
            source: None,
        });
    }

    /// Lets a piece fall that was stuck.
    fn loosen(&mut self, engine: &mut Engine, shard: Entity) {
        let _ = engine.world.remove::<Stuck>(shard);
        if engine.world.get::<Mirrored>(shard).is_some() {
            // It is one from before, which the host moves.
            return;
        }
        let expires = Lifetime(self.random.between(25.0, 40.0));
        let velocity = Velocity {
            linear: self.vector() * 0.3,
            angular: self.vector() * 2.0,
        };
        let _ = engine.world.insert(shard, (loose(), velocity, expires));
    }

    /// Gives a piece its look and its shape.
    fn build(&mut self, engine: &mut Engine, shard: Entity, form: &Shard) {
        let mesh = prism(&form.outline, form.thickness);
        let corners = mesh.vertices.iter().map(|vertex| vertex.position).collect();
        let shape = Shape::ConvexHull(Geometry::new(corners, Vec::new()));
        let collider = Collider {
            density: 2500.0,
            friction: 0.4,
            bounciness: 0.1,
            see_through: true,
            ..Collider::new(shape)
        };
        let look = MeshRenderer {
            mesh: self.mesh(engine, &mesh),
            material: form.material,
        };
        self.shards.push_back((look.mesh, shard));
        let _ = engine.world.insert(shard, (look, collider));
    }

    /// Builds the pieces of a scene that was just loaded.
    pub fn restore(&mut self, engine: &mut Engine) {
        self.panes.clear();
        let mut found: Vec<(Entity, Shard)> = {
            let mut query = engine
                .world
                .query::<(Entity, &Shard, Option<&MeshRenderer>)>();
            let shards = query.iter().filter(|(.., mesh)| mesh.is_none());
            shards.map(|(e, shard, _)| (e, shard.clone())).collect()
        };
        found.sort_by_key(|(entity, _)| *entity);
        for (entity, form) in found {
            self.build(engine, entity, &form);
        }
    }

    /// Uploads a mesh, in place of one that is not needed anymore if possible.
    fn mesh(&mut self, engine: &mut Engine, mesh: &MeshData) -> MeshHandle {
        self.shards.retain(|(mesh, shard)| {
            let exists = engine.world.contains(*shard);
            if !exists {
                self.unused.push(*mesh);
            }
            exists
        });
        if self.shards.len() >= MOST_SHARDS
            && let Some((oldest, shard)) = self.shards.pop_front()
        {
            let _ = engine.world.despawn(shard);
            self.unused.push(oldest);
        }
        match self.unused.pop() {
            Some(handle) => {
                engine.renderer.replace_mesh(handle, mesh);
                handle
            }
            None => engine.renderer.add_mesh(mesh),
        }
    }

    /// In a random direction, and up to about 1 long.
    fn vector(&mut self) -> Vec3 {
        Vec3::from_array([0; 3].map(|_| self.random.between(-1.0, 1.0)))
    }
}

fn loose() -> RigidBody {
    RigidBody {
        angular_damping: 0.4,
        ..Default::default()
    }
}

fn glitter(position: Vec3, velocity: Vec3, count: u32) -> ParticleBurst {
    ParticleBurst {
        look: ParticleLook::Chunk,
        count,
        position,
        radius: 0.05,
        velocity,
        spread: 1.3,
        lifetime: 2.0,
        variation: 0.6,
        size: (0.0035, 0.0035),
        color: Vec4::new(0.75, 0.85, 0.82, 0.7),
        gravity: 1.0,
        drag: 0.4,
        bounce: Some(0.25),
        spin: 12.0,
        ..Default::default()
    }
}

/// Where a pane is, seen as something flat. Its normal is the Z axis.
struct Sheet {
    center: Vec3,
    rotation: Quat,
    size: Vec2,
    thickness: f32,
}

impl Sheet {
    fn new(place: &Transform) -> Self {
        let size = place.scale.abs();
        // The other two follow in this order, so that nothing is mirrored.
        let thin = size.min_position();
        let [a, b] = [(thin + 1) % 3, (thin + 2) % 3];
        let axes = [a, b, thin].map(|axis| Vec3::AXES[axis]);
        let turn = Quat::from_mat3(&Mat3::from_cols(axes[0], axes[1], axes[2]));
        Self {
            center: place.translation,
            rotation: place.rotation * turn,
            size: Vec2::new(size[a], size[b]),
            thickness: size[thin],
        }
    }

    /// The nearest point on the pane.
    fn flat(&self, point: Vec3) -> Vec2 {
        let local = self.rotation.inverse() * (point - self.center);
        local.truncate().clamp(-self.size / 2.0, self.size / 2.0)
    }

    fn point(&self, flat: Vec2) -> Vec3 {
        self.center + self.rotation * flat.extend(0.0)
    }
}

/// Divides a rectangle around the origin into convex pieces, which are smaller near the point
/// that was hit. Their corners are in counter-clockwise order.
fn crack(size: Vec2, hit: Vec2, random: &mut Random) -> Vec<Vec<Vec2>> {
    let half = size / 2.0;
    let mut centers = Vec::new();
    // Rings with more and more space between them.
    let mut radius = 0.035;
    while radius < size.length() {
        let count = 7;
        let start = random.between(0.0, std::f32::consts::TAU);
        for i in 0..count {
            let angle = (i as f32 + random.between(-0.3, 0.3)) / count as f32;
            let angle = start + angle * std::f32::consts::TAU;
            let distance = radius * random.between(0.8, 1.25);
            let center = hit + Vec2::from_angle(angle) * distance;
            if center.abs().cmplt(half).all() {
                centers.push(center);
            }
        }
        radius *= 1.75;
    }
    if centers.is_empty() {
        centers.push(Vec2::ZERO);
    }
    let whole = vec![
        -half,
        Vec2::new(half.x, -half.y),
        half,
        Vec2::new(-half.x, half.y),
    ];
    let pieces = centers.iter().map(|center| {
        // Everything that is closer to this center than to any other.
        let others = centers.iter().filter(|other| *other != center);
        others.fold(whole.clone(), |piece, other| {
            cut(&piece, (*center + *other) / 2.0, *other - *center)
        })
    });
    pieces.filter(|piece| piece.len() >= 3).collect()
}

/// Removes the part of a convex shape on the far side of a line.
fn cut(piece: &[Vec2], on_line: Vec2, away: Vec2) -> Vec<Vec2> {
    let side = |point: Vec2| (point - on_line).dot(away);
    let mut rest = Vec::with_capacity(piece.len() + 1);
    for (i, &corner) in piece.iter().enumerate() {
        let next = piece[(i + 1) % piece.len()];
        let (here, there) = (side(corner), side(next));
        if here <= 0.0 {
            rest.push(corner);
        }
        if here * there < 0.0 {
            rest.push(corner.lerp(next, here / (here - there)));
        }
    }
    rest
}

/// Triangles that meet in the first corner.
fn fan(piece: &[Vec2]) -> impl Iterator<Item = [Vec2; 3]> {
    piece[1..]
        .windows(2)
        .map(|pair| [piece[0], pair[0], pair[1]])
}

fn area(piece: &[Vec2]) -> f32 {
    let areas = fan(piece).map(|[a, b, c]| (b - a).perp_dot(c - a) / 2.0);
    areas.sum()
}

fn centroid(piece: &[Vec2]) -> Vec2 {
    let moments = fan(piece).map(|[a, b, c]| (a + b + c) / 3.0 * (b - a).perp_dot(c - a) / 2.0);
    moments.sum::<Vec2>() / area(piece).max(f32::MIN_POSITIVE)
}

/// Gives a flat piece a thickness along Z.
fn prism(outline: &[Vec2], thickness: f32) -> MeshData {
    let mut mesh = MeshData::default();
    let mut face = |corners: &[Vec3], normal: Vec3| {
        let first = mesh.vertices.len() as u32;
        mesh.vertices.extend(corners.iter().map(|position| Vertex {
            position: *position,
            normal,
            uv: position.truncate(),
        }));
        for i in 1..corners.len() as u32 - 1 {
            mesh.indices.extend([first, first + i, first + i + 1]);
        }
    };
    let up = thickness / 2.0;
    let front: Vec<_> = outline.iter().map(|corner| corner.extend(up)).collect();
    let back: Vec<_> = outline.iter().map(|corner| corner.extend(-up)).collect();
    face(&front, Vec3::Z);
    face(&back.iter().rev().copied().collect::<Vec<_>>(), Vec3::NEG_Z);
    for i in 0..outline.len() {
        let next = (i + 1) % outline.len();
        let along = outline[next] - outline[i];
        let normal = -along.perp().normalize_or_zero().extend(0.0);
        face(&[back[i], back[next], front[next], front[i]], normal);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_fill_the_whole_pane_and_are_smaller_where_it_was_hit() {
        let mut random = Random::new(5);
        for (size, hit) in [
            (Vec2::new(1.8, 0.95), Vec2::new(0.3, -0.2)),
            (Vec2::new(0.6, 2.0), Vec2::new(-0.3, 1.0)),
            (Vec2::splat(0.05), Vec2::ZERO),
        ] {
            let pieces = crack(size, hit, &mut random);
            let total: f32 = pieces.iter().map(|piece| area(piece)).sum();
            assert!((total / (size.x * size.y) - 1.0).abs() < 1e-3, "{total}");
            for piece in &pieces {
                assert!(area(piece) >= 0.0);
                let half = size / 2.0 + 1e-5;
                assert!(piece.iter().all(|corner| corner.abs().cmple(half).all()));
            }
            if size.x < 0.1 {
                continue;
            }
            assert!((10..70).contains(&pieces.len()), "{}", pieces.len());
            let mean = |near: bool| {
                let is_near = |piece: &&Vec<Vec2>| (centroid(piece).distance(hit) < 0.15) == near;
                let areas = pieces.iter().filter(is_near).map(|piece| area(piece));
                let count = pieces.iter().filter(is_near).count();
                areas.sum::<f32>() / count as f32
            };
            assert!(mean(true) < mean(false) / 5.0);
        }
    }

    #[test]
    fn faces_of_a_piece_point_outward() {
        let square = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y].map(|corner| corner - 0.5);
        let mesh = prism(&square, 0.1);
        assert_eq!(mesh.indices.len(), 3 * (2 + 2 + 4 * 2));
        for triangle in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[triangle[i] as usize]);
            let normal = (b.position - a.position).cross(c.position - a.position);
            assert!(normal.normalize().abs_diff_eq(a.normal, 1e-5));
            assert!(a.position.dot(a.normal) > 0.0);
        }
    }

    #[test]
    fn sheets_know_where_they_are_whichever_side_is_thin() {
        for scale in [
            Vec3::new(0.01, 0.95, 1.8),
            Vec3::new(1.8, 0.01, 0.95),
            Vec3::new(0.95, 1.8, 0.01),
        ] {
            let place = Transform {
                translation: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::from_rotation_y(0.4),
                scale,
            };
            let sheet = Sheet::new(&place);
            assert_eq!(sheet.thickness, 0.01);
            assert!((sheet.size.x * sheet.size.y - 1.8 * 0.95).abs() < 1e-5);
            let corner = place.matrix().transform_point3(Vec3::splat(0.5));
            let flat = sheet.flat(corner);
            assert!(sheet.point(flat).distance(corner) < 0.0051);
            assert!(flat.abs().abs_diff_eq(sheet.size / 2.0, 1e-5));
        }
    }
}
