//! What enemies and players have in common: a body with a pistol in its hand.

use l2_engine::{
    BoxError, Engine, Transform,
    animation::Animator,
    audio::{Place, Playback, Sound},
    character::CharacterController,
    ecs::{Component, Entity, World},
    hierarchy::{children, world_transform},
    math::{Quat, Vec3, Vec3Swizzles},
    physics::Velocity,
    scene::{Local, Name, SceneId},
};
use serde::{Deserialize, Serialize};

use crate::{
    online::{self, News},
    pistol::muzzle_effects,
    random::Random,
};

// In m/s. These are the speeds that the animations were made for.
pub const STROLL: f32 = 1.1;
pub const RUN: f32 = 3.1;
pub const AIMED_WALK: f32 = 1.375;
const SIDESTEP: f32 = 1.1;

/// What the body does at each speed: with the arms down, and while aiming, ahead or back
/// and to the left or right.
const RELAXED: [(&str, f32); 3] = [("idle", 0.0), ("walk", STROLL), ("run", RUN)];
const AIMING: [(&str, f32); 4] = [
    ("aim_walk", -AIMED_WALK),
    ("aim", 0.0),
    ("aim_walk", AIMED_WALK),
    ("run", RUN),
];
const AIMING_SIDEWAYS: [(&str, f32); 3] = [
    ("aim_strafe", -SIDESTEP),
    ("aim", 0.0),
    ("aim_strafe", SIDESTEP),
];

/// How long a reload takes, as in the animation.
pub const RELOAD: f32 = 1.8;
/// Seconds from its start at which the magazine is out, and the next one in.
const MAGAZINE_OUT: f32 = 0.28;
const MAGAZINE_IN: f32 = 1.2;
/// Where the barrel ends, relative to the pistol.
const MUZZLE: Vec3 = Vec3::new(0.0, 0.0, -0.19);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stance {
    Relaxed,
    Aiming,
    Crouched,
}

/// Lets a body move its legs and arms. The velocity is that of the body, in the world.
/// `reload` is for how many seconds it has done so.
pub fn animate(
    animator: &mut Animator,
    rotation: Quat,
    velocity: Vec3,
    stance: Stance,
    reload: Option<f32>,
) {
    let speed = velocity.xz().length();
    let ahead = velocity.dot(rotation * Vec3::Z);
    let left = velocity.dot(rotation * Vec3::X);
    match (stance, reload) {
        // Everything is different for someone on their knees.
        (Stance::Crouched, Some(time)) => {
            if animator.clip() != "crouch_reload" {
                animator.play_once("crouch_reload", 0.15);
                animator.set_time(time);
            }
        }
        (Stance::Crouched, None) => animator.play("crouch", 0.22),
        (Stance::Relaxed, _) => animator.blend(&RELAXED, speed, 0.22),
        (Stance::Aiming, _) if ahead.abs() >= left.abs() => {
            // Nobody runs backwards.
            animator.blend(&AIMING, ahead.max(-AIMED_WALK * 1.3), 0.22);
        }
        (Stance::Aiming, _) => animator.blend(&AIMING_SIDEWAYS, left, 0.22),
    }
    // Everyone else can walk meanwhile.
    match reload.filter(|_| stance != Stance::Crouched) {
        Some(time) => {
            if animator.clip_over("chest") != Some("reload") {
                animator.play_once_over("chest", "reload", 0.15);
                animator.set_time_over("chest", time);
            }
        }
        None => animator.stop_over("chest", 0.2),
    }
}

/// The pistol in someone's hand.
pub fn gun_of(world: &World, person: Entity) -> Option<Entity> {
    let is_gun = |child: &Entity| {
        let name = world.get::<Name>(*child);
        name.is_some_and(|name| name.0 == "pistol")
    };
    children(world, person).into_iter().find(is_gun)
}

