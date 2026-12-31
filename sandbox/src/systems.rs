//! The sandbox's components and the systems that act on them.

use l2_engine::{
    BoxError, Engine, Transform,
    animation::Animator,
    audio::{Place, Playback, Sound},
    character::CharacterController,
    ecs::{Commands, Component, Entity, World},
    hierarchy::{lineage, world_transform},
    math::{Quat, Vec2, Vec3},
    multiplayer::Mirrored,
    physics::RigidBody,
    ragdoll::{Ragdoll, RagdollState},
    scene::{LoadContext, Name, SaveContext, SceneComponent},
    senses::Noise,
};
use serde::{Deserialize, Serialize};

use crate::{
    bullets,
    enemies::Enemy,
    glass,
    health::Health,
    online::{self, News},
};

/// Makes these components available in scene files.
pub fn register(engine: &mut Engine) {
    engine.register_component::<Lamp>("lamp");
    engine.register_component::<ImpactSound>("impact_sound");
    engine.register_component::<Spin>("spin");
    engine.register_component::<Lifetime>("lifetime");
    engine.register_component::<Stroll>("stroll");
    engine.register_component::<Flight>("flight");
    engine.register_component::<Health>("health");
    engine.register_component::<Enemy>("enemy");
    engine.register_component::<bullets::Surface>("surface");
    engine.register_component::<bullets::Mark>("mark");
    engine.register_component::<bullets::Wound>("wound");
    engine.register_component::<glass::Pane>("pane");
    engine.register_component::<glass::Shard>("shard");
    engine.register_component::<glass::Stuck>("stuck");
}

/// A lamp that the debug panel controls. This is how it shines with the panel's usual
/// settings.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lamp {
    pub color: Vec3,
    /// In meters.
    pub radius: f32,
    /// The volume of its [`SoundSource`](l2_engine::SoundSource).
    pub hum: f32,
}
impl Component for Lamp {}

/// What the entity sounds like when something hits it or a part of it.
#[derive(Clone)]
pub struct ImpactSound {
    pub sound: Sound,
    pub volume: f32,
    pub speed: f32,
}
impl Component for ImpactSound {}

/// How an [`ImpactSound`] is written in scene files.
#[derive(Serialize, Deserialize)]
#[serde(rename = "ImpactSound", deny_unknown_fields)]
pub struct ImpactSoundData {
    /// A path.
    sound: String,
    #[serde(default = "one")]
    volume: f32,
    #[serde(default = "one")]
    speed: f32,
}

fn one() -> f32 {
    1.0
}

impl SceneComponent for ImpactSound {
    type Data = ImpactSoundData;

    fn load(data: ImpactSoundData, context: &mut LoadContext) -> Result<Self, BoxError> {
        Ok(Self {
            sound: context.sound(&data.sound)?,
            volume: data.volume,
            speed: data.speed,
        })
    }

    fn save(&self, context: &SaveContext) -> Option<ImpactSoundData> {
        Some(ImpactSoundData {
            sound: context.sound_path(&self.sound)?,
            volume: self.volume,
            speed: self.speed,
        })
    }
}

/// Rotation around each axis of the world, or of the parent, in radians per second.
#[derive(Clone, Serialize, Deserialize)]
pub struct Spin(pub Vec3);
impl Component for Spin {}

/// Seconds until the entity is despawned.
#[derive(Clone, Serialize, Deserialize)]
pub struct Lifetime(pub f32);
impl Component for Lifetime {}

/// A person who walks in circles, and waves at whoever comes close.
///
/// The model needs the animations `idle`, `walk`, `run` and `wave`, and faces +Z.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroll {
    pub center: Vec3,
    pub radius: f32,
    /// In m/s. The faster, the more it becomes a run.
    pub speed: f32,
    /// Whether there is a visitor who was waved at.
    #[serde(skip)]
    greeted: bool,
}
impl Component for Stroll {}

/// Flies in an ellipse, at the same speed everywhere. It starts at the place on it that is
/// closest to its transform.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flight {
    pub center: Vec3,
    /// Along X and Z.
    pub radius: Vec2,
    /// In m/s.
    pub speed: f32,
}
impl Component for Flight {}

