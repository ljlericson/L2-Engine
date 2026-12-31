//! What bullets do to people and things.

use std::collections::VecDeque;

use l2_engine::{
    BoxError, Engine, Transform,
    audio::{Place, Playback, Sound},
    ecs::{Commands, Component, Entity, World},
    effects::{DecalRenderer, LiquidEmitter},
    hierarchy::{Parent, attach, attach_to_bone, lineage},
    math::{Quat, Vec3, Vec4},
    multiplayer::Mirrored,
    physics::RayHit,
    ragdoll::{BodyPart, Ragdoll},
    render::{
        ColorSpace, Decal, Liquid, LiquidBurst, ParticleBurst, ParticleLook, Sampling,
        TextureHandle,
    },
    scene::SceneId,
};
use serde::{Deserialize, Serialize};

use crate::{
    glass::Glass,
    health::Health,
    online::{self, News, tell_hurt},
    people::{Avatar, Guns},
    random::Random,
    systems::Lifetime,
};

/// In kg·m/s. A real bullet has about 3, and nobody would even notice the push. In films,
/// people fly through windows.
const PUSH_PERSON: f32 = 34.0;
const PUSH_THING: f32 = 9.0;
/// In m/s, for pieces of glass.
const PUSH_GLASS: f32 = 3.5;
/// After this many, the oldest marks disappear.
const MOST_MARKS: usize = 250;

/// What something is made of, which decides what a bullet does to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Surface {
    #[default]
    Stone,
    Wood,
    Metal,
    Glass,
}
impl Component for Surface {}

/// A hole in a person, which it is attached to. It bleeds for a while.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wound {
    /// Liters per second at first.
    flow: f32,
    /// How much of the strength is lost in every second.
    weakness: f32,
    /// Seconds.
    age: f32,
}
impl Component for Wound {}

/// What a bullet has left. This tells it from pictures that belong to the level.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Mark;
impl Component for Mark {}

struct Hole {
    texture: TextureHandle,
    sound: Sound,
}

pub struct Bullets {
    pub glass: Glass,
    pub guns: Guns,
    /// Whether players can hurt each other.
    pub friendly_fire: bool,
    /// For stone, wood and metal.
    holes: [Hole; 3],
    wound: Hole,
    marks: VecDeque<Entity>,
    /// For what is not decided by it.
    random: Random,
}

