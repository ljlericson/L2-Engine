use super::*;
use crate::physics::{Collider, Physics, RigidBody, Shape, Velocity};

const DT: f32 = 1.0 / 60.0;

struct Simulation {
    physics: Physics,
    world: World,
    player: Entity,
}

impl Simulation {
    /// Someone who stands on a floor at height 0.
    fn new() -> Self {
        let mut world = World::new();
        world.spawn((Transform::default(), Collider::new(Shape::HalfSpace)));
        let player = world.spawn((Transform::default(), CharacterController::default()));
        let mut sim = Self {
            physics: Physics::new(),
            world,
            player,
        };
        sim.run(0.2);
        sim
    }

    /// A box that stands still, from one corner to the other.
    fn wall(&mut self, from: Vec3, to: Vec3) -> Entity {
        let place = Transform::from_translation((from + to) / 2.0);
        self.world.spawn((place, Collider::cuboid(to - from)))
    }

    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds / DT).round() as u32 {
            self.physics.step(&mut self.world, DT);
        }
    }

    fn walk(&mut self, movement: Vec3, seconds: f32) {
        self.player(|player| player.movement = movement);
        self.run(seconds);
    }

    fn player<T>(&mut self, change: impl FnOnce(&mut CharacterController) -> T) -> T {
        let mut player = self.world.get_mut::<CharacterController>(self.player);
        change(player.as_mut().unwrap())
    }

    fn feet(&self) -> Vec3 {
        self.world
            .get::<Transform>(self.player)
            .unwrap()
            .translation
    }
}

#[track_caller]
fn assert_near(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected} ± {tolerance}, got {actual}"
    );
}

#[test]
fn characters_walk_as_fast_as_they_are_told() {
    let mut sim = Simulation::new();
    assert!(sim.player(|player| player.is_grounded()));
    assert_near(sim.feet().y, 0.0, 0.005);
    sim.walk(Vec3::X * 3.0, 0.5);
    let start = sim.feet().x;
    sim.run(1.0);
    assert_near(sim.feet().x - start, 3.0, 0.02);
    assert_near(sim.feet().y, 0.0, 0.005);
    sim.walk(Vec3::ZERO, 0.3);
    assert!(sim.player(|player| player.velocity()).length() < 0.01);
}

#[test]
fn characters_slide_along_walls_but_do_not_enter_them() {
    let mut sim = Simulation::new();
    sim.wall(Vec3::new(1.0, 0.0, -20.0), Vec3::new(1.1, 3.0, 20.0));
    sim.walk(Vec3::new(3.0, 0.0, 3.0), 2.0);
    assert_near(sim.feet().x, 0.7, 0.03);
    assert!(sim.feet().z > 4.0, "{}", sim.feet());
}

#[test]
fn characters_climb_steps_that_are_not_too_high() {
    for (step, climbs) in [(0.2, true), (0.32, true), (0.6, false)] {
        let mut sim = Simulation::new();
        for i in 0..4 {
            let from = Vec3::new(1.0 + 0.6 * i as f32, 0.0, -2.0);
            let height = step * (i + 1) as f32;
            sim.wall(from, Vec3::new(10.0, height, 2.0));
        }
        sim.walk(Vec3::X * 2.0, 3.5);
        let height = if climbs { step * 4.0 } else { 0.0 };
        assert_near(sim.feet().y, height, 0.02);
        // The view does not jump along with the feet.
        assert_near(sim.player(|player| player.eye_height(1.0)), 1.68, 0.03);
    }
}

#[test]
fn eyes_glide_over_steps() {
    let mut sim = Simulation::new();
    sim.wall(Vec3::new(1.0, 0.0, -2.0), Vec3::new(9.0, 0.3, 2.0));
    sim.player(|player| player.movement = Vec3::X * 3.0);
    let mut last = 1.68;
    for _ in 0..60 {
        sim.run(DT);
        let eyes = sim.feet().y + sim.player(|player| player.eye_height(1.0));
        assert!((eyes - last).abs() < 0.08, "{last} to {eyes}");
        last = eyes;
    }
    assert_near(last, 1.98, 0.03);
}

#[test]
fn characters_climb_slopes_that_are_not_too_steep() {
    for (degrees, climbs) in [(30.0_f32, true), (65.0, false)] {
        let mut sim = Simulation::new();
        let angle = degrees.to_radians();
        let mut place = Transform::from_translation(Vec3::new(1.0, 0.0, 0.0));
        place.rotation = glam::Quat::from_rotation_z(angle);
        // Its top starts at the ground.
        place.translation += place.rotation * Vec3::new(10.0, -0.5, 0.0);
        let ramp = Collider::cuboid(Vec3::new(20.0, 1.0, 8.0));
        sim.world.spawn((place, ramp));
        sim.walk(Vec3::X * 2.0, 3.0);
        let height = sim.feet().y;
        assert!(if climbs { height > 1.5 } else { height < 0.3 }, "{height}");
        if climbs {
            // Without hopping on the way down.
            sim.player(|player| player.movement = Vec3::NEG_X * 2.0);
            sim.run(0.2);
            for _ in 0..60 {
                sim.run(DT);
                assert!(sim.player(|player| player.is_grounded()));
            }
            // And without sliding down while standing.
            sim.walk(Vec3::ZERO, 0.5);
            let height = sim.feet().y;
            sim.run(1.0);
            assert_near(sim.feet().y, height, 0.01);
        }
    }
}