/// The entity with this name in the scene file.
pub fn find(world: &World, name: &str) -> Option<Entity> {
    let mut entities = world.query::<(Entity, &Name)>();
    let mut entities = entities.iter();
    let (entity, _) = entities.find(|(_, known)| known.0 == name)?;
    Some(entity)
}

pub fn spin(world: &World, dt: f32) {
    for (transform, spin) in world.query::<(&mut Transform, &Spin)>().iter() {
        let turn = Quat::from_scaled_axis(spin.0 * dt);
        transform.rotation = (turn * transform.rotation).normalize();
    }
}

pub fn fly(world: &World, dt: f32) {
    for (transform, flight) in world.query::<(&mut Transform, &Flight)>().iter() {
        let Flight { center, radius, .. } = *flight;
        let from_center = (transform.translation - center) / Vec3::new(radius.x, 1.0, radius.y);
        let angle = from_center.z.atan2(from_center.x);
        // How far one radian takes it, here and in the middle of this step.
        let way = |angle: f32| Vec2::new(-radius.x * angle.sin(), radius.y * angle.cos());
        let turn = |way: Vec2| flight.speed * dt / way.length().max(0.01);
        let way = way(angle + turn(way(angle)) / 2.0);
        let (sin, cos) = (angle + turn(way)).sin_cos();
        transform.translation = center + Vec3::new(radius.x * cos, 0.0, radius.y * sin);
        // Tilts forward, and into the curve.
        let yaw = Quat::from_rotation_y((-way.x).atan2(-way.y));
        let curve = radius.x * radius.y / way.length().max(0.01).powi(3);
        let bank = (flight.speed * flight.speed * curve / 9.81).atan();
        transform.rotation =
            (yaw * Quat::from_rotation_z(-bank) * Quat::from_rotation_x(-0.3)).normalize();
    }
}

pub fn stroll(world: &World, visitors: &[Vec3], dt: f32) {
    /// Distances in meters at which a visitor is noticed and forgotten.
    const NEAR: f32 = 2.5;
    const FAR: f32 = 3.5;
    /// The animations, and the speeds in m/s that they were made for.
    const GAITS: [(&str, f32); 3] = [("idle", 0.0), ("walk", 1.1), ("run", 3.1)];
    /// How quickly they turn around.
    const TURN: f32 = 6.0;

    let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
    let mut query = world.query::<(
        &mut Transform,
        &mut Animator,
        &mut Stroll,
        Option<&Ragdoll>,
        Option<&mut CharacterController>,
    )>();
    for (transform, animator, stroll, ragdoll, mut character) in query.iter() {
        if let Some(character) = &mut character {
            character.movement = Vec3::ZERO;
        }
        if ragdoll.is_some_and(Ragdoll::in_control) {
            // Busy with something else.
            animator.play("idle", 0.2);
            continue;
        }
        let ways = visitors.iter().map(|v| flat(*v - transform.translation));
        let nearest = ways.min_by(|a, b| a.length().total_cmp(&b.length()));
        let to_visitor = nearest.unwrap_or(Vec3::X * 1000.0);
        let limit = if stroll.greeted { FAR } else { NEAR };
        let direction = if to_visitor.length() < limit {
            if !stroll.greeted {
                stroll.greeted = true;
                animator.play_once("wave", 0.3);
            } else if animator.finished() {
                animator.play("idle", 0.4);
            }
            to_visitor.normalize_or(Vec3::Z)
        } else {
            stroll.greeted = false;
            let outward = flat(transform.translation - stroll.center);
            let distance = outward.length();
            let outward = outward.normalize_or(Vec3::X);
            // Along the circle, and back to it if necessary.
            let direction = Vec3::Y.cross(outward) + outward * (stroll.radius - distance);
            let direction = direction.normalize_or(Vec3::Z);
            match character {
                // Does not walk through walls.
                Some(character) => character.movement = direction * stroll.speed,
                None => transform.translation += direction * stroll.speed * dt,
            }
            animator.blend(&GAITS, stroll.speed, 0.3);
            direction
        };
        let facing = Quat::from_rotation_y(direction.x.atan2(direction.z));
        let amount = 1.0 - (-TURN * dt).exp();
        transform.rotation = transform.rotation.slerp(facing, amount).normalize();
    }
}