impl Bullets {
    pub fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let glass = Glass::new(engine)?;
        let guns = Guns::new(engine)?;
        let mut hole = |picture: &str, sound: &str| -> Result<Hole, BoxError> {
            let picture = engine.files.asset(format!("marks/{picture}.png"));
            let sampling = Sampling::default();
            Ok(Hole {
                texture: engine.load_texture(picture, ColorSpace::Srgb, sampling)?,
                sound: engine.load_sound(engine.files.asset(format!("sounds/{sound}.wav")))?,
            })
        };
        Ok(Self {
            glass,
            guns,
            friendly_fire: true,
            holes: [
                hole("hole_stone", "hit_stone")?,
                hole("hole_wood", "hit_wood")?,
                hole("hole_metal", "hit_metal")?,
            ],
            wound: hole("wound", "hit_flesh")?,
            marks: VecDeque::new(),
            random: Random::new(5),
        })
    }

    /// Finds the marks of a scene that was just loaded, and the pieces of glass.
    pub fn restore(&mut self, engine: &mut Engine) {
        let mut query = engine.world.query::<(Entity, &Mark)>();
        let mut marks: Vec<_> = query.iter().map(|(entity, _)| entity).collect();
        drop(query);
        marks.sort();
        self.marks = marks.into();
        self.glass.restore(engine);
    }

    /// Fires a bullet that goes through people and panes of glass, but not through `shooter`.
    /// `delay` is how many seconds ago the shooter has seen what they aim at.
    #[expect(clippy::too_many_arguments)]
    pub fn fire(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        shooter: Option<Entity>,
        origin: Vec3,
        direction: Vec3,
        delay: f32,
        random: &mut Random,
    ) {
        /// How close to a rope is close enough to cut it.
        const NEAR: f32 = 0.012;
        let reach = self.fly(engine, scene, shooter, origin, direction, delay, random);
        let news = News::Bullet {
            from: origin,
            direction,
            reach,
        };
        online::tell(engine, &news);
        if let Some(rope) = engine.physics.find_rope(origin, direction, reach, NEAR) {
            if let Some(id) = engine.multiplayer.net_id(rope.entity) {
                let news = News::Cut {
                    rope: id,
                    point: rope.point,
                };
                online::tell(engine, &news);
            }
            self.cut(engine, rope.entity, rope.point);
        }
    }

    pub fn cut(&mut self, engine: &mut Engine, rope: Entity, point: Vec3) {
        engine.physics.cut_rope(rope, point);
        if let Some(hole) = self.holes.get(Surface::Wood as usize) {
            play(engine, &hole.sound, 0.4, point, &mut self.random);
        }
    }

    /// Returns how far it got.
    #[expect(clippy::too_many_arguments)]
    fn fly(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        shooter: Option<Entity>,
        origin: Vec3,
        direction: Vec3,
        delay: f32,
        random: &mut Random,
    ) -> f32 {
        const REACH: f32 = 300.0;
        let mut passed: Vec<_> = shooter.into_iter().collect();
        let players: Vec<_> = {
            let mut players = engine.world.query::<(Entity, &Avatar)>();
            players.iter().map(|(player, _)| player).collect()
        };
        let by_player = shooter.is_some_and(|shooter| players.contains(&shooter));
        if by_player && !self.friendly_fire {
            passed.extend(players);
        }
        let mut reach = 0.0;
        let mut powers = [1.0, 0.6, 0.35].into_iter().peekable();
        while let Some(&power) = powers.peek() {
            let physics = &engine.physics;
            let others = |entity| !passed.contains(&entity);
            let hit = physics.raycast_delayed(origin, direction, REACH, delay, others);
            let Some(hit) = hit else {
                return REACH;
            };
            reach = hit.distance;
            if self.hurt(engine, &hit, direction, power, by_player) {
                return reach;
            }
            let push = direction * PUSH_GLASS;
            if self
                .glass
                .shatter(engine, scene, hit.entity, hit.point, push)
            {
                // Glass hardly slows it down.
                passed.push(hit.entity);
                continue;
            }
            match hit.body_part {
                Some(part) => self.hit_person(engine, scene, &hit, part, direction, power, random),
                None => {
                    self.hit_thing(engine, scene, &hit, direction, power, random);
                    return reach;
                }
            }
            passed.push(hit.entity);
            powers.next();
        }
        reach
    }

    /// Returns whether it was someone with a [`Health`].
    fn hurt(
        &mut self,
        engine: &mut Engine,
        hit: &RayHit,
        direction: Vec3,
        power: f32,
        by_player: bool,
    ) -> bool {
        let Some(mut health) = engine.world.get_mut::<Health>(hit.entity) else {
            return false;
        };
        let damage = match hit.body_part {
            // There are more enemies than players, and they do not get tired.
            _ if !by_player => 0.1,
            Some(BodyPart::Head) => 0.6,
            Some(BodyPart::Chest | BodyPart::Spine | BodyPart::Pelvis) => 0.3,
            _ => 0.15,
        };
        health.hurt(damage * power, direction);
        let amount = health.amount();
        drop(health);
        tell_hurt(engine, hit.entity, amount, direction);
        self.spill(engine, hit.point, hit.normal, None, direction, power);
        true
    }

    /// Blood that everyone sees.
    fn spill(
        &mut self,
        engine: &mut Engine,
        point: Vec3,
        normal: Vec3,
        exit: Option<Vec3>,
        direction: Vec3,
        power: f32,
    ) {
        let news = News::Blood {
            point,
            normal,
            exit,
            direction,
            power,
        };
        online::tell(engine, &news);
        self.show_blood(engine, point, normal, exit, direction, power);
    }

    pub fn show_blood(
        &mut self,
        engine: &mut Engine,
        point: Vec3,
        normal: Vec3,
        exit: Option<Vec3>,
        direction: Vec3,
        power: f32,
    ) {
        play(engine, &self.wound.sound, 0.95, point, &mut self.random);
        let blood = |amount, position, velocity, spread| LiquidBurst {
            liquid: Liquid::blood(),
            amount,
            position,
            radius: 0.012,
            velocity,
            spread,
        };
        let entry = point + normal * 0.02;
        let back = (normal - direction).normalize_or(normal);
        let effects = &mut engine.effects;
        effects.liquid(blood(0.02 * power, entry, back * 1.3, 0.9));
        effects.particles(mist(entry, back * 0.8, 4));
        if let Some(exit) = exit {
            let position = exit + direction * 0.03;
            // A slow part that is large, and a fast one that reaches the wall.
            effects.liquid(blood(0.05 * power, position, direction * 2.6, 1.0));
            effects.liquid(blood(0.045 * power, position, direction * 6.5, 1.5));
            effects.particles(mist(position, direction * 2.5, 9));
        }
    }

    fn hit_person(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        hit: &RayHit,
        part: BodyPart,
        direction: Vec3,
        power: f32,
        random: &mut Random,
    ) {
        let push = direction * PUSH_PERSON * power;
        engine.physics.apply_impulse_at(hit.entity, push, hit.point);
        let (damage, flow, weakness) = match part {
            BodyPart::Head => (1.0, 0.05, 0.1),
            BodyPart::Chest | BodyPart::Spine | BodyPart::Pelvis => (0.3, 0.035, 0.035),
            BodyPart::LeftThigh | BodyPart::RightThigh => (0.2, 0.035, 0.03),
            _ => (0.1, 0.016, 0.008),
        };
        if let Some(mut ragdoll) = engine.world.get_mut::<Ragdoll>(hit.entity) {
            ragdoll.strength = (ragdoll.strength - damage * power).max(0.0);
            if part == BodyPart::Head {
                ragdoll.knock_out(f32::INFINITY);
            }
        }

        let bone = engine.physics.bone(hit.entity, part).map(str::to_owned);
        // Where the bullet leaves the body again: what someone would hit first who shoots
        // from the other side.
        let behind = hit.point + direction * 0.7;
        let physics = &engine.physics;
        let exit = physics
            .raycast_where(behind, -direction, 0.69, |entity| entity == hit.entity)
            .filter(|exit| exit.distance > 0.0 && exit.distance < 0.66);

        let out = exit.map(|exit| exit.point);
        self.spill(engine, hit.point, hit.normal, out, direction, power);

        let holes = [
            Some((hit.point, hit.normal, 0.055, flow * 0.6)),
            exit.map(|exit| (exit.point, exit.normal, 0.085, flow)),
        ];
        for (point, normal, size, flow) in holes.into_iter().flatten() {
            let mark = self.mark(
                engine,
                scene,
                self.wound.texture,
                point,
                normal,
                size,
                0.3,
                random,
            );
            let wound = Wound {
                flow: flow * power,
                weakness: weakness * power / 2.0,
                age: 0.0,
            };
            let bleeding = LiquidEmitter {
                liquid: Liquid::blood(),
                flow: 0.0,
                radius: 0.006,
                velocity: Vec3::Y * 0.25,
                spread: 0.06,
                enabled: true,
            };
            let _ = engine.world.insert(mark, (wound, bleeding));
            let attached = match &bone {
                Some(bone) => attach_to_bone(&mut engine.world, mark, hit.entity, bone),
                None => attach(&mut engine.world, mark, hit.entity),
            };
            if attached.is_err() {
                let _ = engine.world.despawn(mark);
            }
        }
    }

    fn hit_thing(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        hit: &RayHit,
        direction: Vec3,
        power: f32,
        random: &mut Random,
    ) {
        let push = direction * PUSH_THING * power;
        engine.physics.apply_impulse_at(hit.entity, push, hit.point);
        let surface = surface(&engine.world, hit.entity);
        let news = News::Hole {
            surface,
            point: hit.point,
            normal: hit.normal,
            direction,
        };
        online::tell(engine, &news);
        self.show_hole(engine, surface, hit.point, hit.normal, direction);
        let Some(hole) = self.holes.get(surface as usize) else {
            return;
        };

        let (size, roughness) = match surface {
            Surface::Stone => (0.075, 0.95),
            Surface::Wood => (0.05, 0.9),
            Surface::Metal | Surface::Glass => (0.034, 0.45),
        };
        let texture = hole.texture;
        let mark = self.mark(
            engine, scene, texture, hit.point, hit.normal, size, roughness, random,
        );
        let _ = engine.world.insert(mark, Lifetime(180.0));
        if attach(&mut engine.world, mark, hit.entity).is_err() {
            let _ = engine.world.despawn(mark);
        }
    }

    /// The sound of a hit, and what flies away. The mark itself is a part of the scene.
    pub fn show_hole(
        &mut self,
        engine: &mut Engine,
        surface: Surface,
        point: Vec3,
        normal: Vec3,
        direction: Vec3,
    ) {
        let hole = self.holes.get(surface as usize);
        let sound = hole.map_or(&self.glass.landing, |hole| &hole.sound);
        play(engine, sound, 0.55, point, &mut self.random);

        let position = point + normal * 0.01;
        let bounced = direction - 2.0 * direction.dot(normal) * normal;
        let away = (normal + 0.6 * bounced).normalize_or(normal);
        let sparks = ParticleBurst {
            look: ParticleLook::Spark,
            count: 5,
            position,
            velocity: away * 3.5,
            spread: 3.0,
            lifetime: 0.22,
            variation: 0.7,
            size: (0.0022, 0.001),
            glow: Vec3::new(70.0, 32.0, 9.0),
            gravity: 1.0,
            drag: 1.0,
            bounce: Some(0.35),
            ..Default::default()
        };
        let dust = ParticleBurst {
            count: 7,
            position,
            radius: 0.015,
            velocity: normal * 0.9,
            spread: 0.45,
            lifetime: 1.1,
            variation: 0.4,
            size: (0.02, 0.2),
            color: Vec4::new(0.42, 0.38, 0.32, 0.4),
            gravity: 0.03,
            drag: 3.5,
            turbulence: 0.5,
            ..Default::default()
        };
        let chunks = ParticleBurst {
            look: ParticleLook::Chunk,
            count: 12,
            position,
            velocity: away * 2.2,
            spread: 1.5,
            lifetime: 2.5,
            variation: 0.6,
            size: (0.005, 0.005),
            color: Vec4::new(0.30, 0.27, 0.23, 1.0),
            gravity: 1.0,
            drag: 0.4,
            bounce: Some(0.3),
            spin: 12.0,
            ..Default::default()
        };
        let effects = &mut engine.effects;
        match surface {
            Surface::Stone => {
                effects.particles(sparks);
                effects.particles(dust);
                effects.particles(chunks);
            }
            Surface::Wood => {
                effects.particles(ParticleBurst {
                    count: 4,
                    color: Vec4::new(0.45, 0.33, 0.2, 0.3),
                    ..dust
                });
                effects.particles(ParticleBurst {
                    count: 18,
                    size: (0.006, 0.006),
                    color: Vec4::new(0.42, 0.25, 0.11, 1.0),
                    ..chunks
                });
            }
            Surface::Metal => {
                effects.particles(ParticleBurst {
                    count: 32,
                    velocity: away * 5.0,
                    lifetime: 0.45,
                    ..sparks
                });
                effects.particles(ParticleBurst {
                    count: 2,
                    color: Vec4::new(0.5, 0.5, 0.5, 0.15),
                    ..dust
                });
            }
            Surface::Glass => effects.particles(ParticleBurst {
                count: 24,
                size: (0.0035, 0.0035),
                color: Vec4::new(0.75, 0.85, 0.82, 0.7),
                ..chunks
            }),
        }
    }

    /// Puts a picture on a surface.
    #[expect(clippy::too_many_arguments)]
    fn mark(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        texture: TextureHandle,
        point: Vec3,
        normal: Vec3,
        size: f32,
        roughness: f32,
        random: &mut Random,
    ) -> Entity {
        let size = size * random.between(0.85, 1.2);
        let turn = Quat::from_rotation_y(random.between(0.0, std::f32::consts::TAU));
        let place = Transform {
            translation: point,
            rotation: Quat::from_rotation_arc(Vec3::Y, normal) * turn,
            // Bodies are not exactly where their simple shapes are.
            scale: Vec3::new(size, size.max(0.08), size),
        };
        let decal = Decal {
            texture: Some(texture),
            roughness,
            ..Default::default()
        };
        let mark = engine.world.spawn((place, DecalRenderer(decal), Mark));
        engine.add_to_scene(mark, scene);
        self.marks.push_back(mark);
        if self.marks.len() > MOST_MARKS
            && let Some(oldest) = self.marks.pop_front()
        {
            let _ = engine.world.despawn(oldest);
        }
        mark
    }
}