#[test]
fn jumps_are_as_high_as_wanted() {
    let mut sim = Simulation::new();
    sim.player(|player| player.jump());
    let mut highest: f32 = 0.0;
    let mut landing: f32 = 0.0;
    for _ in 0..60 {
        sim.run(DT);
        highest = highest.max(sim.feet().y);
        landing = landing.max(sim.player(|player| player.landing_speed()));
    }
    assert_near(highest, 0.6, 0.06);
    assert_near(landing, (2.0_f32 * 9.81 * 0.6).sqrt(), 0.3);
    assert!(sim.player(|player| player.is_grounded()));

    // The ceiling is in the way.
    sim.wall(Vec3::new(-2.0, 2.0, -2.0), Vec3::new(2.0, 2.2, 2.0));
    sim.run(DT);
    sim.player(|player| player.jump());
    for _ in 0..60 {
        sim.run(DT);
        assert!(sim.feet().y < 0.21, "{}", sim.feet());
    }
}

#[test]
fn crouching_fits_under_things_and_ends_when_there_is_room() {
    let mut sim = Simulation::new();
    sim.wall(Vec3::new(1.0, 1.3, -2.0), Vec3::new(3.0, 3.0, 2.0));
    sim.walk(Vec3::X * 2.0, 1.0);
    assert!(sim.feet().x < 1.0);
    sim.player(|player| player.crouch = true);
    sim.run(0.8);
    assert_near(sim.player(|player| player.eye_height(1.0)), 1.03, 0.02);
    sim.player(|player| player.crouch = false);
    sim.run(0.2);
    assert!(sim.feet().x > 1.2);
    assert!(sim.player(|player| player.is_crouched()));
    sim.run(2.0);
    assert!(!sim.player(|player| player.is_crouched()));
    assert_near(sim.player(|player| player.eye_height(1.0)), 1.68, 0.02);
}

#[test]
fn characters_push_what_is_in_their_way() {
    let mut sim = Simulation::new();
    let mut spawn = |z: f32, density: f32| {
        let collider = Collider {
            density,
            ..Collider::cuboid(Vec3::splat(0.6))
        };
        let place = Transform::from_translation(Vec3::new(1.0, 0.3, z));
        sim.world
            .spawn((place, collider, RigidBody::dynamic(), Velocity::default()))
    };
    let light = spawn(0.0, 60.0);
    let heavy = spawn(3.0, 20_000.0);
    sim.walk(Vec3::X * 2.0, 1.5);
    let place = |sim: &Simulation, entity| sim.world.get::<Transform>(entity).unwrap().translation;
    assert!(place(&sim, light).x > 2.0, "{}", place(&sim, light));

    let mut feet = sim.world.get_mut::<Transform>(sim.player).unwrap();
    feet.translation = Vec3::Z * 3.0;
    drop(feet);
    sim.run(1.5);
    assert!(place(&sim, heavy).x < 1.2, "{}", place(&sim, heavy));
    assert!(sim.feet().x < 1.2);
}

#[test]
fn characters_ride_on_platforms() {
    let mut sim = Simulation::new();
    let place = Transform::from_translation(Vec3::new(0.0, -0.1, 0.0));
    let size = Collider::cuboid(Vec3::new(3.0, 0.4, 3.0));
    let platform = sim.world.spawn((place, size, RigidBody::kinematic()));
    sim.world
        .get_mut::<Transform>(sim.player)
        .unwrap()
        .translation
        .y = 0.15;
    sim.run(0.5);
    for velocity in [Vec3::X, Vec3::Y, Vec3::NEG_Y] {
        let start = sim.feet();
        for _ in 0..60 {
            let mut place = sim.world.get_mut::<Transform>(platform).unwrap();
            place.translation += velocity * DT;
            drop(place);
            sim.run(DT);
        }
        let moved = sim.feet() - start;
        assert!(moved.distance(velocity) < 0.06, "{velocity}: {moved}");
        assert!(sim.player(|player| player.is_grounded()));
    }
}

#[test]
fn characters_are_solid_and_leave_nothing_behind() {
    let mut sim = Simulation::new();
    let from = Vec3::new(-3.0, 1.0, 0.0);
    let hit = sim.physics.raycast(from, Vec3::X, 9.0).unwrap();
    assert_eq!(hit.entity, sim.player);
    assert_near(hit.distance, 2.7, 0.01);

    // Teleporting works.
    sim.world
        .get_mut::<Transform>(sim.player)
        .unwrap()
        .translation = Vec3::Z * 9.0;
    sim.run(2.0 * DT);
    assert_eq!(sim.physics.raycast(from, Vec3::X, 9.0), None);
    let hit = sim.physics.raycast(from + Vec3::Z * 9.0, Vec3::X, 9.0);
    assert_eq!(hit.unwrap().entity, sim.player);

    sim.world.despawn(sim.player).unwrap();
    sim.run(2.0 * DT);
    assert_eq!(
        sim.physics.raycast(from + Vec3::Z * 9.0, Vec3::X, 9.0),
        None
    );
}

#[test]
fn senseless_characters_stay_where_they_are() {
    let mut sim = Simulation::new();
    sim.player(|player| player.radius = 0.0);
    sim.walk(Vec3::X, 0.5);
    assert_eq!(sim.feet().x, 0.0);
    sim.player(|player| player.radius = 0.3);
    sim.run(0.5);
    assert!(sim.feet().x > 0.3);
    sim.walk(Vec3::X * f32::NAN, 0.5);
    assert!(sim.feet().is_finite());
}
