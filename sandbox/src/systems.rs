//! The sandbox's components and the systems that act on them.

use l2_engine::{
    BoxError, Engine, Transform,
    audio::{Place, Playback, Sound},
    ecs::{Commands, Component, Entity, World},
    hierarchy::lineage,
    math::{Quat, Vec3},
    scene::{LoadContext, Name, SaveContext, SceneComponent},
};
use serde::{Deserialize, Serialize};

/// Makes these components available in scene files.
pub fn register(engine: &mut Engine) {
    engine.register_component::<Lamp>("lamp");
    engine.register_component::<ImpactSound>("impact_sound");
    engine.register_component::<Spin>("spin");
    engine.register_component::<Lifetime>("lifetime");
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

pub fn expire(world: &mut World, dt: f32) {
    let mut commands = Commands::new();
    for (entity, lifetime) in world.query::<(Entity, &mut Lifetime)>().iter() {
        lifetime.0 -= dt;
        if lifetime.0 <= 0.0 {
            commands.despawn(entity);
        }
    }
    commands.apply(world);
}

/// Plays the sounds of everything that was hit in the latest step.
pub fn play_impacts(engine: &mut Engine) {
    /// In m/s. Slower impacts are silent and faster ones as loud as possible.
    const SPEEDS: std::ops::Range<f32> = 0.5..9.0;
    /// More at the same moment only add noise.
    const MOST: usize = 6;

    let impacts = engine.physics.collisions().iter().filter_map(|collision| {
        let impact = collision.impact?;
        (impact.speed > SPEEDS.start).then_some((collision.entities, impact))
    });
    let mut impacts: Vec<_> = impacts.collect();
    impacts.sort_by(|(_, a), (_, b)| b.speed.total_cmp(&a.speed));
    for (entities, impact) in impacts.into_iter().take(MOST) {
        for entity in entities {
            let mut whole = lineage(&engine.world, entity);
            let Some(material) = whole.find_map(|e| engine.world.get::<ImpactSound>(e)) else {
                continue;
            };
            // A little different each time, depending on where it was hit.
            let variation = (impact.position.element_sum() * 17.0).sin() * 0.08;
            let playback = Playback {
                volume: material.volume * (impact.speed / SPEEDS.end).min(1.0),
                speed: material.speed * (1.0 + variation),
                place: Some(Place::new(impact.position)),
                ..Default::default()
            };
            engine.audio.play_with(&material.sound, playback);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