/// Where the barrel of a pistol ends.
pub fn muzzle(gun: &Transform) -> Vec3 {
    (*gun * Transform::from_translation(MUZZLE)).translation
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum MagazineMoment {
    Out,
    In,
}

/// What is about to happen in this step of a reload, which began `before` seconds ago.
pub fn magazine_moment(before: f32, dt: f32) -> Option<MagazineMoment> {
    let happens = |moment: f32| before < moment && moment <= before + dt;
    if happens(MAGAZINE_OUT) {
        Some(MagazineMoment::Out)
    } else {
        happens(MAGAZINE_IN).then_some(MagazineMoment::In)
    }
}

/// What everyone near a pistol sees and hears.
pub struct Guns {
    shot: Sound,
    magazine_out: Sound,
    magazine_in: Sound,
    random: Random,
}

impl Guns {
    pub fn new(engine: &mut Engine) -> Result<Self, BoxError> {
        let mut sound =
            |name: &str| engine.load_sound(engine.files.asset(format!("sounds/{name}.wav")));
        Ok(Self {
            shot: sound("shot")?,
            magazine_out: sound("mag_out")?,
            magazine_in: sound("mag_in")?,
            random: Random::new(11),
        })
    }

    /// Fire, smoke, sound and an empty case, for a shot from the hand of someone.
    pub fn show_shot(&mut self, engine: &mut Engine, scene: SceneId, shooter: Entity) {
        let gun = gun_of(&engine.world, shooter);
        let Some(gun) = gun.and_then(|gun| world_transform(&engine.world, gun)) else {
            return;
        };
        let muzzle = muzzle(&gun);
        let barrel = gun.rotation * Vec3::NEG_Z;
        self.play(engine, &self.shot.clone(), 1.0, muzzle);
        muzzle_effects(engine, muzzle, barrel);

        let side = gun.rotation * Vec3::X;
        let casing = Transform {
            translation: gun.translation + barrel * 0.1 + side * 0.03,
            ..gun
        };
        let moves = engine.world.get::<CharacterController>(shooter);
        let moves = moves.map_or(Vec3::ZERO, |character| character.velocity());
        let velocity = Velocity {
            linear: side * self.random.between(1.4, 2.2) + Vec3::Y * 1.6 + moves,
            angular: Vec3::new(3.0, self.random.between(12.0, 30.0), 4.0),
        };
        spawn_litter(engine, scene, "casing", casing, velocity);
    }

    /// Someone is in the middle of a reload. `here` is whether this computer should show it as
    /// well, and not only those of others.
    pub fn show_magazine(
        &mut self,
        engine: &mut Engine,
        scene: SceneId,
        person: Entity,
        moment: MagazineMoment,
        here: bool,
    ) {
        if let Some(id) = engine.multiplayer.net_id(person) {
            online::tell(engine, &News::Magazine(id, moment));
        }
        let gun = gun_of(&engine.world, person).filter(|_| here);
        let Some(gun) = gun.and_then(|gun| world_transform(&engine.world, gun)) else {
            return;
        };
        match moment {
            MagazineMoment::Out => {
                self.play(engine, &self.magazine_out.clone(), 0.6, gun.translation);
                let down = gun.rotation * Vec3::new(0.0, -0.92, 0.39);
                let place = Transform {
                    translation: gun.translation + down * 0.2,
                    ..gun
                };
                let velocity = Velocity {
                    linear: down * 1.2,
                    angular: Vec3::new(2.0, 0.5, 1.0),
                };
                spawn_litter(engine, scene, "empty magazine", place, velocity);
            }
            MagazineMoment::In => {
                self.play(engine, &self.magazine_in.clone(), 0.6, gun.translation);
            }
        }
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

/// Something small that lies around later. In a game with others, everyone has their own, as it
/// does not matter where exactly it is.
pub fn spawn_litter(
    engine: &mut Engine,
    scene: SceneId,
    prefab: &str,
    place: Transform,
    velocity: Velocity,
) {
    let litter = engine.spawn_prefab(scene, prefab, (place, velocity));
    if let Some(litter) = litter
        && engine.multiplayer.is_online()
    {
        let _ = engine.world.insert(litter, Local);
    }
}

/// How others see a player. It stands where the player is, and falls down when they die.
#[derive(Clone, Copy, Debug, Default)]
pub struct Avatar {
    /// Seconds since a reload began.
    pub reload: Option<f32>,
    /// How much the arms were kicked upward, in radians.
    pub recoil: f32,
}
impl Component for Avatar {}

impl Avatar {
    /// `look` is where the player looks, in radians to the left and up.
    pub fn step(&mut self, world: &World, entity: Entity, look: (f32, f32), dt: f32) {
        /// In m/s. Those who are faster do not aim.
        const FAST: f32 = 4.0;
        let (Some(mut animator), Some(character), Some(place)) = (
            world.get_mut::<Animator>(entity),
            world.get::<CharacterController>(entity),
            world.get::<Transform>(entity),
        ) else {
            return;
        };
        let velocity = character.velocity().with_y(0.0);
        let stance = if character.is_crouched() {
            Stance::Crouched
        } else if velocity.length() > FAST {
            Stance::Relaxed
        } else {
            Stance::Aiming
        };
        animate(&mut animator, place.rotation, velocity, stance, self.reload);
        self.recoil *= (-9.0 * dt).exp();
        let aims = self.reload.is_none() && stance == Stance::Aiming;
        let pitch = if aims { look.1.clamp(-0.9, 0.9) } else { 0.0 };
        // Bending down is positive.
        animator.turn_bone("chest", Quat::from_rotation_x(-pitch - self.recoil));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_magazine_leaves_once_and_the_next_one_comes_once() {
        let dt = 1.0 / 60.0;
        let steps = (0..(RELOAD / dt) as u32).map(|i| i as f32 * dt);
        let moments: Vec<_> = steps.filter_map(|now| magazine_moment(now, dt)).collect();
        assert_eq!(moments, [MagazineMoment::Out, MagazineMoment::In]);
    }

    #[test]
    fn players_run_with_their_arms_down_and_aim_otherwise() {
        let mut animator = Animator::default();
        let mut clip = |rotation, velocity, stance| {
            animate(&mut animator, rotation, velocity, stance, None);
            animator.clip().to_owned()
        };
        let turned = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert_eq!(clip(Quat::IDENTITY, Vec3::Z * 5.6, Stance::Relaxed), "run");
        assert_eq!(clip(Quat::IDENTITY, Vec3::ZERO, Stance::Aiming), "aim");
        assert_eq!(clip(turned, Vec3::Z * 1.1, Stance::Aiming), "aim_strafe");
        assert_eq!(clip(turned, Vec3::Z, Stance::Crouched), "crouch");
    }
}
