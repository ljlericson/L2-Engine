//! Tests of joints and ropes.

use super::{tests::*, *};
use crate::{hierarchy::attach, scene::Name};

const STRONG: f32 = f32::INFINITY;

/// A door that is 1 m wide, with the hinge at x = 0. It starts at height 1.
fn door(range: (f32, f32), motor: Option<Motor>) -> Joint {
    Joint {
        at: Vec3::X * -0.5,
        motor,
        ..Joint::new(JointKind::Hinge {
            axis: Vec3::Y,
            range,
        })
    }
}

fn spawn_door(sim: &mut Simulation, joint: Joint) -> Entity {
    let shape = Collider::cuboid(Vec3::new(1.0, 1.9, 0.05));
    let door = sim.spawn(Vec3::new(0.5, 1.0, 0.0), shape, RigidBody::dynamic());
    sim.world.insert(door, joint).unwrap();
    door
}

fn angle(sim: &Simulation, entity: Entity) -> f32 {
    sim.physics.joint_position(entity).unwrap()
}

/// Something small and heavy.
fn weight(kilograms: f32) -> Collider {
    Collider {
        density: kilograms / 0.008,
        ..cube(0.2)
    }
}

fn rope_to(x: f32, y: f32) -> Rope {
    Rope::new(RopeEnd::Point(Vec3::new(x, y, 0.0)))
}

fn length(points: &[Vec3]) -> f32 {
    points.windows(2).map(|p| p[0].distance(p[1])).sum()
}

#[test]
fn doors_turn_around_their_hinge_and_stop_at_their_limits() {
    let (mut sim, _) = Simulation::new();
    let door = spawn_door(&mut sim, door((-100.0, 45.0), None));
    sim.step();
    assert_near(angle(&sim, door), 0.0, 0.1);
    // Towards +Z at its outer edge, which is against the direction of a rotation around +Y.
    sim.physics
        .apply_impulse_at(door, Vec3::Z * 60.0, Vec3::new(1.0, 1.0, 0.0));
    sim.run(4.0);
    assert!(angle(&sim, door) < -30.0, "{}", angle(&sim, door));
    let place = sim.position(door);
    assert_near(place.with_y(0.0).length(), 0.5, 0.01);
    assert_near(place.y, 1.0, 0.01);
    assert!(place.z > 0.1);

    for _ in 0..240 {
        let place = *sim.world.get::<Transform>(door).unwrap();
        let edge = place.translation + place.rotation * Vec3::X * 0.5;
        // Always against its flat side.
        let push = place.rotation * Vec3::Z * -2.0;
        sim.physics.apply_impulse_at(door, push, edge);
        sim.step();
        assert!(angle(&sim, door) < 48.0);
    }
    assert_near(angle(&sim, door), 45.0, 2.0);
}

#[test]
fn motors_close_doors_and_open_them() {
    let (mut sim, _) = Simulation::new();
    let closes = Motor::to_position(0.0, 30.0);
    let door = spawn_door(&mut sim, door((-100.0, 100.0), Some(closes)));
    sim.step();
    sim.physics
        .apply_impulse_at(door, Vec3::Z * 60.0, Vec3::new(1.0, 1.0, 0.0));
    let mut widest: f32 = 0.0;
    for _ in 0..240 {
        sim.step();
        widest = widest.max(angle(&sim, door).abs());
    }
    assert!(widest > 20.0, "{widest}");
    assert_near(angle(&sim, door), 0.0, 1.0);

    sim.world.get_mut::<Joint>(door).unwrap().motor = Some(Motor::to_position(80.0, 200.0));
    sim.run(3.0);
    assert_near(angle(&sim, door), 80.0, 1.0);
    // Too weak to do anything against its friction with the ground, which is none here, so
    // that it stays where it is because nothing moves it.
    sim.world.get_mut::<Joint>(door).unwrap().motor = Some(Motor::with_speed(0.0, 5.0));
    sim.run(1.0);
    assert_near(angle(&sim, door), 80.0, 2.0);
}