/// The entity can be a part of something.
fn surface(world: &World, entity: Entity) -> Surface {
    let mut whole = lineage(world, entity);
    let surface = whole.find_map(|entity| Some(*world.get::<Surface>(entity)?));
    surface.unwrap_or_default()
}

/// Blood that floats in the air for a moment.
fn mist(position: Vec3, velocity: Vec3, count: u32) -> ParticleBurst {
    ParticleBurst {
        count,
        position,
        radius: 0.02,
        velocity,
        spread: 0.7,
        lifetime: 0.45,
        variation: 0.4,
        size: (0.02, 0.13),
        color: Vec4::new(0.30, 0.012, 0.01, 0.42),
        gravity: 0.15,
        drag: 5.0,
        turbulence: 0.4,
        ..Default::default()
    }
}

fn play(engine: &mut Engine, sound: &Sound, volume: f32, position: Vec3, random: &mut Random) {
    let playback = Playback {
        volume,
        speed: random.between(0.92, 1.08),
        place: Some(Place {
            radius: 1.5,
            ..Place::new(position)
        }),
        ..Default::default()
    };
    engine.audio.play_with(sound, playback);
}

/// Lets wounds bleed with every heartbeat, and people become weaker from that.
pub fn bleed(world: &World, dt: f32) {
    /// Seconds after which a third of the flow is left.
    const DRIES: f32 = 9.0;
    let mut wounds = world.query::<(&mut Wound, &mut LiquidEmitter, &Parent)>();
    for (wound, emitter, person) in wounds.iter() {
        wound.age += dt;
        let left = (-wound.age / DRIES).exp();
        let beat = (wound.age * 1.7).fract();
        let pulse = 0.25 + 2.2 * (-beat * 6.0).exp();
        emitter.flow = match left > 0.04 {
            true => wound.flow * left * pulse,
            false => 0.0,
        };
        emitter.velocity = Vec3::Y * (0.12 + 0.5 * pulse * left);
        if world.get::<Mirrored>(person.0).is_some() {
            // Someone else decides how weak they are.
            continue;
        }
        if let Some(mut person) = world.get_mut::<Ragdoll>(person.0) {
            person.strength = (person.strength - wound.weakness * left * dt).max(0.0);
            if person.strength < 0.2 && person.is_conscious() {
                person.knock_out(f32::INFINITY);
            }
        }
    }
}

