use super::*;
use crate::physics::{Collider, Geometry, RigidBody, Shape};

const DT: f32 = 1.0 / 60.0;

struct Simulation {
    world: World,
    physics: Physics,
    navigation: Navigation,
}

impl Simulation {
    /// A floor at height 0.
    fn new() -> Self {
        let mut world = World::new();
        world.spawn((Transform::default(), Collider::new(Shape::HalfSpace)));
        Self {
            world,
            physics: Physics::new(),
            navigation: Navigation::default(),
        }
    }

    /// A box that stands still, from one corner to the other.
    fn wall(&mut self, from: Vec3, to: Vec3) -> Entity {
        let place = Transform::from_translation((from + to) / 2.0);
        self.world.spawn((place, Collider::cuboid(to - from)))
    }

    fn person(&mut self, place: Vec3) -> Entity {
        self.world.spawn((
            Transform::from_translation(place),
            CharacterController::default(),
            Navigator::new(3.0),
        ))
    }

    fn send(&mut self, person: Entity, goal: Vec3) {
        self.world.get_mut::<Navigator>(person).unwrap().go_to(goal);
    }

    fn state(&self, person: Entity) -> NavigatorState {
        self.world.get::<Navigator>(person).unwrap().state()
    }

    fn place(&self, entity: Entity) -> Vec3 {
        self.world.get::<Transform>(entity).unwrap().translation
    }

    fn step(&mut self) {
        self.navigation.step(&self.world, &self.physics, DT);
        self.physics.step(&mut self.world, DT);
    }

    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds / DT).round() as u32 {
            self.step();
        }
    }

    /// Returns how long it took.
    #[track_caller]
    fn run_until_arrival(&mut self, person: Entity, limit: f32) -> f32 {
        let mut seconds = 0.0;
        while self.state(person) != NavigatorState::Arrived {
            self.step();
            seconds += DT;
            let (state, place) = (self.state(person), self.place(person));
            assert!(seconds < limit, "{state:?} at {place}");
        }
        seconds
    }

    fn can_stand(&self, x: f32, z: f32) -> bool {
        self.navigation.nearest(Vec3::new(x, 0.0, z), 0.0).is_some()
    }

    fn prepare(&mut self, radius: f32) {
        self.step();
        self.navigation.prepare(Vec3::ZERO, radius);
        self.step();
        self.step();
    }
}

#[test]
fn people_walk_around_a_wall_and_stop_at_their_destination() {
    let mut sim = Simulation::new();
    sim.wall(Vec3::new(2.0, 0.0, -3.0), Vec3::new(2.2, 2.5, 3.0));
    let person = sim.person(Vec3::ZERO);
    assert_eq!(sim.state(person), NavigatorState::Idle);
    let goal = Vec3::new(4.0, 0.0, 0.0);
    sim.send(person, goal);
    assert_eq!(sim.state(person), NavigatorState::Searching);
    let seconds = sim.run_until_arrival(person, 8.0);
    assert!(seconds > 2.0, "{seconds}");
    assert!(sim.place(person).distance(goal) < 0.15);
    sim.run(0.5);
    let controller = sim.world.get::<CharacterController>(person).unwrap();
    assert_eq!(controller.movement, Vec3::ZERO);
    assert!(controller.velocity().length() < 0.01);
}

#[test]
fn people_stand_only_where_there_is_room() {
    let mut sim = Simulation::new();
    // A table with thin legs, a low box, something that hangs high, and one that does not.
    sim.wall(Vec3::new(-1.0, 0.7, -1.0), Vec3::new(1.0, 0.8, 1.0));
    sim.wall(Vec3::new(3.0, 0.0, -1.0), Vec3::new(4.0, 0.2, 1.0));
    sim.wall(Vec3::new(-6.0, 1.9, -1.0), Vec3::new(-4.0, 2.0, 1.0));
    sim.wall(Vec3::new(-1.0, 1.5, 3.0), Vec3::new(1.0, 2.0, 5.0));
    let ball = (
        Transform::from_translation(Vec3::new(-3.0, 0.1, -3.0)),
        Collider::sphere(0.1),
    );
    sim.world.spawn((ball, RigidBody::dynamic()));
    sim.prepare(9.0);
    let height = |x, z| {
        let place = sim.navigation.nearest(Vec3::new(x, 0.0, z), 0.5);
        place.filter(|place| (place.x - x).abs() + (place.z - z).abs() < 0.3)
    };
    assert_eq!(height(0.0, 0.0), None);
    assert_eq!(height(1.2, 0.0), None);
    assert!(height(1.6, 0.0).is_some());
    assert!((height(3.5, 0.0).unwrap().y - 0.2).abs() < 1e-3);
    assert!(height(-5.0, 0.0).unwrap().y.abs() < 1e-3);
    assert_eq!(height(0.0, 4.0), None);
    // Small things are pushed aside.
    assert!(sim.can_stand(-3.0, -3.0));
}