#[test]
fn motors_arrive_in_time_without_swinging_past_the_goal() {
    for (width, time) in [(1.0, 0.5), (1.0, 2.0), (0.2, 1.0)] {
        let (mut sim, _) = Simulation::new();
        let shape = Collider {
            offset: Vec3::X * width / 2.0,
            ..Collider::cuboid(Vec3::new(width, 1.9, 0.05))
        };
        let door = sim.spawn(Vec3::Y, shape, RigidBody::dynamic());
        let motor = Motor {
            time,
            ..Motor::to_position(90.0, STRONG)
        };
        let kind = JointKind::Hinge {
            axis: Vec3::Y,
            range: (-180.0, 180.0),
        };
        let motor = Some(motor);
        let joint = Joint {
            motor,
            ..Joint::new(kind)
        };
        sim.world.insert(door, joint).unwrap();
        sim.run(time / 2.0);
        assert_near(angle(&sim, door), 55.0, 12.0);
        for _ in 0..120 {
            sim.step();
            assert!(angle(&sim, door) < 91.0);
        }
        assert_near(angle(&sim, door), 90.0, 3.0);
    }
}

#[test]
fn wheels_keep_turning_past_half_a_circle() {
    let (mut sim, _) = Simulation::new();
    let shape = Collider::new(Shape::Sphere { radius: 0.3 });
    let wheel = sim.spawn(Vec3::Y * 2.0, shape, RigidBody::dynamic());
    let kind = JointKind::Hinge {
        axis: Vec3::X,
        range: (-180.0, 180.0),
    };
    let joint = Joint {
        motor: Some(Motor::with_speed(360.0, STRONG)),
        ..Joint::new(kind)
    };
    sim.world.insert(wheel, joint).unwrap();
    sim.run(3.0);
    let spin = sim.velocity(wheel).angular;
    assert_near(spin.x, 360_f32.to_radians(), 0.1);
    assert_near(sim.position(wheel).distance(Vec3::Y * 2.0), 0.0, 0.01);
}

#[test]
fn sliders_move_along_one_axis_only() {
    let (mut sim, _) = Simulation::new();
    let lift = sim.spawn(Vec3::Y * 1.0, weight(50.0), RigidBody::dynamic());
    let joint = Joint {
        motor: Some(Motor::to_position(2.0, 5000.0)),
        ..Joint::new(JointKind::Slider {
            axis: Vec3::Y,
            range: (0.0, 3.0),
        })
    };
    sim.world.insert(lift, joint).unwrap();
    sim.physics
        .apply_impulse(lift, Vec3::new(300.0, 0.0, 100.0));
    sim.run(4.0);
    let place = sim.position(lift);
    // Its own weight pulls it down a little.
    assert_near(sim.physics.joint_position(lift).unwrap(), 2.0, 0.7);
    assert_near(place.with_y(0.0).length(), 0.0, 0.02);

    sim.world.get_mut::<Joint>(lift).unwrap().motor = Some(Motor::to_position(9.0, 5000.0));
    sim.run(4.0);
    assert_near(sim.position(lift).y, 4.0, 0.05);
}

#[test]
fn moving_a_door_moves_its_hinge() {
    let (mut sim, _) = Simulation::new();
    let door = spawn_door(&mut sim, door((-100.0, 100.0), None));
    sim.step();
    let new = Vec3::new(8.0, 1.0, 3.0);
    sim.world.get_mut::<Transform>(door).unwrap().translation = new;
    sim.run(1.0);
    assert_near(sim.position(door).distance(new), 0.0, 0.01);
    assert_near(angle(&sim, door), 0.0, 0.1);
}