/// Makes everyone healthy again.
pub fn heal(world: &mut World, strength: f32) {
    for (person, avatar) in world.query::<(&mut Ragdoll, Option<&Avatar>)>().iter() {
        // Players have their health instead.
        if avatar.is_none() {
            person.strength = strength;
            person.wake_up();
        }
    }
    let mut commands = Commands::new();
    for (entity, _) in world.query::<(Entity, &Wound)>().iter() {
        commands.despawn(entity);
    }
    commands.apply(world);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wounds_stop_bleeding_and_people_can_be_healed() {
        let mut world = World::new();
        let person = world.spawn(Ragdoll::default());
        let wound = Wound {
            flow: 0.03,
            weakness: 0.2,
            age: 0.0,
        };
        let wound = world.spawn((wound, LiquidEmitter::default(), Parent(person)));
        let mut lost = 0.0;
        for _ in 0..3600 {
            bleed(&world, 1.0 / 60.0);
            lost += world.get::<LiquidEmitter>(wound).unwrap().flow / 60.0;
        }
        assert!(lost > 0.05 && lost < 0.4, "{lost} liters");
        assert_eq!(world.get::<LiquidEmitter>(wound).unwrap().flow, 0.0);
        assert!(!world.get::<Ragdoll>(person).unwrap().is_conscious());

        heal(&mut world, 1.0);
        assert!(!world.contains(wound));
        let person = world.get::<Ragdoll>(person).unwrap();
        assert!(person.is_conscious() && person.strength == 1.0);
    }
}
