use glam::Affine3A;
use l2_animation::{
    Bone, BonePose, Clip, Interpolation, Keys, Motion as Movement, Skeleton, Track,
};

use super::*;
use crate::{
    Model,
    animation::{Animations, Animator, FootPlacement, bone_transform},
    character::CharacterController,
    physics::{Collider, Physics, RigidBody, Shape, Velocity},
};

const DT: f32 = 1.0 / 60.0;

/// Someone who is 1.8 m tall and stands with slightly raised arms. `idle` bends the back.
fn person() -> Rig {
    let bone = |name: &str, parent, x: f32, y: f32, z: f32| Bone {
        name: name.into(),
        parent,
        rest: BonePose {
            translation: Vec3::new(x, y, z),
            ..Default::default()
        },
    };
    let mut bones = vec![
        bone("Hips", None, 0.0, 0.95, 0.0),
        bone("Spine", Some(0), 0.0, 0.1, 0.0),
        bone("Chest", Some(1), 0.0, 0.15, 0.0),
        bone("Neck", Some(2), 0.0, 0.27, 0.0),
        bone("Head", Some(3), 0.0, 0.1, 0.0),
    ];
    for (side, x) in [("Left", 1.0), ("Right", -1.0)] {
        let n = bones.len();
        bones.extend([
            bone(&format!("{side}Shoulder"), Some(2), 0.05 * x, 0.2, 0.0),
            bone(&format!("{side}Arm"), Some(n), 0.13 * x, 0.0, 0.0),
            bone(&format!("{side}ForeArm"), Some(n + 1), 0.15 * x, -0.22, 0.0),
            bone(&format!("{side}Hand"), Some(n + 2), 0.13 * x, -0.2, 0.02),
            bone(&format!("{side}UpLeg"), Some(0), 0.09 * x, -0.03, 0.0),
            bone(&format!("{side}Leg"), Some(n + 4), 0.0, -0.42, 0.01),
            bone(&format!("{side}Foot"), Some(n + 5), 0.0, -0.42, -0.01),
        ]);
    }
    let bend = vec![Quat::from_rotation_x(0.05), Quat::from_rotation_x(0.1)];
    let bend = Keys::new(vec![0.0, 2.0], bend, Interpolation::Linear);
    let idle = vec![Track {
        bone: 1,
        motion: Movement::Rotation(bend.unwrap()),
    }];
    Rig {
        skeleton: Skeleton::new(bones),
        clips: vec![Clip::new("idle", idle)],
        ..Default::default()
    }
}

/// The person of the sandbox.
fn character() -> l2_assets::ModelData {
    let path = "/../../sandbox/assets/character.glb";
    l2_assets::load_model(format!("{}{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Does something for every number below `count`, several at the same time.
fn in_parallel(count: usize, work: impl Fn(usize) + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= count {
                        break;
                    }
                    work(i);
                }
            });
        }
    });
}

struct Simulation {
    world: World,
    animations: Animations,
    feet: Feet,
    physics: Physics,
    person: Entity,
}

impl Simulation {
    /// A person on a floor at height 0.
    fn new() -> Self {
        Self::with(Model::for_test(person()))
    }

    fn with(model: Model) -> Self {
        let mut world = World::new();
        world.spawn((Transform::default(), Collider::new(Shape::HalfSpace)));
        let person = world.spawn((
            Transform::default(),
            ModelRenderer(model),
            Animator::new("idle"),
            Ragdoll::default(),
        ));
        let mut sim = Self {
            world,
            animations: Animations::default(),
            feet: Feet::default(),
            physics: Physics::new(),
            person,
        };
        sim.run(0.1);
        sim
    }

    fn step(&mut self) {
        self.animations.step(&mut self.world, DT);
        self.feet.step(&self.world, &self.physics, DT);
        self.physics.step(&mut self.world, DT);
    }

    /// Returns all states along the way.
    fn run(&mut self, seconds: f32) -> Vec<RagdollState> {
        let mut states = vec![self.state()];
        for _ in 0..(seconds / DT).round() as u32 {
            self.step();
            if states.last() != Some(&self.state()) {
                states.push(self.state());
            }
        }
        states
    }

    fn state(&self) -> RagdollState {
        self.world.get::<Ragdoll>(self.person).unwrap().state()
    }

    fn bone(&self, name: &str) -> Vec3 {
        let bone = bone_transform(&self.world, self.person, name);
        bone.unwrap().translation
    }
}

