//! People who guard a place and shoot at the player.
//!
//! Each of them only knows what they have seen and heard themselves, or what others have
//! called out to them. They notice someone gradually, look for the origin of noises, and
//! fight from behind cover. If they lose sight of the player, they search, and go back to
//! what they did before if that does not help.

use std::{f32::consts::TAU, mem, ops::ControlFlow};

use l2_engine::{
    BoxError, Engine, Transform,
    animation::{Animator, bone_transform},
    audio::{Place, Playback, Sound},
    character::CharacterController,
    ecs::{Component, Entity, World},
    hierarchy::{Parent, attach_to_bone, children, detach, world_transform},
    math::{Quat, Vec3, Vec3Swizzles},
    navigation::{Navigation, Navigator, NavigatorState},
    physics::{Collider, Physics, RigidBody, Shape, Velocity},
    ragdoll::Ragdoll,
    scene::{Name, SceneId},
    senses::{Noise, Vision},
};
use serde::{Deserialize, Serialize};

use crate::{
    ASSETS,
    bullets::Bullets,
    pistol::{MAGAZINE, SHOT_RANGE, muzzle_effects},
    random::Random,
};

// In m/s. These are the speeds that the animations were made for.
const STROLL: f32 = 1.1;
const RUN: f32 = 3.1;
const AIMED_WALK: f32 = 1.375;
const SIDESTEP: f32 = 1.1;

/// What they see while nothing happens, and when they know that someone is there.
const CALM_VISION: Vision = Vision {
    range: 20.0,
    angle: 130.0,
};
const ALERT_VISION: Vision = Vision {
    range: 40.0,
    angle: 200.0,
};
/// Nobody survives with less strength than this.
const DEADLY: f32 = 0.2;
/// How far away others hear a warning, in meters.
const CALL_RANGE: f32 = 18.0;
/// Seconds without seeing the player after which they start to search.
const FORGET: f32 = 7.0;
/// No cover helps against someone who is closer than this, in meters.
const TOO_CLOSE: f32 = 3.0;
/// How long a reload takes, as in the animation.
const RELOAD: f32 = 1.8;
/// Seconds from its start at which the magazine is out, and the next one in.
const MAGAZINE_OUT: f32 = 0.28;
const MAGAZINE_IN: f32 = 1.2;
/// Where the barrel ends, relative to the pistol.
const MUZZLE: Vec3 = Vec3::new(0.0, 0.0, -0.19);

/// Someone who attacks the player.
///
/// The entity needs a [`Ragdoll`], a [`CharacterController`], a [`Navigator`], and a child
/// with the name `pistol` in the hand. The model needs the animations `idle`, `walk`, `run`,
/// `aim`, `aim_walk`, `aim_strafe`, `crouch`, `reload` and `crouch_reload`, and faces +Z.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Enemy {
    /// Where they walk while nothing happens, again and again. If there is nothing, they
    /// stay where they are.
    pub patrol: Vec<Vec3>,
    #[serde(skip)]
    mind: Mind,
}
impl Component for Enemy {}

/// Whom they attack.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub feet: Vec3,
    pub eyes: Vec3,
    pub velocity: Vec3,
    pub crouched: bool,
}

#[derive(Clone, Debug)]
struct Mind {
    mood: Mood,
    /// Where they were at first, and in which direction they looked.
    home: Option<(Vec3, Vec3)>,
    /// An index into the patrol.
    waypoint: usize,
    /// Seconds until they go on, or get tired of something.
    pause: f32,
    /// How sure they are that they see someone, from 0 to 1.
    awareness: f32,
    /// Whether they see the target right now.
    sees: bool,
    /// Where they believe the target to be.
    sighting: Option<Sighting>,
    rounds: u32,
    /// Seconds since a reload began.
    reload: Option<f32>,
    /// Seconds until the next shot.
    cooldown: f32,
    /// Shots until they take a break.
    burst: u32,
    /// Seconds for which they have aimed without a break.
    focus: f32,
    /// How much the arms were kicked upward, in radians.
    recoil: f32,
    /// How far they aim up, in radians.
    pitch: f32,
    /// How far the head is turned to the left, in radians.
    look: f32,
    /// Seconds for which a friend has been in the line of fire.
    blocked: f32,
    /// In the last step, to notice wounds.
    strength: f32,
    /// The pistol, and its place in the hand.
    gun: Option<(Entity, Transform)>,
}