/// Plays the sound of everyone's footsteps. The scene file says when a foot touches the
/// ground in each animation.
///
/// `player` hears their own steps in another way.
pub fn play_footsteps(engine: &mut Engine, sounds: &[Sound], player: Option<Entity>) {
    let mut query = engine.world.query::<(
        Entity,
        &Transform,
        &Animator,
        Option<&Ragdoll>,
        Option<&CharacterController>,
    )>();
    let mut found = Vec::new();
    for (entity, transform, animator, ragdoll, character) in query.iter() {
        let steps = animator.events().filter(|event| *event == "step").count();
        let is_busy = ragdoll.is_some_and(Ragdoll::in_control);
        if steps == 0 || is_busy || Some(entity) == player {
            continue;
        }
        let speed = character.map_or(1.0, |character| character.velocity().length());
        found.push((transform.translation, speed));
    }
    drop(query);
    for (place, speed) in found {
        play_footstep(engine, sounds, place, speed);
    }
}

pub fn play_footstep(engine: &mut Engine, sounds: &[Sound], place: Vec3, speed: f32) {
    // They only seem random.
    let variation = (place.element_sum() * 23.0).sin();
    let index = (place.element_product().abs() * 97.0) as usize % sounds.len();
    let playback = Playback {
        volume: (0.12 + 0.13 * speed).min(0.6),
        speed: 0.95 + 0.08 * variation,
        place: Some(Place::new(place + Vec3::Y * 0.05)),
        ..Default::default()
    };
    engine.audio.play_with(&sounds[index], playback);
}

/// Pushes everything near a point away from it.
pub fn blast(engine: &mut Engine, center: Vec3) {
    /// In meters.
    const RADIUS: f32 = 4.5;
    /// In m/s, for something right in the center.
    const SPEED: f32 = 7.0;
    /// In kg. Heavier things are moved less.
    const HEAVY: f32 = 100.0;

    let world = &engine.world;
    let mut bodies = world.query::<(Entity, &Transform, Option<&RigidBody>, Option<&Ragdoll>)>();
    let bodies = bodies
        .iter()
        .filter(|(.., body, ragdoll)| body.is_some() || ragdoll.is_some());
    for (entity, _, _, ragdoll) in bodies {
        if world.get::<Mirrored>(entity).is_some() {
            // Someone else decides about it.
            continue;
        }
        let Some(mut place) = world_transform(world, entity).map(|place| place.translation) else {
            continue;
        };
        if ragdoll.is_some_and(|ragdoll| ragdoll.state() != RagdollState::Down) {
            // The feet are not where most of a person is.
            place.y += 1.1;
        }
        let away = place - center;
        let closeness = 1.0 - away.length() / RADIUS;
        let Some(mass) = engine.physics.mass(entity).filter(|_| closeness > 0.0) else {
            continue;
        };
        let direction = (away + Vec3::Y * 0.4).normalize_or(Vec3::Y);
        let impulse = direction * closeness * SPEED * mass.min(HEAVY);
        if ragdoll.is_some() {
            // The legs fly ahead.
            let legs = place - Vec3::Y * 0.5;
            engine
                .physics
                .apply_impulse_at(entity, impulse * 0.35, legs);
            engine.physics.apply_impulse(entity, impulse * 0.65);
        } else {
            engine.physics.apply_impulse(entity, impulse);
        }
    }
}

pub fn expire(world: &mut World, dt: f32) {
    let mut commands = Commands::new();
    let mut query = world.query::<(Entity, &mut Lifetime, Option<&Mirrored>)>();
    // The host decides when its things disappear.
    let own = query.iter().filter(|(.., mirrored)| mirrored.is_none());
    for (entity, lifetime, _) in own {
        lifetime.0 -= dt;
        if lifetime.0 <= 0.0 {
            commands.despawn(entity);
        }
    }
    drop(query);
    commands.apply(world);
}

/// In m/s. Slower impacts are silent and faster ones than the second as loud as possible.
const SILENT: f32 = 0.5;
const LOUDEST: f32 = 9.0;