impl Simulation {
    /// Changes the speed of the person by `speed` (in m/s), like a hand on the chest.
    fn shove(&mut self, speed: Vec3) {
        let chest = self.bone("Chest") + Vec3::Y * 0.1;
        let impulse = speed * 75.0;
        self.physics.apply_impulse_at(self.person, impulse, chest);
    }

    fn throw(&mut self, size: f32, density: f32, position: Vec3, velocity: Vec3) -> Entity {
        self.world.spawn((
            Transform::from_translation(position),
            Collider {
                density,
                ..Collider::cuboid(Vec3::splat(size))
            },
            RigidBody::dynamic(),
            Velocity {
                linear: velocity,
                ..Default::default()
            },
        ))
    }

    fn place(&self) -> Transform {
        *self.world.get::<Transform>(self.person).unwrap()
    }

    fn settings(&mut self, change: impl FnOnce(&mut Ragdoll)) {
        change(&mut self.world.get_mut::<Ragdoll>(self.person).unwrap());
    }
}

#[test]
fn nothing_changes_the_animation_while_nothing_happens() {
    let mut sim = Simulation::new();
    let mut same = Simulation::new();
    same.world.remove::<Ragdoll>(same.person);
    for _ in 0..100 {
        assert_eq!(sim.run(DT), [RagdollState::Animated]);
        same.step();
        for bone in ["Hips", "Head", "LeftHand", "RightFoot"] {
            assert_eq!(sim.bone(bone), same.bone(bone));
        }
    }
}

#[test]
fn a_gentle_push_is_only_a_flinch() {
    let mut sim = Simulation::new();
    sim.shove(Vec3::Z * 0.3);
    let states = sim.run(1.5);
    use RagdollState::*;
    assert_eq!(states, [Animated, Balancing, Returning, Animated]);
    assert!(sim.place().translation.length() < 0.1);
}

#[test]
fn people_stay_on_their_feet_with_a_step() {
    in_parallel(8, |i| {
        let direction = Quat::from_rotation_y(i as f32 * std::f32::consts::FRAC_PI_4) * Vec3::Z;
        let mut sim = Simulation::new();
        sim.shove(direction * 1.1);
        for _ in 0..360 {
            sim.step();
            assert_ne!(sim.state(), RagdollState::Down, "pushed along {direction}");
            assert!(sim.bone("Hips").y > 0.65);
        }
        assert_eq!(sim.state(), RagdollState::Animated);
        let moved = sim.place().translation;
        assert!(
            moved.dot(direction) > 0.05 && moved.length() < 1.5,
            "{moved}"
        );
        assert!(moved.y.abs() < 0.01);
    });
}

#[test]
fn a_hard_push_knocks_people_over_and_they_get_up_again() {
    in_parallel(8, |i| {
        let direction = Quat::from_rotation_y(i as f32 * std::f32::consts::FRAC_PI_4) * Vec3::Z;
        let mut sim = Simulation::new();
        sim.shove(direction * 4.0);
        let states = sim.run(1.4);
        assert!(states.contains(&RagdollState::Down), "{states:?}");
        assert!(sim.bone("Head").y < 0.5);
        let states = sim.run(5.0);
        use RagdollState::*;
        assert_eq!(states, [Down, GettingUp, Animated]);
        // Where they fell, not where they stood.
        assert!(sim.place().translation.dot(direction) > 0.5);
        assert!(sim.bone("Head").y > 1.4);
        let up = sim.place().rotation * Vec3::Y;
        assert!(up.distance(Vec3::Y) < 1e-3);
    });
}

#[test]
fn movements_are_smooth_whoever_is_in_control() {
    let mut sim = Simulation::new();
    sim.shove(Vec3::new(1.5, 0.0, 2.5));
    let bones = [
        "Hips",
        "Head",
        "LeftHand",
        "RightHand",
        "LeftFoot",
        "RightFoot",
    ];
    let mut before = bones.map(|bone| sim.bone(bone));
    for _ in 0..420 {
        sim.step();
        let after = bones.map(|bone| sim.bone(bone));
        for ((bone, before), after) in bones.iter().zip(before).zip(after) {
            let speed = before.distance(after) / DT;
            assert!(
                speed < 14.0,
                "{bone} moves at {speed} m/s: {:?}",
                sim.state()
            );
            assert!(
                after.y > -0.05,
                "{bone} is in the ground: {:?}",
                sim.state()
            );
        }
        before = after;
    }
}