#[test]
fn people_climb_stairs_and_ramps() {
    let mut sim = Simulation::new();
    for step in 0..8 {
        let x = 2.0 + 0.3 * step as f32;
        let top = 0.2 * (step + 1) as f32;
        sim.wall(Vec3::new(x, 0.0, -1.0), Vec3::new(x + 0.3, top, 1.0));
    }
    sim.wall(Vec3::new(4.4, 1.4, -1.0), Vec3::new(8.0, 1.6, 1.0));
    let person = sim.person(Vec3::ZERO);
    let top = Vec3::new(7.0, 1.6, 0.0);
    sim.send(person, top);
    sim.run_until_arrival(person, 8.0);
    assert!(sim.place(person).distance(top) < 0.2);

    // Down again, and under the platform.
    let below = Vec3::new(7.0, 0.0, 0.0);
    sim.send(person, below);
    // It is only 1.4 meters high there.
    sim.run(12.0);
    assert_eq!(sim.state(person), NavigatorState::Blocked);
    assert!(sim.place(person).y < 0.1);
}

#[test]
fn slopes_are_only_climbed_if_they_are_not_too_steep() {
    for (angle, climbs) in [(25.0f32, true), (60.0, false)] {
        let mut sim = Simulation::new();
        let ramp = Transform {
            translation: Vec3::new(5.0, 0.0, 0.0),
            rotation: glam::Quat::from_rotation_z(angle.to_radians()),
            ..Default::default()
        };
        let shape = Collider::cuboid(Vec3::new(6.0, 0.2, 3.0));
        sim.world.spawn((ramp, shape));
        sim.prepare(12.0);
        let up = Vec3::new(1.5, 1.5 * angle.to_radians().tan() + 0.1, 0.0);
        let path = sim.navigation.find_path(Vec3::ZERO, ramp.translation + up);
        assert_eq!(path.unwrap().complete, climbs, "{angle}");
    }
}