/// Plays the sounds of everything that was hit in the latest step.
pub fn play_impacts(engine: &mut Engine) {
    /// More at the same moment only add noise.
    const MOST: usize = 6;

    let impacts = engine.physics.collisions().iter().filter_map(|collision| {
        let impact = collision.impact?;
        (impact.speed > SILENT).then_some((collision.entities, impact))
    });
    let mut impacts: Vec<_> = impacts.collect();
    impacts.sort_by(|(_, a), (_, b)| b.speed.total_cmp(&a.speed));
    for (entities, impact) in impacts.into_iter().take(MOST) {
        for entity in entities {
            let Some(volume) = play_impact(engine, entity, impact.position, impact.speed) else {
                continue;
            };
            engine.noises.make(Noise {
                position: impact.position,
                range: (2.5 * volume * impact.speed).min(15.0),
                source: None,
            });
            if let Some(thing) = engine.multiplayer.net_id(entity) {
                let news = News::Impact {
                    thing,
                    position: impact.position,
                    speed: impact.speed,
                };
                online::tell(engine, &news);
            }
        }
    }
}

/// Something was hit at this speed. Returns the volume of its material, if it has a sound.
pub fn play_impact(engine: &mut Engine, entity: Entity, position: Vec3, speed: f32) -> Option<f32> {
    let mut whole = lineage(&engine.world, entity);
    let material = whole.find_map(|e| engine.world.get::<ImpactSound>(e))?;
    // A little different each time, depending on where it was hit.
    let variation = (position.element_sum() * 17.0).sin() * 0.08;
    let playback = Playback {
        volume: material.volume * (speed / LOUDEST).min(1.0),
        speed: material.speed * (1.0 + variation),
        place: Some(Place::new(position)),
        ..Default::default()
    };
    engine.audio.play_with(&material.sound, playback);
    Some(material.volume)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strollers_walk_in_circles_until_someone_is_near() {
        let world = &mut World::new();
        let stroll = Stroll {
            center: Vec3::X * 10.0,
            radius: 2.0,
            speed: 1.0,
            greeted: false,
        };
        let person = world.spawn((Transform::default(), Animator::default(), stroll));
        let place = |world: &World| world.get::<Transform>(person).unwrap().translation;
        let clip = |world: &World| world.get::<Animator>(person).unwrap().clip().to_owned();
        let far = Vec3::Z * 100.0;
        for _ in 0..1200 {
            super::stroll(world, &[far], 1.0 / 60.0);
        }
        let distance = place(world).distance(Vec3::X * 10.0);
        assert!((distance - 2.0).abs() < 0.05, "{distance}");
        assert_eq!(clip(world), "walk");

        let here = place(world);
        super::stroll(world, &[far, here + Vec3::ONE], 1.0 / 60.0);
        assert_eq!(place(world), here);
        assert_eq!(clip(world), "wave");
        super::stroll(world, &[far], 1.0 / 60.0);
        assert_eq!(clip(world), "walk");
    }

    #[test]
    fn entities_expire_on_time() {
        let mut world = World::new();
        let entity = world.spawn((Lifetime(1.0),));
        for _ in 0..3 {
            expire(&mut world, 0.3);
        }
        assert!(world.contains(entity));
        expire(&mut world, 0.3);
        assert!(!world.contains(entity));
    }

    #[test]
    fn flights_return_to_their_start_at_a_constant_speed() {
        let mut world = World::new();
        let flight = Flight {
            center: Vec3::new(1.0, 2.0, 3.0),
            radius: Vec2::new(30.0, 16.0),
            speed: 20.0,
        };
        let start = Transform::from_translation(Vec3::new(31.0, 0.0, 3.0));
        let drone = world.spawn((start, flight));
        let place = |world: &World| *world.get::<Transform>(drone).unwrap();
        fly(&world, 1.0 / 60.0);
        let first = place(&world).translation;
        let (mut last, mut length) = (first, 0.0);
        for i in 0.. {
            fly(&world, 1.0 / 60.0);
            let now = place(&world);
            let step = now.translation - last;
            assert!((step.length() * 60.0 - 20.0).abs() < 0.1, "{step}");
            // It looks where it flies.
            assert!((now.rotation * Vec3::NEG_Z).dot(step.normalize()) > 0.9);
            (last, length) = (now.translation, length + step.length());
            if i > 100 && last.distance(first) < 0.4 {
                break;
            }
            assert!(i < 1000, "it never returned");
        }
        // The circumference of the ellipse.
        assert!((length - 148.0).abs() < 3.0, "{length}");
    }
}