#[test]
fn crates_hurt_as_much_as_they_weigh() {
    let hit = |density: f32| {
        let mut sim = Simulation::new();
        // At the chest from the front.
        sim.throw(
            0.3,
            density,
            Vec3::new(0.0, 1.3, 2.0),
            Vec3::new(0.0, 0.6, -8.0),
        );
        let mut states = sim.run(3.0);
        states.dedup();
        states
    };
    // 0.5 kg, 8 kg and 80 kg.
    assert_eq!(hit(20.0), [RagdollState::Animated]);
    let states = hit(300.0);
    assert!(states.contains(&RagdollState::Balancing) && !states.contains(&RagdollState::Down));
    assert!(hit(3000.0).contains(&RagdollState::Down));
}

#[test]
fn thrown_things_are_felt_and_seen() {
    let mut sim = Simulation::new();
    let hit = sim
        .physics
        .raycast(Vec3::new(0.0, 1.2, 3.0), Vec3::NEG_Z, 9.0);
    let hit = hit.unwrap();
    assert_eq!(hit.entity, sim.person);
    assert!((0.05..0.3).contains(&hit.point.z), "{hit:?}");
    assert_eq!(sim.physics.mass(sim.person), Some(75.0));

    let thrown = sim.throw(0.3, 300.0, Vec3::new(0.0, 1.3, 1.0), Vec3::NEG_Z * 8.0);
    let mut impact = None;
    for _ in 0..30 {
        sim.step();
        let mut collisions = sim.physics.collisions().iter();
        let collision = collisions.find(|collision| collision.other(thrown) == Some(sim.person));
        impact = impact.or(collision.and_then(|collision| collision.impact));
    }
    assert!(impact.unwrap().speed > 6.0);
}

#[test]
fn a_wall_is_something_to_lean_on() {
    let fallen = |wall: bool| {
        let mut sim = Simulation::new();
        if wall {
            sim.world.spawn((
                Transform::from_translation(Vec3::new(0.0, 1.5, 1.2)),
                Collider::cuboid(Vec3::new(4.0, 3.0, 1.0)),
            ));
        }
        sim.shove(Vec3::Z * 2.4);
        let mut touched = false;
        for _ in 0..90 {
            sim.step();
            let hands = ["LeftHand", "RightHand"].map(|hand| sim.bone(hand).z);
            touched |= hands.iter().any(|z| *z > 0.45);
            assert!(!wall || sim.bone("Head").z < 0.75);
        }
        let fallen = sim.bone("Head").y < 0.8;
        sim.run(8.0);
        assert_eq!(sim.state(), RagdollState::Animated);
        (fallen, touched)
    };
    assert_eq!(fallen(false).0, true);
    assert_eq!(fallen(true), (false, true));
}

#[test]
fn unconscious_people_lie_still_until_they_wake_up() {
    let mut sim = Simulation::new();
    sim.settings(|ragdoll| ragdoll.knock_out(5.0));
    let states = sim.run(4.5);
    use RagdollState::*;
    assert_eq!(states, [Animated, Falling, Down]);
    assert!(sim.bone("Head").y < 0.4);
    let place = sim.bone("Head");
    sim.run(0.4);
    assert!(place.distance(sim.bone("Head")) < 0.02);
    sim.run(6.0);
    assert_eq!(sim.state(), Animated);

    sim.settings(|ragdoll| ragdoll.knock_out(f32::INFINITY));
    sim.run(10.0);
    assert_eq!(sim.state(), Down);
    sim.settings(Ragdoll::wake_up);
    sim.run(6.0);
    assert_eq!(sim.state(), Animated);
}

#[test]
fn people_still_lie_where_they_did_after_loading_a_saved_game() {
    for (seconds, awake) in [(f32::INFINITY, false), (3.0, true)] {
        let mut sim = Simulation::new();
        sim.shove(Vec3::new(2.5, 0.0, 1.5));
        sim.settings(|ragdoll| ragdoll.knock_out(seconds));
        sim.run(2.5);
        assert_eq!(sim.state(), RagdollState::Down);
        let ragdoll = sim.world.get::<Ragdoll>(sim.person).unwrap().clone();
        let text = crate::scene::format::to_text(&ragdoll).unwrap();
        let restored: Ragdoll = crate::scene::format::parse_part(&text, &text).unwrap();
        assert_eq!(restored.is_conscious(), ragdoll.is_conscious());

        let mut later = Simulation {
            world: World::new(),
            animations: Animations::default(),
            feet: Feet::default(),
            physics: Physics::new(),
            person: sim.person,
        };
        let floor = Collider::new(Shape::HalfSpace);
        later.world.spawn((Transform::default(), floor));
        later.person = later.world.spawn((
            sim.place(),
            ModelRenderer(Model::for_test(person())),
            Animator::new("idle"),
            restored,
        ));
        for i in 0..90 {
            later.step();
            assert_eq!(later.state(), RagdollState::Down);
            for bone in ["Head", "Hips", "LeftFoot", "RightHand"] {
                let moved = later.bone(bone).distance(sim.bone(bone));
                assert!(moved < 0.06, "{bone} has moved {moved} m after {i} steps");
            }
            if awake && i == 20 {
                break;
            }
        }
        let expected = match awake {
            true => RagdollState::Animated,
            false => RagdollState::Down,
        };
        later.run(8.0);
        assert_eq!(later.state(), expected);
    }
}

