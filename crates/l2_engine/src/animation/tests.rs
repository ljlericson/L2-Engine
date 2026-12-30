use std::f32::consts::FRAC_PI_2;

use glam::Vec3;
use l2_render::Scene;

use super::*;
use crate::{
    Light, PreviousTransform,
    components::Drawn,
    hierarchy::{AttachError, attach, attach_to_bone, detach},
    physics::{Collider, Physics, RigidBody},
};

/// An arm along X. `slide` moves the whole arm up by 4 in 2 seconds, `turn` turns the
/// hand to the left at once, and `stay` moves nothing.
fn arm() -> Rig {
    let bone = |name: &str, parent, x: f32| Bone {
        name: name.into(),
        parent,
        rest: BonePose {
            translation: Vec3::X * x,
            ..Default::default()
        },
    };
    let slide = Keys::new(
        vec![0.0, 2.0],
        vec![Vec3::ZERO, Vec3::Y * 4.0],
        Interpolation::Linear,
    );
    let turn = Quat::from_rotation_z(FRAC_PI_2);
    let turn = Keys::new(vec![0.0, 1.0], vec![turn; 2], Interpolation::Linear);
    let track = |bone, motion| vec![Track { bone, motion }];
    Rig {
        skeleton: Skeleton::new(vec![bone("arm", None, 0.0), bone("hand", Some(0), 1.0)]),
        clips: vec![
            Clip::new("slide", track(0, Motion::Translation(slide.unwrap()))),
            Clip::new("turn", track(1, Motion::Rotation(turn.unwrap()))),
            Clip::new("stay", Vec::new()),
        ],
        ..Default::default()
    }
}

/// The height of the arm.
fn height(animator: &Animator, rig: &Rig) -> f32 {
    animator.pose(rig).0[0].translation.y
}

fn assert_near(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-4, "{a} is not {b}");
}

#[test]
fn clips_repeat_or_stay_at_their_end() {
    let rig = arm();
    let mut animator = Animator::new("slide");
    animator.advance(0.5, &rig);
    assert_near(height(&animator, &rig), 1.0);
    animator.advance(2.0, &rig);
    assert_near(height(&animator, &rig), 1.0);
    animator.speed = -1.0;
    animator.advance(1.0, &rig);
    assert_near(height(&animator, &rig), 3.0);
    assert!(!animator.finished());

    animator.speed = 2.0;
    animator.play_once("slide", 0.0);
    animator.advance(0.75, &rig);
    assert_near(height(&animator, &rig), 3.0);
    assert!(!animator.finished());
    animator.advance(5.0, &rig);
    assert_near(height(&animator, &rig), 4.0);
    assert!(animator.finished());
    // Playing the same again starts over.
    animator.play_once("slide", 0.0);
    animator.advance(0.0, &rig);
    assert!(!animator.finished());
    assert_near(animator.time(), 0.0);
}

#[test]
fn bones_can_be_turned_in_addition_to_a_clip() {
    let rig = arm();
    let mut animator = Animator::new("turn");
    let tip = |animator: &Animator| {
        let hand = rig.place(&animator.pose(&rig))[1];
        hand.transform_vector3(Vec3::X)
    };
    assert!(tip(&animator).abs_diff_eq(Vec3::Y, 1e-4));
    // The axes do not depend on what the parents do.
    animator.turn_bone("arm", Quat::from_rotation_x(FRAC_PI_2));
    assert!(tip(&animator).abs_diff_eq(Vec3::Z, 1e-4));
    animator.turn_bone("hand", Quat::from_rotation_y(FRAC_PI_2));
    assert!(tip(&animator).abs_diff_eq(Vec3::X, 1e-4));
    animator.turn_bone("arm", Quat::IDENTITY);
    animator.turn_bone("hand", Quat::IDENTITY);
    assert!(tip(&animator).abs_diff_eq(Vec3::Y, 1e-4));
}

#[test]
fn clips_blend_into_each_other() {
    let rig = arm();
    let mut animator = Animator::new("slide");
    animator.set_time(1.0);
    animator.speed = 0.0;
    animator.advance(0.1, &rig);
    animator.play("stay", 1.0);
    assert_near(height(&animator, &rig), 2.0);
    animator.advance(0.5, &rig);
    assert_near(height(&animator, &rig), 1.0);
    // Going back before it is finished does not make it jump.
    animator.play("slide", 1.0);
    animator.set_time(1.0);
    assert_near(height(&animator, &rig), 1.0);
    // This is what it already does.
    animator.advance(0.1, &rig);
    animator.play("slide", 1.0);
    assert_eq!(animator.layers.len(), 3);
    animator.advance(1.0, &rig);
    assert_eq!(animator.layers.len(), 1);
    assert_near(height(&animator, &rig), 2.0);

    for i in 0..100 {
        animator.play(if i % 2 == 0 { "turn" } else { "stay" }, 1.0);
    }
    assert!(animator.layers.len() <= Animator::MAX_LAYERS);
}

#[test]
fn a_missing_clip_moves_nothing_and_ends_at_once() {
    let rig = arm();
    let mut animator = Animator::default();
    animator.play_once("dance", 0.0);
    animator.advance(0.1, &rig);
    assert!(animator.finished());
    assert_eq!(animator.pose(&rig), rig.skeleton.rest_pose());
}