#[test]
fn an_open_door_that_was_saved_still_knows_where_it_closes() {
    let (mut sim, _) = Simulation::new();
    let door = spawn_door(&mut sim, door((-100.0, 100.0), None));
    sim.step();
    sim.physics
        .apply_impulse_at(door, Vec3::Z * 60.0, Vec3::new(1.0, 1.0, 0.0));
    sim.run(0.8);
    let open = angle(&sim, door);
    assert!(open.abs() > 10.0);
    let saved = sim.world.get::<Joint>(door).unwrap().clone();
    let place = *sim.world.get::<Transform>(door).unwrap();

    let (mut other, _) = Simulation::new();
    let copy = spawn_door(&mut other, saved.clone());
    *other.world.get_mut::<Transform>(copy).unwrap() = place;
    other.step();
    assert_near(angle(&other, copy), open, 0.5);

    // Changing a door while it is open does not change where it closes either.
    let changed = Joint {
        rest: None,
        motor: Some(Motor::to_position(0.0, 200.0)),
        ..saved
    };
    sim.world.insert(door, changed).unwrap();
    sim.run(4.0);
    assert_near(angle(&sim, door), 0.0, 1.0);
    assert_near(
        sim.position(door).distance(Vec3::new(0.5, 1.0, 0.0)),
        0.0,
        0.02,
    );
}

#[test]
fn joints_hold_on_to_moving_parents() {
    let (mut sim, _) = Simulation::new();
    let cart = sim.spawn(Vec3::Y * 3.0, cube(0.5), RigidBody::kinematic());
    let lamp = sim.spawn(Vec3::Y * 2.0, weight(2.0), RigidBody::dynamic());
    attach(&mut sim.world, lamp, cart).unwrap();
    let joint = Joint {
        at: Vec3::Y * 0.7,
        ..Joint::new(JointKind::Ball)
    };
    // The scale of children and parents does not matter for the weight, only for places.
    sim.world.insert(lamp, joint).unwrap();
    for _ in 0..120 {
        sim.world.get_mut::<Transform>(cart).unwrap().translation.x += DT;
        sim.step();
    }
    let place = crate::hierarchy::world_transform(&sim.world, lamp).unwrap();
    assert_near(place.translation.x, 2.0, 0.6);
    let top = (place * Transform::from_translation(Vec3::Y * 0.7)).translation;
    assert_near(top.distance(Vec3::new(2.0, 2.7, 0.0)), 0.0, 0.06);
}

#[test]
fn chains_find_their_links_by_name() {
    let (mut sim, _) = Simulation::new();
    // Two of them, whose links have the same names.
    let mut ends = Vec::new();
    for x in [0.0, 5.0] {
        let group = sim.world.spawn(Transform::from_translation(Vec3::X * x));
        for i in 0..5 {
            let place = Vec3::new(0.0, 5.0 - 0.3 * i as f32, 0.0);
            let link = sim.spawn(place, weight(1.0), RigidBody::dynamic());
            let to = match i {
                0 => Anchor::Parent,
                _ => Anchor::Named(format!("link {}", i - 1)),
            };
            let joint = Joint {
                to,
                at: Vec3::Y * 0.15,
                ..Joint::new(JointKind::Ball)
            };
            let name = Name(format!("link {i}"));
            let parts = (joint, name, crate::hierarchy::Parent(group));
            sim.world.insert(link, parts).unwrap();
            if i == 4 {
                ends.push((link, x));
            }
        }
    }
    sim.run(2.0);
    for (link, x) in ends {
        let place = crate::hierarchy::world_transform(&sim.world, link).unwrap();
        let expected = Vec3::new(x, 5.0 - 1.2, 0.0);
        assert_near(place.translation.distance(expected), 0.0, 0.05);
    }
}

#[test]
fn joints_break_if_they_hold_too_much() {
    let (mut sim, _) = Simulation::new();
    let hang = |sim: &mut Simulation, x: f32, strength: f32| {
        let thing = sim.spawn(Vec3::new(x, 3.0, 0.0), weight(10.0), RigidBody::dynamic());
        let joint = Joint {
            strength,
            ..Joint::new(JointKind::Fixed)
        };
        sim.world.insert(thing, joint).unwrap();
        thing
    };
    // It takes 98 N.
    let strong = hang(&mut sim, 0.0, 110.0);
    let weak = hang(&mut sim, 2.0, 85.0);
    let mut broken = Vec::new();
    for _ in 0..90 {
        sim.step();
        broken.extend(sim.physics.broken());
    }
    assert_eq!(broken, [weak]);
    assert!(sim.world.get::<Joint>(weak).is_none());
    assert_near(sim.position(strong).y, 3.0, 0.01);
    assert_near(sim.position(weak).y, 0.1, 0.05);
}