#[test]
fn weak_people_fall_more_easily() {
    let falls = |strength: f32| {
        let mut sim = Simulation::new();
        sim.settings(|ragdoll| ragdoll.strength = strength);
        sim.shove(Vec3::Z * 1.2);
        sim.run(2.0).contains(&RagdollState::Down)
    };
    assert!(!falls(1.0));
    assert!(falls(0.2));
    assert!(falls(0.0));
}

#[test]
fn a_push_interrupts_getting_up() {
    let mut sim = Simulation::new();
    sim.shove(Vec3::NEG_Z * 4.0);
    while sim.state() != RagdollState::GettingUp {
        sim.step();
    }
    sim.run(0.9);
    sim.shove(Vec3::X * 3.0);
    let states = sim.run(0.5);
    assert!(
        !states[1..].contains(&RagdollState::GettingUp),
        "{states:?}"
    );
    sim.run(7.0);
    assert_eq!(sim.state(), RagdollState::Animated);
}

#[test]
fn the_game_can_teleport_someone_who_falls() {
    let mut sim = Simulation::new();
    sim.shove(Vec3::Z * 4.0);
    sim.run(0.3);
    let before = sim.bone("Head") - sim.place().translation;
    let far = Vec3::new(50.0, 0.0, -20.0);
    let old = sim.place().translation;
    sim.world
        .get_mut::<Transform>(sim.person)
        .unwrap()
        .translation = old + far;
    sim.step();
    let after = sim.bone("Head") - sim.place().translation;
    assert!(before.distance(after) < 0.2, "{before} {after}");
    sim.run(6.0);
    assert_eq!(sim.state(), RagdollState::Animated);
    assert!(sim.place().translation.distance(far) < 5.0);
}

#[test]
fn people_who_walk_off_a_roof_fall() {
    let mut sim = Simulation::new();
    sim.world
        .get_mut::<Transform>(sim.person)
        .unwrap()
        .translation
        .y = 6.0;
    sim.run(0.5);
    // Like all animations, this one knows nothing about the ground.
    assert_eq!(sim.state(), RagdollState::Animated);
    sim.shove(Vec3::Z);
    let states = sim.run(12.0);
    assert!(states.contains(&RagdollState::Down), "{states:?}");
    assert_eq!(sim.state(), RagdollState::Animated);
    assert!(sim.place().translation.y.abs() < 0.01);
}

#[test]
fn bodies_come_in_all_sizes_and_directions() {
    in_parallel(4, |i| {
        let scale = [0.5, 0.8, 1.2, 1.5][i];
        let mut rig = person();
        // As exported by programs that use centimeters and another direction.
        rig.root = Affine3A::from_scale_rotation_translation(
            Vec3::splat(0.01),
            Quat::from_rotation_y(1.0),
            Vec3::ZERO,
        );
        let mut bones = rig.skeleton.bones().to_vec();
        for bone in &mut bones {
            bone.rest.translation *= 100.0;
        }
        rig.skeleton = Skeleton::new(bones);
        let mut sim = Simulation::with(Model::for_test(rig));
        let turned = Transform {
            rotation: Quat::from_rotation_y(-1.0),
            scale: Vec3::splat(scale),
            ..Default::default()
        };
        *sim.world.get_mut::<Transform>(sim.person).unwrap() = turned;
        sim.run(0.1);
        assert!((sim.bone("Neck").y - 1.47 * scale).abs() < 0.02);
        sim.settings(|ragdoll| ragdoll.mass = 75.0 * scale.powi(3));
        sim.run(0.1);
        let mass = 75.0 * scale.powi(3);
        let head = sim.bone("Neck");
        let speed = 4.0 * scale.sqrt();
        sim.physics
            .apply_impulse_at(sim.person, Vec3::Z * mass * speed, head);
        let states = sim.run(8.0);
        assert!(states.contains(&RagdollState::Down), "{scale}: {states:?}");
        assert_eq!(sim.state(), RagdollState::Animated, "{scale}: {states:?}");
        assert_eq!(sim.place().scale, turned.scale);
        assert!((sim.bone("Neck").y - 1.47 * scale).abs() < 0.02);
    });
}