/// A character at x = 10 and its model.
fn spawn_arm(world: &mut World, clip: &str) -> (Entity, crate::Model) {
    let model = crate::Model::for_test(arm());
    let place = Transform::from_translation(Vec3::X * 10.0);
    let renderer = ModelRenderer(model.clone());
    let entity = world.spawn((place, renderer, Animator::new(clip)));
    (entity, model)
}

#[test]
fn entities_follow_bones() {
    let mut world = World::new();
    let mut animations = Animations::default();
    let (arm, _) = spawn_arm(&mut world, "slide");
    let offset = Transform::from_translation(Vec3::Z);
    let hand = BoneAttachment("hand".into());
    let lamp = world.spawn((offset, Light::default(), Parent(arm), hand));
    let place = |world: &World| world_transform(world, lamp).unwrap().translation;
    assert_eq!(place(&world), Vec3::new(11.0, 0.0, 1.0));

    animations.prepare(&mut world);
    animations.step(&mut world, 0.5);
    assert_eq!(place(&world), Vec3::new(11.0, 1.0, 1.0));
    let bone = bone_transform(&world, arm, "hand").unwrap();
    assert_eq!(bone.translation, Vec3::new(11.0, 1.0, 0.0));
    assert_eq!(bone_transform(&world, arm, "foot"), None);

    // Drawn between the latest two updates.
    let mut scene = Scene::default();
    Drawn::new(&world, 0.25).draw(&mut scene);
    assert_eq!(scene.lights[0].position, Vec3::new(11.0, 0.25, 1.0));

    // Without the animator, the model goes back to its usual pose.
    world.remove::<Animator>(arm);
    animations.step(&mut world, 0.5);
    assert_eq!(place(&world), Vec3::new(11.0, 0.0, 1.0));
}

#[test]
fn things_can_be_put_into_a_hand_and_taken_out_again() {
    let mut world = World::new();
    let mut animations = Animations::default();
    let (arm, _) = spawn_arm(&mut world, "turn");
    animations.step(&mut world, 0.1);
    let start = Transform::from_translation(Vec3::new(3.0, 4.0, 5.0));
    let sword = world.spawn((start, PreviousTransform(start)));
    let place = |world: &World| world_transform(world, sword).unwrap().translation;

    let result = attach_to_bone(&mut world, sword, arm, "foot");
    assert_eq!(result, Err(AttachError::NoSuchBone));
    attach_to_bone(&mut world, sword, arm, "hand").unwrap();
    assert!(place(&world).abs_diff_eq(start.translation, 1e-4));
    // The hand is turned, so the numbers are different.
    let local = world.get::<Transform>(sword).unwrap().translation;
    assert!(local.abs_diff_eq(Vec3::new(4.0, 8.0, 5.0), 1e-4), "{local}");
    attach(&mut world, sword, arm).unwrap();
    assert!(place(&world).abs_diff_eq(start.translation, 1e-4));
    assert!(world.get::<BoneAttachment>(sword).is_none());
    attach_to_bone(&mut world, sword, arm, "hand").unwrap();
    detach(&mut world, sword);
    assert!(world.get::<BoneAttachment>(sword).is_none());
    assert!(place(&world).abs_diff_eq(start.translation, 1e-4));
}

#[test]
fn replaced_models_get_a_new_pose() {
    let mut world = World::new();
    let mut animations = Animations::default();
    let (entity, model) = spawn_arm(&mut world, "slide");
    animations.step(&mut world, 1.0);
    let mut rig = arm();
    rig.root = Affine3A::from_scale(Vec3::splat(3.0));
    model.replace_for_test(rig);
    animations.prepare(&mut world);
    let hand = bone_transform(&world, entity, "hand").unwrap();
    assert_eq!(hand.translation, Vec3::new(13.0, 6.0, 0.0));
}

#[test]
fn colliders_follow_bones() {
    let mut world = World::new();
    let mut animations = Animations::default();
    let mut physics = Physics::new();
    let (arm, _) = spawn_arm(&mut world, "slide");
    world.insert(arm, RigidBody::kinematic()).unwrap();
    let hand = BoneAttachment("hand".into());
    let collider = Collider::cuboid(Vec3::splat(0.2));
    let fist = world.spawn((Transform::default(), collider, Parent(arm), hand.clone()));
    // Falls, but its numbers are relative to the hand.
    let ball = Collider::cuboid(Vec3::splat(0.1));
    let above = Transform::from_translation(Vec3::Y);
    let ball = world.spawn((above, ball, RigidBody::dynamic(), Parent(arm), hand));
    for _ in 0..60 {
        animations.step(&mut world, 1.0 / 60.0);
        physics.step(&mut world, 1.0 / 60.0);
    }
    let hit = physics.raycast(Vec3::new(11.0, 2.0, 5.0), Vec3::NEG_Z, 10.0);
    assert_eq!(hit.unwrap().entity, fist);
    assert_eq!(
        physics.raycast(Vec3::new(11.0, 0.0, 5.0), Vec3::NEG_Z, 10.0),
        None
    );
    let ball = world_transform(&world, ball).unwrap().translation;
    // The hand has lifted it.
    assert!(
        (ball.y - 2.15).abs() < 0.05 && (ball.x - 11.0).abs() < 0.01,
        "{ball}"
    );
}