#[test]
fn removing_a_joint_or_its_other_end_lets_go() {
    let (mut sim, _) = Simulation::new();
    let post = |sim: &mut Simulation, x: f32| {
        let place = Transform::from_translation(Vec3::new(x, 5.0, 0.0));
        sim.world.spawn((place, cube(0.2)))
    };
    let mut things = Vec::new();
    for x in [0.0, 3.0, 6.0] {
        let post = post(&mut sim, x);
        let thing = sim.spawn(Vec3::new(x, 4.0, 0.0), weight(5.0), RigidBody::dynamic());
        let joint = Joint {
            to: Anchor::Entity(post),
            ..Joint::new(JointKind::Fixed)
        };
        sim.world.insert(thing, joint).unwrap();
        things.push((post, thing));
    }
    // Long enough to fall asleep.
    sim.run(4.0);
    assert!(things.iter().all(|(_, t)| sim.position(*t).y > 3.99));
    sim.world.remove::<Joint>(things[0].1);
    sim.world.despawn(things[1].0).unwrap();
    sim.run(2.0);
    let heights = things.iter().map(|(_, thing)| sim.position(*thing).y);
    let fell: Vec<_> = heights.map(|y| y < 0.2).collect();
    assert_eq!(fell, [true, true, false]);
}

#[test]
fn ropes_hold_any_weight_without_stretching() {
    let (mut sim, _) = Simulation::new();
    for (i, kilograms) in [0.5, 20.0, 400.0].into_iter().enumerate() {
        let x = 4.0 * i as f32;
        let start = Vec3::new(x + 1.5, 5.0, 0.0);
        let thing = sim.spawn(start, weight(kilograms), RigidBody::dynamic());
        sim.world.insert(thing, rope_to(x, 5.0)).unwrap();
        for _ in 0..300 {
            sim.step();
            let distance = sim.position(thing).distance(Vec3::new(x, 5.0, 0.0));
            assert!(distance < 1.53, "{kilograms} kg: {distance}");
        }
        let [points] = &sim.physics.ropes.points(thing)[..] else {
            panic!("it is in one piece");
        };
        assert_near(length(points), 1.5, 0.1);
        assert_near(points[0].distance(sim.position(thing)), 0.0, 0.03);
        assert_near(
            points[points.len() - 1].distance(Vec3::new(x, 5.0, 0.0)),
            0.0,
            0.01,
        );
        // Below what it is tied to.
        sim.world
            .get_mut::<RigidBody>(thing)
            .unwrap()
            .linear_damping = 3.0;
        sim.run(5.0);
        assert_near(sim.position(thing).y, 3.5, 0.05);
        // It is straight, without a bend where its own weight collects.
        let points = &sim.physics.ropes.points(thing)[0];
        let aside = points
            .iter()
            .map(|p| (*p - Vec3::X * x).with_y(0.0).length());
        assert!(aside.fold(0.0, f32::max) < 0.04, "{points:?}");
    }
}

#[test]
fn ropes_that_are_too_long_hang_down() {
    let (mut sim, _) = Simulation::new();
    let place = Transform::from_translation(Vec3::new(0.0, 4.0, 0.0));
    let rope = Rope {
        length: Some(3.0),
        ..rope_to(2.0, 4.0)
    };
    // Nothing here is solid.
    let pole = sim.world.spawn((place, rope));
    sim.run(3.0);
    let points = sim.physics.ropes.points(pole).remove(0);
    let lowest = points.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
    // The solution for a chain is 1 m.
    assert_near(4.0 - lowest, 1.0, 0.08);
    assert_near(length(&points), 3.0, 0.1);

    // Moving the entity moves the end.
    sim.world.get_mut::<Transform>(pole).unwrap().translation.y = 4.5;
    sim.run(0.5);
    let points = sim.physics.ropes.points(pole).remove(0);
    assert_near(points[0].distance(Vec3::new(0.0, 4.5, 0.0)), 0.0, 0.01);
}