#[test]
fn children_follow_the_body() {
    let mut sim = Simulation::new();
    let hat = sim.world.spawn((
        Transform::from_translation(Vec3::Y * 0.1),
        crate::hierarchy::Parent(sim.person),
        crate::animation::BoneAttachment("Head".into()),
    ));
    sim.shove(Vec3::Z * 4.0);
    sim.run(1.2);
    let place = world_transform(&sim.world, hat).unwrap().translation;
    assert!(place.y < 0.5 && place.distance(sim.bone("Head")) < 0.11);
}

#[test]
fn the_same_push_has_the_same_effect() {
    let run = || {
        let mut sim = Simulation::new();
        sim.shove(Vec3::new(2.0, 0.0, 3.0));
        sim.run(3.0);
        (sim.place(), sim.bone("LeftHand"))
    };
    assert_eq!(run(), run());
}

#[test]
fn only_people_can_be_ragdolls() {
    let bone = |name: &str| Bone {
        name: name.into(),
        parent: None,
        rest: BonePose::default(),
    };
    let rig = Rig {
        skeleton: Skeleton::new(vec![bone("lid")]),
        ..Default::default()
    };
    let mut sim = Simulation::with(Model::for_test(rig));
    sim.physics.apply_impulse(sim.person, Vec3::X * 100.0);
    assert_eq!(sim.run(0.5), [RagdollState::Animated]);
    assert_eq!(sim.physics.mass(sim.person), None);

    // Until it is given a body.
    let model = sim
        .world
        .get::<ModelRenderer>(sim.person)
        .unwrap()
        .0
        .clone();
    model.replace_for_test(person());
    sim.run(0.1);
    assert_eq!(sim.physics.mass(sim.person), Some(75.0));
    sim.world.despawn(sim.person).unwrap();
    sim.physics.step(&mut sim.world, DT);
    assert_eq!(sim.physics.body_count(), 1);
}

#[test]
fn unusual_names_can_be_given() {
    let mut rig = person();
    let mut bones = rig.skeleton.bones().to_vec();
    let hand = bones.iter_mut().find(|bone| bone.name == "LeftHand");
    hand.unwrap().name = "claw".into();
    rig.skeleton = Skeleton::new(bones);
    let find = |chosen: &[(BodyPart, &str)]| {
        let chosen = chosen
            .iter()
            .map(|(part, name)| (*part, (*name).to_owned()));
        Anatomy::new(&rig, &[], &chosen.collect()).map(|_| ())
    };
    assert_eq!(find(&[]), Err("no bone looks like LeftHand".into()));
    assert_eq!(find(&[(BodyPart::LeftHand, "claw")]), Ok(()));
    let error = find(&[(BodyPart::LeftHand, "RightHand")]).unwrap_err();
    assert_eq!(
        error,
        "its bone `RightHand` is not attached to `LeftForeArm`"
    );
}

/// The real thing, hit at random by things of all sizes.
#[test]
fn nothing_tears_people_apart() {
    let data = character();
    in_parallel(16, |seed| {
        let mut random = Random(seed as u32 * 77 + 5);
        let mut sim = Simulation::with(Model::from_data_for_test(&data));
        for _ in 0..8 {
            let point = sim.bone("chest") + random.vector() * 0.5;
            let strength = (random.next() * 3.0).exp() * 75.0;
            let mut push = random.vector().normalize_or(Vec3::X) * strength;
            push.y *= 0.4;
            sim.physics.apply_impulse_at(sim.person, push, point);
            for _ in 0..(random.next().abs() * 200.0) as i32 {
                sim.step();
                let doll = sim.physics.doll(sim.person);
                for joint in doll.figure.joints() {
                    assert!(joint.y > -0.12, "{joint} {:?}", sim.state());
                }
                let simulation = sim.physics.simulation();
                let motion = doll.body.motion(&doll.figure.anchors, simulation);
                assert!(doll.body.gap(&motion, simulation) < 0.2);
            }
        }
        sim.run(12.0);
        assert_eq!(sim.state(), RagdollState::Animated);
    });
}

/// Random numbers from -1 to 1.
struct Random(u32);