impl Default for Mind {
    fn default() -> Self {
        Self {
            mood: Mood::Calm,
            home: None,
            waypoint: 0,
            pause: 0.0,
            awareness: 0.0,
            sees: false,
            sighting: None,
            rounds: MAGAZINE,
            reload: None,
            cooldown: 0.0,
            burst: 0,
            focus: 0.0,
            recoil: 0.0,
            pitch: 0.0,
            look: 0.0,
            blocked: 0.0,
            strength: 1.0,
            gun: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Sighting {
    feet: Vec3,
    eyes: Vec3,
    /// Seconds.
    age: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mood {
    Calm,
    /// They look for someone, or for the origin of a noise.
    Searching {
        place: Vec3,
        /// How many more places they will look at after this one.
        more: u32,
    },
    Fighting(Plan),
    /// Dead, or at least not able to do anything.
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Plan {
    /// Shoot from right here until the pause is over.
    Stand,
    /// On the way to a hiding place, for some seconds.
    TakeCover(Cover, f32),
    /// Behind it, until the pause is over.
    Hide(Cover, u32),
    /// Shoot from there. The number is how often they have done so.
    Peek(Cover, u32),
    /// Go to where the target was last.
    Chase,
}

/// A place to hide from someone.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cover {
    place: Vec3,
    /// Where to shoot from. If this is missing, it is enough to stand up.
    corner: Option<Vec3>,
}

/// What an enemy wants to do in this step.
#[derive(Clone, Copy, Debug)]
struct Wish {
    /// A place, and how fast to go there.
    go: Option<(Vec3, f32)>,
    /// Where to look. Without it, that is where they go.
    face: Option<Vec3>,
    stance: Stance,
    shoot: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stance {
    Relaxed,
    Aiming,
    Crouched,
}

impl Wish {
    const NOTHING: Self = Self {
        go: None,
        face: None,
        stance: Stance::Relaxed,
        shoot: false,
    };
}

/// What there is to know about an enemy's body.
#[derive(Clone, Copy)]
struct Body {
    entity: Entity,
    place: Vec3,
    rotation: Quat,
    eyes: Vec3,
    velocity: Vec3,
}

impl Body {
    fn of(world: &World, entity: Entity) -> Option<Self> {
        let place = *world.get::<Transform>(entity)?;
        let head = bone_transform(world, entity, "head")?;
        Some(Self {
            entity,
            place: place.translation,
            rotation: place.rotation,
            // The bone is at the lower end of the head.
            eyes: head.translation + Vec3::Y * 0.1,
            velocity: world.get::<CharacterController>(entity)?.velocity(),
        })
    }

    fn forward(&self) -> Vec3 {
        self.rotation * Vec3::Z
    }
}

/// All enemies together.
pub struct Enemies {
    random: Random,
    shot: Sound,
    magazine_out: Sound,
    magazine_in: Sound,
    /// Only one of them may look for cover in each step, because that takes a while.
    searched: bool,
}

/// What surrounds an enemy who thinks.
struct Situation<'a> {
    physics: &'a Physics,
    navigation: &'a Navigation,
    target: Option<Target>,
    body: Body,
    navigator: &'a Navigator,
    /// Where the others are, or are going to be.
    taken: &'a [(Entity, Vec3)],
    dt: f32,
}

impl Situation<'_> {
    /// How it went with the way to a place.
    fn way(&self, place: Vec3) -> NavigatorState {
        match self.navigator.destination() {
            Some(known) if known.distance(place) < 0.1 => self.navigator.state(),
            _ => NavigatorState::Searching,
        }
    }
}

impl Enemies {
    pub fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let mut sound = |name: &str| engine.load_sound(format!("{ASSETS}/sounds/{name}.wav"));
        Ok(Self {
            random: Random::new(7),
            shot: sound("shot")?,
            magazine_out: sound("mag_out")?,
            magazine_in: sound("mag_in")?,
            searched: false,
        })
    }

    /// Runs in every fixed update. Without a target, they calm down after a while.
    pub fn update(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        target: Option<Target>,
        bullets: &mut Bullets,
    ) {
        let mut everyone: Vec<_> = {
            let mut query = engine.world.query::<(Entity, &Enemy)>();
            query.iter().map(|(entity, _)| entity).collect()
        };
        // So that the same game gives the same result on every run.
        everyone.sort();
        self.searched = false;
        let mut calls = Vec::new();
        for entity in &everyone {
            // Its mind is not in the world for as long as it thinks.
            let mind = engine.world.get_mut::<Enemy>(*entity);
            let Some(mut mind) = mind.map(|mut enemy| mem::take(&mut enemy.mind)) else {
                continue;
            };
            let was_fighting = matches!(mind.mood, Mood::Fighting(_));
            self.step(engine, scene, *entity, &mut mind, target, bullets);
            if !was_fighting && matches!(mind.mood, Mood::Fighting(_)) && mind.sees {
                calls.extend(mind.sighting.map(|sighting| (*entity, sighting)));
            }
            if let Some(mut enemy) = engine.world.get_mut::<Enemy>(*entity) {
                enemy.mind = mind;
            }
        }
        for (caller, sighting) in calls {
            self.call(&engine.world, caller, sighting);
        }
    }

    /// Tells the others about the target.
    fn call(&mut self, world: &World, caller: Entity, sighting: Sighting) {
        let Some(from) = world.get::<Transform>(caller).map(|t| t.translation) else {
            return;
        };
        let mut query = world.query::<(Entity, &mut Enemy, &Transform)>();
        for (entity, enemy, place) in query.iter() {
            let mind = &mut enemy.mind;
            let hears = place.translation.distance(from) < CALL_RANGE;
            if entity != caller && hears && !matches!(mind.mood, Mood::Fighting(_) | Mood::Down) {
                mind.sighting = Some(sighting);
                mind.start_fight(&mut self.random);
            }
        }
    }

    fn step(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        entity: Entity,
        mind: &mut Mind,
        target: Option<Target>,
        bullets: &mut Bullets,
    ) {
        let dt = engine.time.fixed_delta();
        let ragdoll = engine.world.get_mut::<Ragdoll>(entity);
        let Some((conscious, busy, strength)) = ragdoll.map(|mut ragdoll| {
            if ragdoll.strength < DEADLY && ragdoll.is_conscious() {
                // Files only contain the strength, so this also keeps the dead from coming
                // back to life when a saved scene is loaded.
                ragdoll.knock_out(f32::INFINITY);
            }
            (
                ragdoll.is_conscious(),
                ragdoll.in_control(),
                ragdoll.strength,
            )
        }) else {
            return;
        };
        let was_hurt = strength < mind.strength - 0.05;
        mind.strength = strength;
        mind.find_gun(&engine.world, entity);
        if !conscious {
            if mind.mood != Mood::Down {
                *mind = Mind {
                    mood: Mood::Down,
                    home: mind.home,
                    gun: mind.gun,
                    ..Default::default()
                };
                stand_still(&engine.world, entity);
                mind.drop_gun(&mut engine.world);
            }
            return;
        }
        if mind.mood == Mood::Down {
            mind.take_gun(&mut engine.world, entity);
            mind.mood = Mood::Calm;
        }
        let Some(body) = Body::of(&engine.world, entity) else {
            return;
        };
        mind.home.get_or_insert((body.place, body.forward()));

        mind.sense(engine, &body, target, dt);
        if was_hurt && let Some(target) = target {
            // They notice where that came from.
            mind.sighting = Some(Sighting {
                feet: target.feet,
                eyes: target.eyes,
                age: 0.0,
            });
            if !matches!(mind.mood, Mood::Fighting(_)) {
                mind.start_fight(&mut self.random);
            }
        }
        if busy {
            // Trying to stay on their feet, or to get up again.
            mind.reload = None;
            mind.focus = 0.0;
            mind.cooldown = mind.cooldown.max(0.5);
            if let Mood::Fighting(plan) = &mut mind.mood {
                *plan = Plan::Stand;
                mind.pause = 0.3;
            }
            if let Some(mut animator) = engine.world.get_mut::<Animator>(entity) {
                animator.speed = 1.0;
                animator.play("idle", 0.2);
                animator.turn_bone("chest", Quat::IDENTITY);
                animator.turn_bone("head", Quat::IDENTITY);
            }
            return;
        }

        let wish = {
            let taken = taken(&engine.world, entity);
            let patrol = engine.world.get::<Enemy>(entity);
            let patrol = patrol.map_or_else(Vec::new, |enemy| enemy.patrol.clone());
            let Some(navigator) = engine.world.get::<Navigator>(entity) else {
                return;
            };
            let situation = Situation {
                physics: &engine.physics,
                navigation: &engine.navigation,
                target,
                body,
                navigator: &navigator,
                taken: &taken,
                dt,
            };
            self.think(mind, &situation, &patrol)
        };
        self.reload(engine, scene, mind, &body, dt);
        mind.act(&engine.world, &body, &wish, dt);
        mind.cooldown -= dt;
        mind.recoil *= (-9.0 * dt).exp();
        let aims = wish.shoot && mind.sees && mind.reload.is_none();
        mind.focus = if aims { mind.focus + dt } else { 0.0 };
        if aims
            && mind.cooldown <= 0.0
            && mind.rounds > 0
            && let Some(target) = target
        {
            self.fire(engine, scene, mind, &body, &target, bullets);
        }
    }

    /// Decides what to do.
    fn think(&mut self, mind: &mut Mind, situation: &Situation, patrol: &[Vec3]) -> Wish {
        mind.pause -= situation.dt;
        match mind.mood {
            Mood::Calm => mind.patrol(situation, patrol, &mut self.random),
            Mood::Searching { place, more } => self.search(mind, situation, place, more),
            Mood::Fighting(plan) => self.fight(mind, situation, plan),
            Mood::Down => Wish::NOTHING,
        }
    }

    fn search(&mut self, mind: &mut Mind, situation: &Situation, place: Vec3, more: u32) -> Wish {
        let far = situation.body.place.distance(place) > 9.0;
        let speed = if far { RUN } else { AIMED_WALK };
        match situation.way(place) {
            NavigatorState::Arrived | NavigatorState::Blocked => {
                // Looks around first.
                if mind.pause > 0.0 {
                    mind.look = 0.9 * (mind.pause * 2.2).sin();
                } else if more == 0 {
                    mind.mood = Mood::Calm;
                    mind.sighting = None;
                    mind.pause = 0.0;
                } else {
                    let next = self.random_place(situation, 9.0).unwrap_or(place);
                    mind.mood = Mood::Searching {
                        place: next,
                        more: more - 1,
                    };
                }
                Wish {
                    stance: Stance::Aiming,
                    ..Wish::NOTHING
                }
            }
            _ => {
                mind.pause = 2.8;
                mind.look = 0.0;
                Wish {
                    go: Some((place, speed)),
                    stance: if far { Stance::Relaxed } else { Stance::Aiming },
                    ..Wish::NOTHING
                }
            }
        }
    }

    /// Some place that can be reached.
    fn random_place(&mut self, situation: &Situation, distance: f32) -> Option<Vec3> {
        let mut found = None;
        let mut count = 0.0;
        let from = situation.body.place;
        situation.navigation.explore(from, distance, |place, way| {
            if way > 3.0 {
                count += 1.0;
                // In the end, each of them has had the same chance.
                if self.random.between(0.0, count) < 1.0 {
                    found = Some(place);
                }
            }
            ControlFlow::Continue(())
        });
        found
    }

    fn fight(&mut self, mind: &mut Mind, situation: &Situation, plan: Plan) -> Wish {
        let Some(sighting) = mind.sighting else {
            mind.mood = Mood::Calm;
            return Wish::NOTHING;
        };
        if sighting.age > FORGET || situation.target.is_none() {
            mind.mood = Mood::Searching {
                place: sighting.feet,
                more: 2,
            };
            return Wish::NOTHING;
        }
        let stand = Wish {
            face: Some(sighting.eyes),
            stance: Stance::Aiming,
            shoot: true,
            ..Wish::NOTHING
        };
        let hidden = |place: Vec3| {
            // The chest of someone who crouches.
            !situation
                .physics
                .is_clear(sighting.eyes, place + Vec3::Y * 0.65)
        };
        let is_over = mind.pause <= 0.0;
        match plan {
            Plan::Stand => {
                if is_over && mind.reload.is_none() {
                    mind.mood = Mood::Fighting(self.next_plan(mind, situation, sighting, None));
                }
                stand
            }
            Plan::TakeCover(cover, age) => {
                mind.mood = Mood::Fighting(Plan::TakeCover(cover, age + situation.dt));
                let way = situation.way(cover.place);
                if way == NavigatorState::Arrived {
                    mind.pause = self.random.between(0.7, 1.8);
                    mind.mood = Mood::Fighting(Plan::Hide(cover, 0));
                } else if way == NavigatorState::Blocked || age > 7.0 {
                    mind.pause = 1.5;
                    mind.mood = Mood::Fighting(Plan::Stand);
                }
                let left = situation.body.place.distance(cover.place);
                if left > 2.0 {
                    return Wish {
                        go: Some((cover.place, RUN)),
                        ..Wish::NOTHING
                    };
                }
                Wish {
                    go: Some((cover.place, AIMED_WALK)),
                    ..stand
                }
            }
            Plan::Hide(cover, count) => {
                let distance = sighting.feet.distance(situation.body.place);
                if !hidden(situation.body.place) || distance < TOO_CLOSE {
                    // The target has found a way around it, or is about to.
                    mind.pause = self.random.between(0.6, 1.2);
                    mind.mood = Mood::Fighting(Plan::Stand);
                } else if mind.rounds <= MAGAZINE / 3 {
                    mind.reload.get_or_insert(0.0);
                } else if is_over && mind.reload.is_none() {
                    if count >= 3 || sighting.age > 4.0 {
                        let next = self.next_plan(mind, situation, sighting, Some(cover));
                        mind.mood = Mood::Fighting(next);
                    } else {
                        mind.pause = self.random.between(1.8, 3.0);
                        mind.burst = self.random.between(2.0, 5.0) as u32;
                        mind.mood = Mood::Fighting(Plan::Peek(cover, count + 1));
                    }
                }
                Wish {
                    face: Some(sighting.eyes),
                    stance: Stance::Crouched,
                    ..Wish::NOTHING
                }
            }
            Plan::Peek(cover, count) => {
                if is_over || mind.burst == 0 || mind.rounds == 0 {
                    mind.pause = self.random.between(0.9, 2.2);
                    let next = match cover.corner {
                        Some(_) => Plan::TakeCover(cover, 0.0),
                        None => Plan::Hide(cover, count),
                    };
                    mind.mood = Mood::Fighting(next);
                }
                Wish {
                    go: cover.corner.map(|corner| (corner, AIMED_WALK)),
                    ..stand
                }
            }
            Plan::Chase => {
                if mind.sees {
                    mind.pause = self.random.between(1.0, 2.0);
                    mind.mood = Mood::Fighting(Plan::Stand);
                }
                match situation.way(sighting.feet) {
                    NavigatorState::Arrived | NavigatorState::Blocked => {
                        mind.pause = 1.5;
                        mind.mood = Mood::Searching {
                            place: sighting.feet,
                            more: 2,
                        };
                        stand
                    }
                    _ => Wish {
                        go: Some((sighting.feet, AIMED_WALK)),
                        ..stand
                    },
                }
            }
        }
    }

    /// What to do after having shot for a while.
    fn next_plan(
        &mut self,
        mind: &mut Mind,
        situation: &Situation,
        sighting: Sighting,
        leave: Option<Cover>,
    ) -> Plan {
        if sighting.age > 2.5 {
            return Plan::Chase;
        }
        if self.searched {
            // Someone else is thinking.
            return Plan::Stand;
        }
        self.searched = true;
        let taken: Vec<_> = situation.taken.iter().map(|(_, place)| *place).collect();
        let cover = find_cover(
            situation.physics,
            situation.navigation,
            situation.body.place,
            sighting.eyes,
            &taken,
            leave.map(|cover| cover.place),
        );
        if let Some(cover) = cover {
            return Plan::TakeCover(cover, 0.0);
        }
        if mind.rounds == 0 {
            mind.reload.get_or_insert(0.0);
        }
        mind.pause = self.random.between(1.5, 3.0);
        match leave {
            Some(cover) => Plan::Hide(cover, 0),
            None => Plan::Stand,
        }
    }

    /// Continues to reload.
    fn reload(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        mind: &mut Mind,
        body: &Body,
        dt: f32,
    ) {
        let Some(before) = mind.reload else {
            return;
        };
        let now = before + dt;
        mind.reload = (now < RELOAD).then_some(now);
        let happens = |moment: f32| before < moment && moment <= now;
        if happens(MAGAZINE_OUT) {
            self.play(engine, &self.magazine_out.clone(), 0.6, body.eyes);
            mind.rounds = 0;
            let gun = mind
                .gun
                .and_then(|(gun, _)| world_transform(&engine.world, gun));
            if let Some(gun) = gun {
                let down = gun.rotation * Vec3::new(0.0, -0.92, 0.39);
                let place = Transform {
                    translation: gun.translation + down * 0.2,
                    ..gun
                };
                let velocity = Velocity {
                    linear: down * 1.2,
                    angular: Vec3::new(2.0, 0.5, 1.0),
                };
                engine.spawn_prefab(scene, "empty magazine", (place, velocity));
            }
        }
        if happens(MAGAZINE_IN) {
            self.play(engine, &self.magazine_in.clone(), 0.6, body.eyes);
            mind.rounds = MAGAZINE;
        }
    }

    fn fire(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        mind: &mut Mind,
        body: &Body,
        target: &Target,
        bullets: &mut Bullets,
    ) {
        let gun = mind
            .gun
            .and_then(|(gun, _)| world_transform(&engine.world, gun));
        let Some(gun) = gun else {
            return;
        };
        let muzzle = (gun * Transform::from_translation(MUZZLE)).translation;
        let chest = target.feet.lerp(target.eyes, 0.75);
        // Whatever can be seen of the target.
        let aim = match engine.physics.is_clear(muzzle, chest) {
            true => chest,
            false => target.eyes,
        };
        let way = aim - muzzle;
        let barrel = gun.rotation * Vec3::NEG_Z;
        let ready = barrel.angle_between(way) < 0.16 && mind.focus > 0.25;
        if !ready || !engine.physics.is_clear(muzzle, aim) {
            return;
        }
        let friend = is_friend_in_the_way(&engine.world, body.entity, muzzle, aim);
        if friend {
            mind.blocked += engine.time.fixed_delta();
            if mind.blocked > 0.6 {
                mind.blocked = 0.0;
                mind.pause = 0.0;
            }
            return;
        }
        mind.blocked = 0.0;

        // In radians. They become more accurate the longer they aim. It is harder if the
        // target runs, or if they are hurt or walk themselves.
        let spread = 0.016
            + 0.05 * (-1.1 * mind.focus).exp()
            + 0.005 * target.velocity.length()
            + 0.012 * body.velocity.length()
            + 0.03 * (1.0 - mind.strength).max(0.0);
        let turn = self.random.between(0.0, TAU);
        let away = spread * self.random.between(0.0, 1.0).sqrt();
        let error = Vec3::new(away * turn.cos(), away * turn.sin(), -1.0);
        let forward = way.normalize();
        let direction = Quat::from_rotation_arc(Vec3::NEG_Z, forward) * error.normalize();
        bullets.fire(
            engine,
            Some(body.entity),
            muzzle,
            direction,
            &mut self.random,
        );

        mind.rounds -= 1;
        mind.recoil += 0.09;
        mind.burst = mind.burst.saturating_sub(1);
        mind.cooldown = self.random.between(0.24, 0.42);
        if mind.burst == 0 {
            mind.burst = self.random.between(2.0, 5.0) as u32;
            mind.cooldown += self.random.between(0.5, 1.0);
            if matches!(mind.mood, Mood::Fighting(Plan::Peek(..))) {
                // Back into cover.
                mind.pause = 0.15;
            }
        }
        if mind.rounds == 0 {
            mind.pause = 0.0;
        }
        self.play(engine, &self.shot.clone(), 1.0, muzzle);
        muzzle_effects(engine, muzzle, barrel);
        engine.noises.make(Noise {
            position: muzzle,
            range: SHOT_RANGE,
            source: Some(body.entity),
        });
        let side = gun.rotation * Vec3::X;
        let casing = Transform {
            translation: gun.translation + barrel * 0.1 + side * 0.03,
            ..gun
        };
        let velocity = Velocity {
            linear: side * self.random.between(1.4, 2.2) + Vec3::Y * 1.6 + body.velocity,
            angular: Vec3::new(3.0, self.random.between(12.0, 30.0), 4.0),
        };
        engine.spawn_prefab(scene, "casing", (casing, velocity));
    }

    fn play(&mut self, engine: &mut Engine, sound: &Sound, volume: f32, position: Vec3) {
        let playback = Playback {
            volume,
            speed: self.random.between(0.95, 1.05),
            place: Some(Place {
                radius: 3.0,
                ..Place::new(position)
            }),
            ..Default::default()
        };
        engine.audio.play_with(sound, playback);
    }
}

impl Mind {
    fn start_fight(&mut self, random: &mut Random) {
        self.mood = Mood::Fighting(Plan::Stand);
        self.awareness = 1.0;
        self.pause = random.between(0.8, 1.6);
        // Nobody reacts at once.
        self.cooldown = random.between(0.35, 0.8);
        self.burst = random.between(2.0, 4.0) as u32;
        self.look = 0.0;
    }

    /// Finds out what they see and hear.
    fn sense(&mut self, engine: &Engine, body: &Body, target: Option<Target>, dt: f32) {
        let is_fighting = matches!(self.mood, Mood::Fighting(_));
        let vision = match is_fighting {
            true => ALERT_VISION,
            false => CALM_VISION,
        };
        let forward = Quat::from_rotation_y(self.look) * body.forward();
        if let Some(sighting) = &mut self.sighting {
            sighting.age += dt;
        }
        self.sees = false;
        let Some(target) = target else {
            self.awareness = 0.0;
            return;
        };
        let physics = &engine.physics;
        let points = [target.eyes, target.feet.lerp(target.eyes, 0.6)];
        self.sees = points
            .iter()
            .any(|point| vision.sees(physics, body.eyes, forward, *point));
        if self.sees {
            let distance = target.eyes.distance(body.eyes);
            // Someone close is noticed at once, and someone far away after some seconds.
            let clarity = 1.0 - (distance / CALM_VISION.range).min(1.0);
            let rate = 0.35 + 6.0 * clarity * clarity;
            let rate = rate * if target.crouched { 0.5 } else { 1.0 };
            self.awareness = (self.awareness + rate * dt).min(1.0);
        } else {
            self.awareness = (self.awareness - 0.25 * dt).max(0.0);
        }
        if self.sees && (is_fighting || self.awareness >= 1.0) {
            self.sighting = Some(Sighting {
                feet: target.feet,
                eyes: target.eyes,
                age: 0.0,
            });
            if !is_fighting {
                self.mood = Mood::Fighting(Plan::Stand);
                self.pause = 1.2;
                self.cooldown = 0.45;
                self.burst = 3;
                self.look = 0.0;
            }
            return;
        }

        let is_friend = |entity: Entity| engine.world.get::<Enemy>(entity).is_some();
        let mut noises = engine.noises.heard(physics, body.eyes);
        let suspicious = noises.find(|noise| match noise.source {
            Some(source) if source == body.entity => false,
            // They know each other's noises, but a shot means that a friend needs help.
            Some(source) if is_friend(source) => !is_fighting && noise.range >= SHOT_RANGE,
            _ => true,
        });
        let place = suspicious.map(|noise| noise.position);
        let Some(place) = place.or((self.awareness > 0.5).then_some(target.feet)) else {
            return;
        };
        // The noise comes from above the ground.
        let ground = engine.navigation.nearest(place - Vec3::Y * 1.2, 2.5);
        let place = ground.unwrap_or(place);
        match &mut self.sighting {
            Some(sighting) if is_fighting => {
                if sighting.age > 1.0 {
                    *sighting = Sighting {
                        feet: place,
                        eyes: place + Vec3::Y * 1.6,
                        age: 1.0,
                    };
                }
            }
            _ => {
                let more = match self.mood {
                    Mood::Searching { more, .. } => more.max(1),
                    _ => 1,
                };
                self.mood = Mood::Searching { place, more };
            }
        }
    }

    /// What they do while nothing happens.
    fn patrol(&mut self, situation: &Situation, patrol: &[Vec3], random: &mut Random) -> Wish {
        let Some((home, direction)) = self.home else {
            return Wish::NOTHING;
        };
        let place = match patrol.is_empty() {
            true => home,
            false => patrol[self.waypoint % patrol.len()],
        };
        if situation.body.place.distance(place) > 0.5 {
            if situation.way(place) == NavigatorState::Blocked {
                self.waypoint += 1;
            }
            self.look = 0.35 * (situation.body.place.element_sum() * 0.9).sin();
            self.pause = random.between(2.0, 5.0);
            return Wish {
                go: Some((place, STROLL)),
                ..Wish::NOTHING
            };
        }
        self.look = 0.8 * (self.pause * 1.1).sin();
        if self.pause <= 0.0 && patrol.len() > 1 {
            self.waypoint += 1;
        }
        Wish {
            face: patrol.is_empty().then_some(situation.body.eyes + direction),
            ..Wish::NOTHING
        }
    }

    /// Moves the body the way they want.
    fn act(&mut self, world: &World, body: &Body, wish: &Wish, dt: f32) {
        if let Some(mut navigator) = world.get_mut::<Navigator>(body.entity) {
            match wish.go {
                Some((place, speed)) => {
                    navigator.speed = speed * self.strength.clamp(0.5, 1.0);
                    navigator.go_to(place);
                }
                // The state still matters while they are there.
                None if navigator.is_walking() => navigator.stop(),
                None => {}
            }
        }

        let velocity = body.velocity.with_y(0.0);
        let speed = velocity.length();
        let to_target = wish.face.map(|point| point - body.eyes);
        let direction = match to_target {
            Some(direction) => direction,
            None if speed > 0.3 => velocity,
            None => body.forward(),
        };
        let facing = Quat::from_rotation_y(direction.x.atan2(direction.z));
        let smooth = |rate: f32| 1.0 - (-rate * dt).exp();
        if let Some(mut transform) = world.get_mut::<Transform>(body.entity) {
            let rotation = transform.rotation.slerp(facing, smooth(8.0));
            transform.rotation = rotation.normalize();
        }

        let Some(mut animator) = world.get_mut::<Animator>(body.entity) else {
            return;
        };
        let ahead = velocity.dot(body.forward());
        let left = velocity.dot(body.rotation * Vec3::X);
        let is_still = speed < 0.25;
        let (clip, rate) = match wish.stance {
            Stance::Crouched if self.reload.is_some() => ("crouch_reload", 1.0),
            Stance::Crouched => ("crouch", 1.0),
            _ if self.reload.is_some() && is_still => ("reload", 1.0),
            Stance::Relaxed if is_still => ("idle", 1.0),
            Stance::Relaxed if speed < 2.0 => ("walk", speed / STROLL),
            Stance::Relaxed => ("run", speed / RUN),
            Stance::Aiming if is_still => ("aim", 1.0),
            Stance::Aiming if speed > 2.2 => ("run", speed / RUN),
            Stance::Aiming if ahead.abs() >= left.abs() => ("aim_walk", ahead / AIMED_WALK),
            Stance::Aiming => ("aim_strafe", left / SIDESTEP),
        };
        animator.speed = rate;
        if clip.ends_with("reload") {
            if animator.clip() != clip {
                animator.play_once(clip, 0.15);
                animator.set_time(self.reload.unwrap_or(0.0));
            }
        } else {
            animator.play(clip, 0.22);
        }

        let aims = clip.starts_with("aim");
        let pitch = to_target.filter(|_| aims).map_or(0.0, |way| {
            // From the shoulders rather than from the eyes.
            (way.y - 0.15).atan2(way.xz().length()).clamp(-0.7, 0.7)
        });
        self.pitch += (pitch - self.pitch) * smooth(10.0);
        // Bending down is positive.
        animator.turn_bone("chest", Quat::from_rotation_x(-self.pitch - self.recoil));
        let look = if to_target.is_some() { 0.0 } else { self.look };
        animator.turn_bone("head", Quat::from_rotation_y(look));
    }

    fn find_gun(&mut self, world: &World, entity: Entity) {
        if self.gun.is_some_and(|(gun, _)| world.contains(gun)) {
            return;
        }
        let is_gun = |child: &Entity| {
            let name = world.get::<Name>(*child);
            name.is_some_and(|name| name.0 == "pistol")
        };
        let gun = children(world, entity).into_iter().find(is_gun);
        self.gun = gun.and_then(|gun| Some((gun, *world.get::<Transform>(gun)?)));
    }

    /// Lets go of the pistol, which falls down.
    fn drop_gun(&mut self, world: &mut World) {
        let Some((gun, _)) = self.gun else {
            return;
        };
        detach(world, gun);
        let collider = Collider {
            offset: Vec3::new(0.0, -0.035, -0.08),
            density: 1500.0,
            ..Collider::new(Shape::Cuboid {
                size: Vec3::new(0.03, 0.12, 0.2),
            })
        };
        let body = RigidBody {
            continuous: true,
            ..RigidBody::dynamic()
        };
        let _ = world.insert(gun, (collider, body));
    }

    /// Picks it up again.
    fn take_gun(&mut self, world: &mut World, entity: Entity) {
        let Some((gun, place)) = self.gun else {
            return;
        };
        if world.get::<Parent>(gun).is_some() {
            return;
        }
        world.remove::<Collider>(gun);
        world.remove::<RigidBody>(gun);
        world.remove::<Velocity>(gun);
        if attach_to_bone(world, gun, entity, "hand_r").is_ok() {
            let _ = world.insert(gun, place);
        }
    }
}

fn stand_still(world: &World, entity: Entity) {
    if let Some(mut navigator) = world.get_mut::<Navigator>(entity) {
        navigator.stop();
    }
    if let Some(mut animator) = world.get_mut::<Animator>(entity) {
        animator.speed = 1.0;
        animator.play("idle", 0.2);
        animator.turn_bone("chest", Quat::IDENTITY);
        animator.turn_bone("head", Quat::IDENTITY);
    }
}

/// Whether a bullet could hit another enemy instead, even if it does not go exactly where it
/// should.
fn is_friend_in_the_way(world: &World, shooter: Entity, muzzle: Vec3, aim: Vec3) -> bool {
    /// In meters.
    const MARGIN: f32 = 0.55;
    let way = aim - muzzle;
    let mut query = world.query::<(Entity, &Enemy, &Transform)>();
    query.iter().any(|(entity, enemy, place)| {
        let offset = place.translation - muzzle;
        let along = offset.dot(way) / way.length_squared();
        let gap = (offset - way * along).with_y(0.0).length();
        let is_ahead = along > 0.0 && along < 1.0;
        entity != shooter && enemy.mind.mood != Mood::Down && is_ahead && gap < MARGIN
    })
}

/// The places that others have or want. Two people behind the same crate would be in each
/// other's way.
fn taken(world: &World, entity: Entity) -> Vec<(Entity, Vec3)> {
    let mut query = world.query::<(Entity, &Enemy, &Transform, &Navigator)>();
    let others = query.iter().filter(|(other, enemy, ..)| {
        // The mind of the one who asks is not there anyway.
        *other != entity && enemy.mind.mood != Mood::Down
    });
    let places = others.map(|(other, _, place, navigator)| {
        let goal = navigator.destination().filter(|_| navigator.is_walking());
        (other, goal.unwrap_or(place.translation))
    });
    places.collect()
}

/// The best place nearby to hide from someone and still be able to shoot at them. `eyes` are
/// theirs.
fn find_cover(
    physics: &Physics,
    navigation: &Navigation,
    from: Vec3,
    eyes: Vec3,
    taken: &[Vec3],
    leave: Option<Vec3>,
) -> Option<Cover> {
    /// How far they would go, in meters.
    const FARTHEST: f32 = 14.0;
    /// The distance to the target that they like best.
    const GOOD_DISTANCE: f32 = 10.0;

    let cell = navigation.settings().cell_size;
    let mut best: Option<(f32, Cover)> = None;
    navigation.explore(from, FARTHEST, |place, way| {
        if best.is_some_and(|(cost, _)| cost <= way) {
            // Everything else is even farther away.
            return ControlFlow::Break(());
        }
        // Every third place in each direction is enough.
        let is_sample = |v: f32| ((v / cell).floor() as i32).rem_euclid(3) == 0;
        let distance = place.xz().distance(eyes.xz());
        let is_free = |other: &Vec3| other.distance(place) > 1.4;
        if !is_sample(place.x)
            || !is_sample(place.z)
            || distance < TOO_CLOSE + 1.0
            || !taken.iter().all(is_free)
            || !leave.iter().all(is_free)
        {
            return ControlFlow::Continue(());
        }
        let cost = way + 0.4 * (distance - GOOD_DISTANCE).abs();
        if best.is_some_and(|(known, _)| known <= cost) {
            return ControlFlow::Continue(());
        }
        let is_seen = |place: Vec3, height: f32| physics.is_clear(eyes, place + Vec3::Y * height);
        // The legs, chest and head of someone who crouches.
        if is_seen(place, 0.3) || is_seen(place, 0.7) || is_seen(place, 1.2) {
            return ControlFlow::Continue(());
        }
        if is_seen(place, 1.5) {
            let cover = Cover {
                place,
                corner: None,
            };
            best = Some((cost, cover));
            return ControlFlow::Continue(());
        }
        // Too high to look over, but maybe there is a way around.
        let away = (place - eyes).with_y(0.0).normalize_or(Vec3::X);
        let side = away.cross(Vec3::Y);
        for step in [0.8, -0.8, 1.2, -1.2] {
            let corner = navigation.nearest(place + side * step, 0.3);
            let corner = corner
                .filter(|corner| is_seen(*corner, 1.5) && navigation.can_walk(place, *corner));
            if corner.is_some() && best.is_none_or(|(known, _)| cost + 1.0 < known) {
                best = Some((cost + 1.0, Cover { place, corner }));
            }
        }
        ControlFlow::Continue(())
    });
    best.map(|(_, cover)| cover)
}

/// What an enemy thinks, for the debug window.
pub struct Thought {
    pub place: Vec3,
    pub text: String,
    /// The way ahead.
    pub path: Vec<Vec3>,
    /// Where they believe the target to be.
    pub sighting: Option<Vec3>,
}

pub fn thoughts(world: &World) -> Vec<Thought> {
    let mut query = world.query::<(&Enemy, &Transform, &Navigator)>();
    let thoughts = query.iter().map(|(enemy, place, navigator)| {
        let mind = &enemy.mind;
        let text = match mind.mood {
            Mood::Calm if mind.awareness > 0.0 => {
                format!("notices something ({:.0} %)", mind.awareness * 100.0)
            }
            Mood::Calm => "calm".into(),
            Mood::Searching { .. } => "searches".into(),
            _ if mind.reload.is_some() => "reloads".into(),
            Mood::Fighting(Plan::Stand) => "attacks".into(),
            Mood::Fighting(Plan::TakeCover(..)) => "takes cover".into(),
            Mood::Fighting(Plan::Hide(..)) => "hides".into(),
            Mood::Fighting(Plan::Peek(..)) => "attacks from cover".into(),
            Mood::Fighting(Plan::Chase) => "follows".into(),
            Mood::Down => String::new(),
        };
        Thought {
            place: place.translation,
            text,
            path: navigator.path().to_vec(),
            sighting: mind.sighting.map(|sighting| sighting.feet),
        }
    });
    thoughts.collect()
}

/// Whether anyone is fighting.
pub fn is_fight(world: &World) -> bool {
    let mut query = world.query::<&Enemy>();
    query
        .iter()
        .any(|enemy| matches!(enemy.mind.mood, Mood::Fighting(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A floor, and boxes that stand on it: their centers and sizes.
    fn world(boxes: &[(Vec3, Vec3)]) -> (World, Physics, Navigation) {
        let mut world = World::new();
        world.spawn((Transform::default(), Collider::new(Shape::HalfSpace)));
        for (center, size) in boxes {
            let place = Transform::from_translation(center.with_y(size.y / 2.0));
            world.spawn((place, Collider::cuboid(*size)));
        }
        let (mut physics, mut navigation) = (Physics::new(), Navigation::default());
        navigation.prepare(Vec3::ZERO, 16.0);
        for _ in 0..4 {
            navigation.step(&world, &physics, 1.0 / 60.0);
            physics.step(&mut world, 1.0 / 60.0);
        }
        (world, physics, navigation)
    }

    const EYES: Vec3 = Vec3::new(0.0, 1.68, -10.0);

    #[test]
    fn low_walls_are_cover_to_shoot_over() {
        let low = (Vec3::new(3.0, 0.0, 1.0), Vec3::new(3.0, 1.25, 0.3));
        let (_, physics, navigation) = world(&[low]);
        let cover = find_cover(&physics, &navigation, Vec3::ZERO, EYES, &[], None);
        let cover = cover.unwrap();
        assert_eq!(cover.corner, None);
        assert!(cover.place.z > 1.4 && cover.place.z < 3.0, "{cover:?}");
        assert!(!physics.is_clear(EYES, cover.place + Vec3::Y * 1.15));
        assert!(physics.is_clear(EYES, cover.place + Vec3::Y * 1.5));

        // Someone else is there, or there is nothing at all.
        let taken = [cover.place, cover.place + Vec3::X * 1.3];
        let other = find_cover(&physics, &navigation, Vec3::ZERO, EYES, &taken, None);
        assert!(other.is_none_or(|other| taken.iter().all(|t| t.distance(other.place) > 1.4)));
        let (_, physics, navigation) = world(&[]);
        let cover = find_cover(&physics, &navigation, Vec3::ZERO, EYES, &[], None);
        assert_eq!(cover, None);
    }

    #[test]
    fn high_walls_are_cover_to_shoot_around() {
        let high = (Vec3::new(2.0, 0.0, 1.0), Vec3::new(2.0, 3.0, 0.3));
        let (_, physics, navigation) = world(&[high]);
        let cover = find_cover(&physics, &navigation, Vec3::ZERO, EYES, &[], None);
        let Cover { place, corner } = cover.unwrap();
        let corner = corner.unwrap();
        assert!(!physics.is_clear(EYES, place + Vec3::Y * 1.5));
        assert!(physics.is_clear(EYES, corner + Vec3::Y * 1.5));
        assert!(corner.distance(place) < 1.6);
    }

    #[test]
    fn nobody_shoots_through_friends() {
        let mut world = World::new();
        let place = |x, z| Transform::from_translation(Vec3::new(x, 0.0, z));
        let shooter = world.spawn((place(0.0, 0.0), Enemy::default()));
        let friend = world.spawn((place(0.3, 5.0), Enemy::default()));
        let (muzzle, aim) = (Vec3::new(0.0, 1.5, 0.5), Vec3::new(0.0, 1.4, 10.0));
        let blocked = |world: &World| is_friend_in_the_way(world, shooter, muzzle, aim);
        assert!(blocked(&world));
        world.get_mut::<Transform>(friend).unwrap().translation.x = 0.8;
        assert!(!blocked(&world));
        // Behind the target, and behind the shooter.
        for z in [11.0, -1.0] {
            world.get_mut::<Transform>(friend).unwrap().translation = Vec3::new(0.0, 0.0, z);
            assert!(!blocked(&world));
        }
    }
}