#[test]
fn ropes_lie_on_things() {
    let (mut sim, _) = Simulation::new();
    let place = Transform::from_translation(Vec3::Y * 0.5);
    sim.world.spawn((place, cube(1.0)));
    let place = Transform::from_translation(Vec3::new(-1.4, 1.6, 0.0));
    let rope = sim.world.spawn((place, rope_to(1.4, 1.6)));
    sim.run(0.5);
    // Taking away what it is tied to is the same as cutting it at both ends.
    let mut loose = rope_to(0.0, 0.0);
    loose.to = RopeEnd::Loose;
    loose.length = Some(1.0);
    sim.world.insert(rope, loose).unwrap();
    sim.world.get_mut::<Transform>(rope).unwrap().translation = Vec3::new(0.1, 2.5, 0.1);
    sim.run(0.5);
    assert!(sim.physics.cut_rope(rope, Vec3::new(0.1, 2.5, 0.1)));
    sim.run(4.0);
    let pieces = sim.physics.ropes.points(rope);
    let lowest = pieces.iter().flatten().map(|p| p.y);
    let lowest = lowest.fold(f32::INFINITY, f32::min);
    assert!(lowest > -0.02, "{lowest}");
    // None of it is inside the block.
    let inside = |p: &Vec3| p.y < 0.96 && p.x.abs() < 0.46 && p.z.abs() < 0.46;
    assert!(!pieces.iter().flatten().any(inside), "{pieces:?}");
}

#[test]
fn ropes_can_be_found_and_cut() {
    let (mut sim, _) = Simulation::new();
    let thing = sim.spawn(Vec3::Y * 3.0, weight(10.0), RigidBody::dynamic());
    sim.world.insert(thing, rope_to(0.0, 5.0)).unwrap();
    sim.run(0.5);
    let look = |sim: &Simulation, x: f32| {
        let from = Vec3::new(x, 4.0, 6.0);
        sim.physics.find_rope(from, Vec3::NEG_Z, 20.0, 0.01)
    };
    assert_eq!(look(&sim, 0.1), None);
    let hit = look(&sim, 0.0).unwrap();
    assert_eq!(hit.entity, thing);
    assert_near(hit.distance, 6.0, 0.02);
    assert_near(hit.point.distance(Vec3::Y * 4.0), 0.0, 0.02);
    // It is out of reach, and other rays do not see it at all.
    let from = Vec3::new(0.0, 4.0, 6.0);
    assert_eq!(sim.physics.find_rope(from, Vec3::NEG_Z, 5.0, 0.01), None);
    assert_eq!(sim.physics.raycast(from, Vec3::NEG_Z, 20.0), None);

    assert!(sim.physics.cut_rope(thing, hit.point));
    sim.run(2.0);
    assert_near(sim.position(thing).y, 0.1, 0.06);
    let pieces = sim.physics.ropes.points(thing);
    let mut lengths: Vec<_> = pieces.iter().map(|points| length(points)).collect();
    lengths.sort_by(f32::total_cmp);
    assert_eq!(lengths.len(), 2);
    assert_near(lengths[0], 1.0, 0.08);
    assert_near(lengths[1], 1.0, 0.08);
    // The component only describes what the thing still has, so that saving the game and
    // loading it does not pull it up again.
    let rope = sim.world.get::<Rope>(thing).unwrap().clone();
    assert_eq!(rope.to, RopeEnd::Loose);
    assert_near(rope.length.unwrap(), 1.0, 0.08);
    // The other piece still hangs at the top.
    let top = Vec3::Y * 5.0;
    let distances = pieces.iter().flatten().map(|p| p.distance(top));
    assert_near(distances.fold(f32::INFINITY, f32::min), 0.0, 0.01);

    sim.world.remove::<Rope>(thing);
    sim.step();
    assert!(!sim.physics.cut_rope(thing, hit.point));
    assert_eq!(look(&sim, 0.0), None);
}