#[test]
fn meshes_can_have_several_floors() {
    let mut sim = Simulation::new();
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for height in [3.0, 6.0] {
        let first = positions.len() as u32;
        let corners = [(-2.0, -2.0), (-2.0, 2.0), (2.0, 2.0), (2.0, -2.0)];
        positions.extend(corners.map(|(x, z)| Vec3::new(x, height, z)));
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
    let shape = Shape::Mesh(Geometry::new(positions, indices));
    sim.world
        .spawn((Transform::default(), Collider::new(shape)));
    sim.prepare(4.0);
    for height in [0.0, 3.0, 6.0] {
        let place = sim.navigation.nearest(Vec3::new(0.1, height, 0.1), 0.2);
        assert!((place.unwrap().y - height).abs() < 0.01);
    }
    assert_eq!(sim.navigation.nearest(Vec3::Y * 4.5, 1.0), None);
}

#[test]
fn paths_change_when_something_is_put_in_the_way_or_taken_away() {
    let mut sim = Simulation::new();
    // A wall with two doors, one of which is much closer.
    sim.wall(Vec3::new(3.0, 0.0, -1.0), Vec3::new(3.2, 2.5, 6.0));
    sim.wall(Vec3::new(3.0, 0.0, -20.0), Vec3::new(3.2, 2.5, -2.2));
    sim.wall(Vec3::new(3.0, 0.0, 7.2), Vec3::new(3.2, 2.5, 20.0));
    let person = sim.person(Vec3::ZERO);
    let goal = Vec3::new(6.0, 0.0, 0.0);
    sim.run(1.5);
    sim.send(person, goal);
    sim.run(0.3);
    let door = sim.wall(Vec3::new(3.0, 0.0, -2.2), Vec3::new(3.2, 2.5, -1.0));
    let mut farthest = 0.0f32;
    let mut seconds = 0.0;
    while sim.state(person) != NavigatorState::Arrived {
        sim.step();
        seconds += DT;
        farthest = farthest.max(sim.place(person).z);
        assert!(seconds < 12.0, "{}", sim.place(person));
    }
    assert!(farthest > 6.0, "{farthest}");

    sim.world.despawn(door).unwrap();
    sim.run(1.5);
    sim.send(person, Vec3::ZERO);
    let seconds = sim.run_until_arrival(person, 5.0);
    assert!(seconds < 3.0, "{seconds}");
}

#[test]
fn only_things_at_rest_are_in_the_way() {
    let mut sim = Simulation::new();
    let place = Transform::from_translation(Vec3::new(2.0, 8.0, 0.0));
    let shape = Collider::cuboid(Vec3::splat(1.0));
    let crate_ = sim.world.spawn((place, shape, RigidBody::dynamic()));
    let person = sim.person(Vec3::ZERO);
    sim.run(0.8);
    assert!(sim.can_stand(2.0, 0.0));
    sim.run(2.5);
    assert!(sim.place(crate_).y < 0.6);
    assert!(!sim.can_stand(2.0, 0.0));
    sim.world
        .get_mut::<Transform>(crate_)
        .unwrap()
        .translation
        .x = 9.0;
    sim.run(1.5);
    assert!(sim.can_stand(2.0, 0.0));
    assert!(!sim.can_stand(9.0, 0.0));
    assert_eq!(sim.state(person), NavigatorState::Idle);
}

#[test]
fn people_walk_past_each_other() {
    let mut sim = Simulation::new();
    let first = sim.person(Vec3::new(-4.0, 0.0, 0.0));
    let second = sim.person(Vec3::new(4.0, 0.0, 0.0));
    let third = sim.person(Vec3::new(0.0, 0.0, 2.0));
    sim.run(2.0);
    sim.send(first, Vec3::new(4.0, 0.0, 0.0));
    sim.send(second, Vec3::new(-4.0, 0.0, 0.0));
    let mut closest = f32::INFINITY;
    for _ in 0..240 {
        sim.step();
        closest = closest.min(sim.place(first).distance(sim.place(second)));
    }
    assert_eq!(sim.state(first), NavigatorState::Arrived);
    assert_eq!(sim.state(second), NavigatorState::Arrived);
    // Without touching, which would be 0.6.
    assert!(closest > 0.62, "{closest}");

    // Someone who stands in the way does not have to move.
    sim.send(first, Vec3::new(-4.0, 0.0, 4.0));
    sim.run_until_arrival(first, 6.0);
    assert!(sim.place(third).distance(Vec3::new(0.0, 0.0, 2.0)) < 0.05);
}

#[test]
fn someone_in_a_doorway_is_waited_for_or_avoided() {
    let mut sim = Simulation::new();
    sim.wall(Vec3::new(3.0, 0.0, -30.0), Vec3::new(3.2, 2.5, -0.5));
    sim.wall(Vec3::new(3.0, 0.0, 0.5), Vec3::new(3.2, 2.5, 30.0));
    let person = sim.person(Vec3::ZERO);
    let guard = sim.person(Vec3::new(3.1, 0.0, 0.0));
    sim.run(1.5);
    sim.send(person, Vec3::new(6.0, 0.0, 0.0));
    sim.run(2.0);
    assert!(sim.place(person).x < 2.7);
    assert!(sim.place(guard).distance(Vec3::new(3.1, 0.0, 0.0)) < 0.1);
    sim.send(guard, Vec3::new(5.0, 0.0, 3.0));
    sim.run_until_arrival(person, 6.0);
}

#[test]
fn unreachable_places_are_approached_and_reported() {
    let mut sim = Simulation::new();
    for turn in 0..4 {
        let turn = glam::Quat::from_rotation_y(turn as f32 * std::f32::consts::FRAC_PI_2);
        let (a, b) = (Vec3::new(-2.0, 0.0, 1.9), Vec3::new(2.0, 2.5, 2.1));
        let (a, b) = (turn * a, turn * b);
        sim.wall(a.min(b), a.max(b));
    }
    let person = sim.person(Vec3::new(8.0, 0.0, 0.0));
    sim.send(person, Vec3::ZERO);
    sim.run(6.0);
    assert_eq!(sim.state(person), NavigatorState::Blocked);
    assert!(sim.place(person).length() < 3.2, "{}", sim.place(person));
    // It can be told to do something else.
    sim.send(person, Vec3::new(6.0, 0.0, 6.0));
    sim.run_until_arrival(person, 5.0);
}

#[test]
fn stopping_ends_the_walk_at_once() {
    let mut sim = Simulation::new();
    let person = sim.person(Vec3::ZERO);
    sim.send(person, Vec3::X * 10.0);
    sim.run(2.0);
    sim.world.get_mut::<Navigator>(person).unwrap().stop();
    sim.run(0.5);
    let place = sim.place(person);
    assert!(place.x > 2.0 && place.x < 8.0);
    sim.run(0.5);
    assert!(sim.place(person).distance(place) < 1e-3);

    // Afterwards, the game can move it.
    let mut controller = sim.world.get_mut::<CharacterController>(person).unwrap();
    controller.movement = Vec3::Z;
    drop(controller);
    sim.run(1.0);
    assert!(sim.place(person).z > 0.8);
}

#[test]
fn different_shapes_with_the_same_bounds_are_noticed() {
    let mut sim = Simulation::new();
    // A solid block, and one with a hole, both as large.
    let frame = |hole: f32| {
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        for (from, to) in [(-3.0, -hole), (hole, 3.0)] {
            let first = positions.len() as u32;
            let corners = [(from, 0.0), (to, 0.0), (to, 2.5), (from, 2.5)];
            positions.extend(corners.map(|(x, y)| Vec3::new(x, y, 0.0)));
            indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
        Shape::Mesh(Geometry::new(positions, indices))
    };
    let place = Transform::from_translation(Vec3::new(0.0, 0.0, 1.0));
    let wall = sim.world.spawn((place, Collider::new(frame(0.0))));
    sim.person(Vec3::ZERO);
    sim.run(1.5);
    let to = Vec3::Z * 2.0;
    assert!(!sim.navigation.can_walk(Vec3::ZERO, to));
    sim.world.get_mut::<Collider>(wall).unwrap().shape = frame(1.0);
    sim.run(1.5);
    assert!(sim.navigation.can_walk(Vec3::ZERO, to));
}

#[test]
fn preparing_sees_what_was_just_loaded() {
    let mut sim = Simulation::new();
    sim.prepare(6.0);
    assert!(sim.can_stand(2.0, 0.0));
    sim.wall(Vec3::new(1.0, 0.0, -1.0), Vec3::new(3.0, 2.0, 1.0));
    sim.navigation.prepare(Vec3::ZERO, 6.0);
    sim.step();
    sim.step();
    assert!(!sim.can_stand(2.0, 0.0));
    assert!(sim.can_stand(-2.0, 0.0));
}

#[test]
fn people_walk_through_doors() {
    use crate::physics::{Joint, JointKind, Motor};

    let mut sim = Simulation::new();
    // A long wall with a gap, and a door in it that closes on its own.
    sim.wall(Vec3::new(3.0, 0.0, -40.0), Vec3::new(3.2, 2.5, -0.6));
    sim.wall(Vec3::new(3.0, 0.0, 0.6), Vec3::new(3.2, 2.5, 40.0));
    let panel = Collider {
        offset: Vec3::new(0.0, 1.05, 0.57),
        density: 220.0,
        ..Collider::cuboid(Vec3::new(0.05, 2.0, 1.14))
    };
    let joint = Joint {
        motor: Some(Motor::to_position(0.0, 25.0)),
        ..Joint::new(JointKind::Hinge {
            axis: Vec3::Y,
            range: (-105.0, 105.0),
        })
    };
    let place = Transform::from_translation(Vec3::new(3.1, 0.0, -0.57));
    let door = (place, panel, RigidBody::dynamic(), joint);
    let door = sim.world.spawn(door);
    let person = sim.person(Vec3::ZERO);
    sim.prepare(8.0);
    for goal in [Vec3::new(6.0, 0.0, 0.0), Vec3::ZERO] {
        sim.send(person, goal);
        sim.run_until_arrival(person, 6.0);
    }
    sim.run(4.0);
    let angle = sim.physics.joint_position(door).unwrap();
    assert!(angle.abs() < 3.0, "{angle}");
}