impl Random {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1 << 23) as f32 - 1.0
    }

    fn vector(&mut self) -> Vec3 {
        Vec3::from_array([(); 3].map(|()| self.next()))
    }
}

#[test]
fn people_get_up_even_from_something_that_moves() {
    let mut sim = Simulation::new();
    let belt = sim.world.spawn((
        Transform::from_translation(Vec3::Y * -0.4),
        Collider::cuboid(Vec3::new(90.0, 1.0, 90.0)),
        RigidBody::kinematic(),
    ));
    sim.world
        .get_mut::<Transform>(sim.person)
        .unwrap()
        .translation
        .y = 0.1;
    sim.run(0.1);
    sim.shove(Vec3::Z * 4.0);
    let mut states = Vec::new();
    for _ in 0..840 {
        sim.world.get_mut::<Transform>(belt).unwrap().translation.x += 0.8 * DT;
        sim.step();
        states.push(sim.state());
    }
    states.dedup();
    assert!(states.contains(&RagdollState::Down), "{states:?}");
    assert!(states.contains(&RagdollState::GettingUp), "{states:?}");
}

#[test]
fn people_who_walk_themselves_stop_at_walls_until_they_are_hit() {
    let mut sim = Simulation::new();
    let wall = Transform::from_translation(Vec3::new(0.0, 1.0, 2.0));
    let shape = Collider::cuboid(Vec3::new(4.0, 2.0, 0.2));
    sim.world.spawn((wall, shape));
    let mut walker = CharacterController::default();
    walker.movement = Vec3::Z;
    sim.world.insert(sim.person, walker).unwrap();
    sim.run(3.0);
    let place = |sim: &Simulation| sim.world.get::<Transform>(sim.person).unwrap().translation;
    let (z, y) = (place(&sim).z, place(&sim).y);
    assert!((z - 1.6).abs() < 0.03 && y.abs() < 0.01, "{y} {z}");
    let state = |sim: &Simulation| sim.world.get::<Ragdoll>(sim.person).unwrap().state();
    assert_eq!(state(&sim), RagdollState::Animated);

    // Someone who falls does not walk on.
    sim.physics.apply_impulse(sim.person, Vec3::NEG_Z * 400.0);
    sim.run(1.0);
    assert_ne!(state(&sim), RagdollState::Animated);
    assert!(place(&sim).z < 1.2, "{}", place(&sim));
}

#[test]
fn others_step_over_people_on_the_ground_but_not_through_those_who_stand() {
    for unconscious in [false, true] {
        let mut sim = Simulation::new();
        if unconscious {
            let mut person = sim.world.get_mut::<Ragdoll>(sim.person).unwrap();
            person.knock_out(f32::INFINITY);
        }
        sim.run(3.0);
        let mut walker = CharacterController::default();
        walker.movement = Vec3::X * 1.2;
        let start = Transform::from_translation(Vec3::X * -2.0);
        let walker = sim.world.spawn((start, walker));
        sim.run(4.0);
        let place = sim.world.get::<Transform>(walker).unwrap().translation;
        if unconscious {
            assert!(place.x > 1.5, "{place}");
        } else {
            assert!(place.x < 0.0, "{place}");
        }
    }
}

#[test]
fn effects_see_every_part_of_a_body() {
    let mut sim = Simulation::new();
    let stranger = sim.world.spawn(());
    assert_eq!(sim.physics.bone(sim.person, BodyPart::Chest), Some("Chest"));
    assert_eq!(
        sim.physics.bone(sim.person, BodyPart::LeftShin),
        Some("LeftLeg")
    );
    assert_eq!(sim.physics.bone(stranger, BodyPart::Chest), None);

    let solids = |sim: &Simulation| {
        let mut solids = Vec::new();
        let drawn = crate::components::Drawn::new(&sim.world, 1.0);
        sim.physics.add_solids(&drawn, 1.0, DT, &mut solids);
        // Without the floor.
        solids.split_off(1)
    };
    let standing = solids(&sim);
    assert_eq!(standing.len(), PARTS);
    let ids: BTreeSet<_> = standing.iter().map(|solid| solid.id).collect();
    assert_eq!(ids.len(), PARTS);
    let chest = standing[CHEST];
    assert!(
        chest.position.distance(sim.bone("Chest")) < 0.2,
        "{chest:?}"
    );
    assert!(chest.velocity.length() < 0.1, "{chest:?}");

    sim.shove(Vec3::NEG_Z * 3.0);
    let mut before = solids(&sim);
    let mut fastest: f32 = 0.0;
    for _ in 0..60 {
        sim.step();
        let after = solids(&sim);
        for (before, after) in before.iter().zip(&after) {
            assert_eq!(before.id, after.id);
            let moved = after.position - before.position;
            let difference = (moved / DT - after.velocity).length();
            assert!(
                difference < 0.05 + 0.1 * moved.length() / DT,
                "{difference}"
            );
            fastest = fastest.max(after.velocity.length());
        }
        before = after;
    }
    assert!(fastest > 1.0, "{fastest}");
}