#[test]
fn ropes_tear_and_let_go_of_what_disappears() {
    let (mut sim, _) = Simulation::new();
    let hang = |sim: &mut Simulation, x: f32, strength: f32| {
        let thing = sim.spawn(Vec3::new(x, 3.0, 0.0), weight(10.0), RigidBody::dynamic());
        let rope = Rope {
            strength,
            ..rope_to(x, 5.0)
        };
        sim.world.insert(thing, rope).unwrap();
        thing
    };
    let strong = hang(&mut sim, 0.0, 130.0);
    let weak = hang(&mut sim, 2.0, 80.0);
    // Between two things, one of which goes away.
    let post = Transform::from_translation(Vec3::new(5.0, 5.0, 0.0));
    let post = sim.world.spawn((post, cube(0.2)));
    let tied = sim.spawn(Vec3::new(5.0, 3.0, 0.0), weight(10.0), RigidBody::dynamic());
    let to = RopeEnd::Body {
        to: Anchor::Entity(post),
        at: Vec3::ZERO,
    };
    sim.world.insert(tied, Rope::new(to)).unwrap();
    let mut broken = Vec::new();
    for _ in 0..90 {
        sim.step();
        broken.extend(sim.physics.broken());
    }
    assert_eq!(broken, [weak]);
    assert_near(sim.position(strong).y, 3.0, 0.03);
    assert_near(sim.position(weak).y, 0.1, 0.06);
    assert_near(sim.position(tied).y, 3.0, 0.03);

    sim.world.despawn(post).unwrap();
    sim.run(1.5);
    assert_near(sim.position(tied).y, 0.1, 0.06);
    // The rope is still tied to the other one.
    assert_near(length(&sim.physics.ropes.points(tied)[0]), 2.0, 0.1);
}

#[test]
fn the_same_ropes_and_joints_give_the_same_result() {
    let run = || {
        let (mut sim, _) = Simulation::new();
        let mut things = Vec::new();
        for i in 0..6 {
            let x = i as f32 * 0.4;
            let start = Vec3::new(x + 1.0, 3.0, 0.1);
            let thing = sim.spawn(start, weight(3.0), RigidBody::dynamic());
            sim.world.insert(thing, rope_to(x, 4.0)).unwrap();
            things.push(thing);
        }
        sim.run(2.0);
        things.iter().map(|t| sim.position(*t)).collect::<Vec<_>>()
    };
    assert_eq!(run(), run());
}

#[test]
fn what_makes_no_sense_is_left_out() {
    let (mut sim, floor) = Simulation::new();
    let thing = sim.spawn(Vec3::Y, weight(1.0), RigidBody::dynamic());
    let unknown = Joint {
        to: Anchor::Named("nobody".into()),
        ..Joint::new(JointKind::Fixed)
    };
    let no_axis = Joint::new(JointKind::Hinge {
        axis: Vec3::ZERO,
        range: (0.0, 1.0),
    });
    let itself = Joint {
        to: Anchor::Entity(thing),
        ..Joint::new(JointKind::Ball)
    };
    for joint in [unknown, no_axis, itself] {
        sim.world.insert(thing, joint).unwrap();
        sim.run(0.2);
    }
    let endless = Rope {
        length: Some(f32::INFINITY),
        ..rope_to(0.0, 5.0)
    };
    for rope in [Rope::new(RopeEnd::Loose), endless] {
        sim.world.insert(thing, rope).unwrap();
        sim.run(0.2);
    }
    sim.run(1.0);
    assert_near(sim.position(thing).y, 0.1, 0.02);
    assert!(sim.world.get::<Transform>(floor).is_some());
}