/// Someone who stands on something with a height of 0.2 m below the left foot.
fn on_a_step(offset: f32) -> Simulation {
    let mut sim = Simulation::new();
    let place = Transform::from_translation(Vec3::new(0.35, 0.1 + offset, 0.0));
    let step = Collider::cuboid(Vec3::new(0.6, 0.2, 1.0));
    sim.world.spawn((place, step));
    sim.settings(|ragdoll| ragdoll.strength = 1.0);
    let person = sim.person;
    let _ = sim.world.insert(person, FootPlacement::default());
    sim
}

#[test]
fn feet_stand_on_what_is_below_them() {
    let mut flat = Simulation::new();
    flat.run(0.5);
    let (left, right) = (flat.bone("LeftFoot"), flat.bone("RightFoot"));
    let hips = flat.bone("Hips");

    let person = flat.person;
    let _ = flat.world.insert(person, FootPlacement::default());
    flat.run(1.0);
    assert!(flat.bone("LeftFoot").distance(left) < 1e-4);

    let mut sim = on_a_step(0.0);
    sim.run(1.0);
    assert_eq!(sim.state(), RagdollState::Animated);
    let raised = left + Vec3::Y * 0.2;
    assert!(sim.bone("LeftFoot").distance(raised) < 0.01);
    assert!(sim.bone("RightFoot").distance(right) < 0.01);
    assert!(sim.bone("Hips").distance(hips) < 0.01);
    // The knee is in front.
    assert!(sim.bone("LeftLeg").z > flat.bone("LeftLeg").z + 0.1);

    // Someone on the step, with one foot beside it: the body goes down.
    let mut sim = on_a_step(0.0);
    let person = sim.person;
    sim.world
        .get_mut::<Transform>(person)
        .unwrap()
        .translation
        .y = 0.2;
    sim.run(1.0);
    assert!(sim.bone("LeftFoot").distance(raised) < 0.01);
    assert!(sim.bone("RightFoot").distance(right) < 0.01);
    assert!(sim.bone("Hips").distance(hips) < 0.01);

    // Too far away for a foot.
    let mut sim = on_a_step(1.0);
    sim.run(1.0);
    assert!(sim.bone("LeftFoot").distance(left) < 0.01);
}

#[test]
fn feet_are_tilted_on_slopes_and_move_smoothly() {
    let mut sim = Simulation::new();
    let turn = Quat::from_rotation_x(-0.3);
    let slope = Transform {
        translation: turn * Vec3::Y * -0.5,
        rotation: turn,
        ..Default::default()
    };
    sim.world
        .spawn((slope, Collider::cuboid(Vec3::new(20.0, 1.0, 20.0))));
    let person = sim.person;
    let _ = sim.world.insert(person, FootPlacement::default());
    let foot = |sim: &Simulation| {
        let foot = bone_transform(&sim.world, sim.person, "LeftFoot").unwrap();
        (foot.translation, foot.rotation * Vec3::Z)
    };
    sim.run(1.0);
    let (_, forward) = foot(&sim);
    let expected = turn * Vec3::Z;
    assert!(forward.dot(expected) > 0.995, "{forward} is not {expected}");

    // Up a stair with steps of 0.2 m, which the entity climbs at once.
    let mut sim = Simulation::new();
    for i in 1..6 {
        let place = Vec3::new(0.0, 0.2 * i as f32 - 0.5, 0.3 * i as f32 + 5.0);
        let step = Collider::cuboid(Vec3::new(4.0, 1.0, 10.0));
        sim.world.spawn((Transform::from_translation(place), step));
    }
    let person = sim.person;
    let _ = sim.world.insert(person, FootPlacement::default());
    let mut last = sim.bone("Hips");
    for i in 0..180 {
        let z = i as f32 / 100.0;
        let step = ((z + 0.1) / 0.3).floor().min(5.0);
        let place = Vec3::new(0.0, 0.2 * step, z);
        sim.world.get_mut::<Transform>(person).unwrap().translation = place;
        sim.step();
        let hips = sim.bone("Hips");
        assert!((hips.y - last.y).abs() < 0.05, "a jump in step {i}");
        last = hips;
    }
}