#[test]
fn the_tube_of_a_rope_follows_its_points_and_faces_outward() {
    let points: Vec<_> = (0..9)
        .map(|i| {
            let t = i as f32 * 0.4;
            Vec3::new(t.cos(), t * 0.2, t.sin())
        })
        .collect();
    let mesh = rope_tube(points.len());
    let bones = rope_bones(&points, 0.05);
    let place = |i: u32| {
        let bone = bones[usize::from(mesh.skin[i as usize].bones[0])];
        bone.transform_point3(mesh.vertices[i as usize].position)
    };
    let normal = |i: u32| {
        let bone = bones[usize::from(mesh.skin[i as usize].bones[0])];
        bone.transform_vector3(mesh.vertices[i as usize].normal)
    };
    let nearest = |p: Vec3| {
        let distances = points.windows(2).map(|s| {
            let along = s[1] - s[0];
            let t = ((p - s[0]).dot(along) / along.length_squared()).clamp(0.0, 1.0);
            p.distance(s[0] + along * t)
        });
        distances.fold(f32::INFINITY, f32::min)
    };
    for i in 0..mesh.vertices.len() as u32 {
        assert!(nearest(place(i)) < 0.075, "{}", nearest(place(i)));
    }
    let ends = mesh.vertices.len() as u32 - 2;
    for triangle in mesh.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|i| place(triangle[i]));
        let facing = (b - a).cross(c - a);
        assert!(facing.length() > 1e-7);
        let expected = match triangle[0] >= ends {
            true => normal(triangle[0]),
            false => normal(triangle[0]) + normal(triangle[1]) + normal(triangle[2]),
        };
        assert!(facing.dot(expected) > 0.0);
    }
}
#[test]
fn ropes_are_straight_and_as_long_as_they_should_be() {
    for length_of_it in [0.5, 2.0, 5.0] {
        let (mut sim, _) = Simulation::new();
        // A swing, and a rope that nothing holds at the bottom.
        let seat = Collider::cuboid(Vec3::new(0.6, 0.05, 0.25));
        let seat = sim.spawn(Vec3::Y * (8.0 - length_of_it), seat, RigidBody::dynamic());
        let ropes = [-0.27, 0.27, 2.0].map(|x| {
            let to = match x {
                2.0 => RopeEnd::Loose,
                _ => RopeEnd::Body {
                    to: Anchor::Entity(seat),
                    at: Vec3::X * x,
                },
            };
            let rope = Rope {
                length: Some(length_of_it),
                ..Rope::new(to)
            };
            let place = Transform::from_translation(Vec3::new(x, 8.0, 0.0));
            (x, sim.world.spawn((place, rope)))
        });
        sim.run(5.0);
        for (x, rope) in ropes {
            let points = &sim.physics.ropes.points(rope)[0];
            assert_near(length(points), length_of_it, 0.012 * length_of_it);
            let aside = points.iter().map(|p| p.with_y(0.0).distance(Vec3::X * x));
            let aside = aside.fold(0.0, f32::max);
            assert!(aside < 0.01, "{aside} at {length_of_it} m");
        }
    }
}

#[test]
fn ropes_come_to_rest_below_a_ceiling() {
    let (mut sim, _) = Simulation::new();
    let ceiling = Transform::from_translation(Vec3::Y * 2.9);
    let shape = Collider::cuboid(Vec3::new(6.0, 0.2, 6.0));
    sim.world.spawn((ceiling, shape));
    let ball = Collider {
        density: 400.0,
        ..Collider::new(Shape::Sphere { radius: 0.1 })
    };
    let body = RigidBody {
        angular_damping: 1.0,
        linear_damping: 0.5,
        ..RigidBody::dynamic()
    };
    let lamp = sim.spawn(Vec3::new(0.05, 2.2, 0.0), ball, body);
    let rope = Rope {
        at: Vec3::Y * 0.1,
        // Exactly where the ceiling begins.
        ..rope_to(0.0, 2.8)
    };
    sim.world.insert(lamp, rope).unwrap();
    sim.run(8.0);
    let before = sim.physics.ropes.points(lamp).remove(0);
    // The simulation stops things that hardly move, so it may not be exactly in the middle.
    assert!(before.iter().all(|p| p.with_y(0.0).length() < 0.02));
    sim.run(1.0);
    let after = sim.physics.ropes.points(lamp).remove(0);
    let moved = before.iter().zip(&after).map(|(a, b)| a.distance(*b));
    assert!(moved.fold(0.0, f32::max) < 1e-3);
    // The length was filled in, so that saving the game while it swings does not change it.
    let length = sim.world.get::<Rope>(lamp).unwrap().length;
    assert_near(length.unwrap(), 0.5025, 0.001);
}