#[test]
fn steady_people_stand_until_they_are_unconscious() {
    let mut sim = Simulation::new();
    sim.settings(|ragdoll| ragdoll.steady = true);
    sim.shove(Vec3::Z * 6.0);
    assert_eq!(sim.run(1.0), [RagdollState::Animated]);
    assert!(sim.place().translation.length() < 1e-3);
    // They are solid anyway.
    let hit = sim
        .physics
        .raycast(Vec3::new(0.0, 1.2, 3.0), Vec3::NEG_Z, 10.0);
    assert_eq!(hit.unwrap().entity, sim.person);

    sim.settings(|ragdoll| {
        ragdoll.steady = false;
        ragdoll.knock_out(f32::INFINITY);
    });
    sim.run(3.0);
    assert_eq!(sim.state(), RagdollState::Down);
    assert!(sim.bone("Head").y < 0.5);
}

#[test]
fn late_shots_hit_people_where_they_were() {
    let mut sim = Simulation::new();
    sim.physics.remember_people(true);
    let place = |sim: &Simulation| sim.place().translation;
    for _ in 0..60 {
        let mut transform = sim.world.get_mut::<Transform>(sim.person).unwrap();
        transform.translation.x += 4.0 * DT;
        drop(transform);
        sim.step();
    }
    let shoot = |x: f32, delay: f32| {
        let from = Vec3::new(x, 1.2, 5.0);
        let physics = &sim.physics;
        physics.raycast_delayed(from, Vec3::NEG_Z, 100.0, delay, |_| true)
    };
    let now = place(&sim).x;
    let before = now - 4.0 * 0.2;
    let hit = shoot(now, 0.0).unwrap();
    assert!(hit.entity == sim.person && hit.body_part.is_some());
    assert!(shoot(before, 0.0).is_none());

    let late = shoot(before, 0.2).unwrap();
    assert_eq!((late.entity, late.body_part), (sim.person, hit.body_part));
    assert!(shoot(now, 0.2).is_none());
    // The same spot of the body, where that is now.
    assert!(late.point.distance(hit.point) < 0.02, "{}", late.point);
    // Nobody can shoot at what was there long ago.
    assert!(shoot(now - 4.0 * 0.8, 0.8).is_none());
}

#[test]
fn doors_do_not_knock_over_whoever_opens_them() {
    use crate::physics::{Goal, Joint, JointKind, Motor};
    // In the middle, and so close to the hinge that an arm gets between the door and its stop.
    for (speed, x) in [(1.4, 0.1), (2.5, 0.1), (4.0, 0.1), (1.4, 0.2), (2.5, 0.2)] {
        let mut sim = Simulation::new();
        let controller = CharacterController::default();
        sim.world.insert(sim.person, controller).unwrap();
        // It closes by itself, like the ones of the sandbox.
        let hinge = JointKind::Hinge {
            axis: Vec3::Y,
            range: (-105.0, 105.0),
        };
        let door = Joint {
            at: Vec3::X * -0.575,
            motor: Some(Motor {
                goal: Goal::Position(0.0),
                force: 25.0,
                time: 1.6,
            }),
            ..Joint::new(hinge)
        };
        let door = sim.world.spawn((
            Transform::from_translation(Vec3::new(x, 1.1, 1.5)),
            Collider {
                density: 220.0,
                ..Collider::cuboid(Vec3::new(1.15, 2.14, 0.05))
            },
            RigidBody::dynamic(),
            door,
        ));
        sim.run(0.2);
        let mut before = 0.0;
        for _ in 0..(3.5 / speed / DT) as u32 {
            let mut controller = sim.world.get_mut::<CharacterController>(sim.person);
            controller.as_mut().unwrap().movement = Vec3::Z * speed;
            drop(controller);
            sim.step();
            assert_eq!(sim.state(), RagdollState::Animated, "{speed} {x}");
            // It does not shoot away.
            let angle = sim.physics.joint_position(door).unwrap();
            let turn = (angle - before) / DT / speed;
            assert!(turn.abs() < 250.0, "{speed} {x}: {turn}");
            before = angle;
        }
        assert!(
            sim.place().translation.z > 2.0,
            "{speed}: {:?}",
            sim.place()
        );
        assert!(sim.physics.joint_position(door).unwrap().abs() > 20.0);
    }
}
