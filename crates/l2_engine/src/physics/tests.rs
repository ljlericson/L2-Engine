use l2_render::{MeshData, SolidShape};

use super::*;

pub const DT: f32 = 1.0 / 60.0;

pub struct Simulation {
    pub physics: Physics,
    pub world: World,
}

impl Simulation {
    /// An empty world with a floor at height 0.
    pub fn new() -> (Self, Entity) {
        let mut world = World::new();
        let floor = world.spawn((Transform::default(), Collider::new(Shape::HalfSpace)));
        let physics = Physics::new();
        (Self { physics, world }, floor)
    }

    pub fn spawn(&mut self, position: Vec3, collider: Collider, body: RigidBody) -> Entity {
        let transform = Transform::from_translation(position);
        self.world
            .spawn((transform, collider, body, Velocity::default()))
    }

    pub fn step(&mut self) {
        self.physics.step(&mut self.world, DT);
    }

    /// Returns all collisions along the way.
    pub fn run(&mut self, seconds: f32) -> Vec<Collision> {
        let mut collisions = Vec::new();
        for _ in 0..(seconds / DT).round() as u32 {
            self.step();
            collisions.extend_from_slice(self.physics.collisions());
        }
        collisions
    }

    pub fn position(&self, entity: Entity) -> Vec3 {
        self.world.get::<Transform>(entity).unwrap().translation
    }

    pub fn velocity(&self, entity: Entity) -> Velocity {
        *self.world.get::<Velocity>(entity).unwrap()
    }
}

pub fn cube(size: f32) -> Collider {
    Collider::cuboid(Vec3::splat(size))
}

#[track_caller]
pub fn assert_near(actual: f32, expected: f32, tolerance: f32) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "expected {expected} ± {tolerance}, got {actual}"
    );
}

#[test]
fn bodies_fall_at_the_right_speed_and_come_to_rest() {
    let (mut sim, floor) = Simulation::new();
    let cube = sim.spawn(Vec3::Y * 10.0, cube(1.0), RigidBody::dynamic());
    sim.run(1.0);
    assert_near(sim.position(cube).y, 10.0 - 9.81 / 2.0, 0.1);
    assert_near(sim.velocity(cube).linear.y, -9.81, 0.05);

    let collisions = sim.run(4.0);
    assert_near(sim.position(cube).y, 0.5, 0.01);
    assert_eq!(sim.velocity(cube), Velocity::default());
    assert!(collisions[0].started && !collisions[0].sensor);
    assert_eq!(collisions[0].other(cube), Some(floor));
}

#[test]
fn bodies_are_drawn_smoothly() {
    let (mut sim, floor) = Simulation::new();
    let start = Vec3::Y * 3.0;
    let cube = sim.spawn(start, cube(1.0), RigidBody::dynamic());
    sim.step();
    let previous = sim.world.get::<PreviousTransform>(cube).unwrap().0;
    assert_eq!(previous.translation, start);
    assert!(sim.position(cube).y < start.y);
    assert!(sim.world.get::<PreviousTransform>(floor).is_none());
}

#[test]
fn stacks_stay_up() {
    let (mut sim, _) = Simulation::new();
    let stack: Vec<_> = (0..8)
        .map(|i| {
            let position = Vec3::Y * (0.5 + i as f32);
            sim.spawn(position, cube(1.0), RigidBody::dynamic())
        })
        .collect();
    sim.run(5.0);
    for (i, cube) in stack.into_iter().enumerate() {
        let position = sim.position(cube);
        assert!(position.distance(Vec3::Y * (0.5 + i as f32)) < 0.05);
    }
}

#[test]
fn sleeping_bodies_wake_up_when_their_support_goes_away() {
    // Despawn, move, shrink, or make it a sensor.
    let changes: [fn(&mut World, Entity); 4] = [
        |world, table| world.despawn(table).unwrap(),
        |world, table| world.get_mut::<Transform>(table).unwrap().translation.x = 50.0,
        |world, table| world.get_mut::<Transform>(table).unwrap().scale = Vec3::splat(0.1),
        |world, table| world.get_mut::<Collider>(table).unwrap().sensor = true,
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let (mut sim, _) = Simulation::new();
        let table = Transform::from_translation(Vec3::Y * 2.0);
        let table = sim.world.spawn((table, cube(2.0)));
        let cube = sim.spawn(Vec3::Y * 3.5, cube(1.0), RigidBody::dynamic());
        sim.run(5.0);
        assert_near(sim.position(cube).y, 3.5, 0.01);
        assert!(sim.physics.bodies[&cube].asleep, "change {i}");

        change(&mut sim.world, table);
        sim.run(0.5);
        assert!(sim.position(cube).y < 3.0, "change {i}");
    }
}

#[test]
fn despawned_entities_leave_nothing_behind() {
    let (mut sim, floor) = Simulation::new();
    let cube = sim.spawn(Vec3::Y * 0.5, cube(1.0), RigidBody::dynamic());
    sim.run(0.5);
    sim.world.despawn(cube).unwrap();
    sim.step();
    let stopped = Collision {
        entities: [floor, cube],
        started: false,
        sensor: false,
        impact: None,
    };
    let [collision] = sim.physics.collisions() else {
        panic!("{:?}", sim.physics.collisions());
    };
    assert_eq!(collision.other(cube), stopped.other(cube));
    assert!(!collision.started);

    // Losing the collider counts too.
    sim.world.remove::<Collider>(floor);
    sim.step();
    assert!(sim.physics.bodies.is_empty() && sim.physics.parts.is_empty());
    assert!(sim.physics.entities.is_empty());
    assert_eq!(sim.physics.body_count(), 0);
    assert_eq!(sim.physics.simulation.colliders.len(), 0);
}

#[test]
fn changing_components_changes_the_simulation() {
    let (mut sim, _) = Simulation::new();
    let ball = sim.spawn(Vec3::Y * 0.5, Collider::sphere(0.5), RigidBody::dynamic());
    sim.run(3.0);

    // Teleporting keeps the velocity, which is zero here.
    sim.world.get_mut::<Transform>(ball).unwrap().translation = Vec3::new(5.0, 20.0, 0.0);
    sim.step();
    assert_near(sim.position(ball).x, 5.0, 1e-4);
    assert_near(sim.position(ball).y, 20.0, 0.01);

    sim.world.get_mut::<RigidBody>(ball).unwrap().gravity_scale = 0.0;
    sim.world.get_mut::<Velocity>(ball).unwrap().linear = Vec3::X * 3.0;
    sim.run(1.0);
    assert_near(sim.position(ball).x, 8.0, 0.01);
    assert_near(sim.position(ball).y, 20.0, 0.01);

    // Without a rigid body it is a wall.
    sim.world.remove::<RigidBody>(ball);
    let wall = sim.position(ball);
    sim.run(0.5);
    assert_eq!(sim.position(ball), wall);
}

#[test]
fn colliders_follow_the_scale_and_offset() {
    let (mut sim, _) = Simulation::new();
    let entity = sim.world.spawn((
        Transform {
            translation: Vec3::Y * 5.0,
            scale: Vec3::new(1.0, 3.0, 1.0),
            ..Default::default()
        },
        Collider {
            offset: Vec3::Y * 0.5,
            ..cube(1.0)
        },
        RigidBody {
            lock_rotation: true,
            ..RigidBody::dynamic()
        },
    ));
    sim.run(3.0);
    // The box reaches from the entity's origin up to 3.
    assert_near(sim.position(entity).y, 0.0, 0.01);
    assert_near(sim.physics.mass(entity).unwrap(), 1500.0, 1.0);
    let hit = sim.physics.raycast(Vec3::Y * 10.0, Vec3::NEG_Y, 100.0);
    assert_near(hit.unwrap().point.y, 3.0, 0.01);
}

#[test]
fn every_shape_rests_on_the_floor() {
    let mesh = MeshData::cube(1.0);
    let shapes = [
        (Shape::Sphere { radius: 0.5 }, 0.5),
        (Shape::Cuboid { size: Vec3::ONE }, 0.5),
        (
            Shape::Capsule {
                radius: 0.3,
                height: 1.6,
            },
            0.8,
        ),
        (Shape::ConvexHull(Geometry::from(&mesh)), 0.5),
    ];
    for (shape, height) in shapes {
        let (mut sim, _) = Simulation::new();
        let upright = RigidBody {
            lock_rotation: true,
            ..RigidBody::dynamic()
        };
        let entity = sim.spawn(Vec3::Y * 2.0, Collider::new(shape), upright);
        sim.run(3.0);
        assert_near(sim.position(entity).y, height, 0.01);
    }
}

#[test]
fn objects_slide_over_a_mesh_without_bumps() {
    // A flat 20x20 grid, whose inner edges must not be felt.
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for z in 0..=20 {
        for x in 0..=20 {
            positions.push(Vec3::new(x as f32 - 10.0, 0.0, z as f32 - 10.0));
            if x < 20 && z < 20 {
                let i = z * 21 + x;
                indices.extend([i, i + 21, i + 1, i + 1, i + 21, i + 22]);
            }
        }
    }
    let mut sim = Simulation {
        physics: Physics::new(),
        world: World::new(),
    };
    let ground = Collider {
        friction: 0.0,
        ..Collider::new(Shape::Mesh(Geometry::new(positions, indices)))
    };
    sim.world.spawn((Transform::default(), ground));
    let slippery = Collider {
        friction: 0.0,
        ..cube(0.5)
    };
    let cube = sim.spawn(Vec3::new(-8.0, 0.25, 0.3), slippery, RigidBody::dynamic());
    sim.world.get_mut::<Velocity>(cube).unwrap().linear.x = 5.0;
    for _ in 0..180 {
        sim.step();
        assert_near(sim.position(cube).y, 0.25, 0.01);
    }
    assert_near(sim.position(cube).x, 7.0, 0.1);
}

#[test]
fn kinematic_bodies_push_and_are_not_pushed() {
    let (mut sim, _) = Simulation::new();
    let pusher = sim.spawn(Vec3::new(-3.0, 0.5, 0.0), cube(1.0), RigidBody::kinematic());
    let cube = sim.spawn(Vec3::Y * 0.5, cube(1.0), RigidBody::dynamic());
    for _ in 0..120 {
        sim.world
            .get_mut::<Transform>(pusher)
            .unwrap()
            .translation
            .x += 2.0 * DT;
        sim.step();
    }
    assert_near(sim.position(pusher).x, 1.0, 1e-3);
    assert_eq!(sim.position(pusher).y, 0.5);
    assert!(sim.position(cube).x > 1.95);
}

#[test]
fn sensors_notice_without_stopping() {
    // A dynamic and a kinematic visitor, as rapier treats them differently.
    for body in [RigidBody::dynamic(), RigidBody::kinematic()] {
        let mut sim = Simulation {
            physics: Physics::new(),
            world: World::new(),
        };
        let zone = Collider {
            sensor: true,
            ..cube(2.0)
        };
        let zone = sim.world.spawn((Transform::default(), zone));
        let visitor = sim.spawn(Vec3::Y * 3.0, Collider::sphere(0.2), body);
        let mut collisions = Vec::new();
        for _ in 0..120 {
            if body.kind == BodyKind::Kinematic {
                let mut transform = sim.world.get_mut::<Transform>(visitor).unwrap();
                transform.translation.y -= 0.1;
            }
            sim.step();
            collisions.extend_from_slice(sim.physics.collisions());
        }
        let started: Vec<_> = collisions.iter().map(|c| c.started).collect();
        assert_eq!(started, [true, false], "{:?}", body.kind);
        assert!(collisions.iter().all(|c| c.sensor));
        assert_eq!(collisions[0].other(zone), Some(visitor));
        assert!(sim.position(visitor).y < -5.0);
    }
}

#[test]
fn impulses_change_the_speed_by_impulse_over_mass() {
    let (mut sim, floor) = Simulation::new();
    sim.physics.gravity = Vec3::ZERO;
    let center = Vec3::Y * 5.0;
    let straight = sim.spawn(center, cube(1.0), RigidBody::dynamic());
    let turning = sim.spawn(center + Vec3::X * 9.0, cube(1.0), RigidBody::dynamic());
    // Works right after spawning, and is ignored for things that cannot move.
    sim.physics.apply_impulse(straight, Vec3::Z * 1000.0);
    let corner = center + Vec3::new(9.5, 0.0, 0.0);
    sim.physics
        .apply_impulse_at(turning, Vec3::Z * 1000.0, corner);
    sim.physics.apply_impulse(floor, Vec3::Z * 1000.0);
    sim.step();
    for entity in [straight, turning] {
        assert_near(sim.velocity(entity).linear.z, 2.0, 1e-3);
    }
    assert_eq!(sim.velocity(straight).angular, Vec3::ZERO);
    assert!(sim.velocity(turning).angular.y < -1.0);
    assert_eq!(sim.position(floor), Vec3::ZERO);

    // A force applied in every step wakes sleeping bodies as well.
    sim.world.get_mut::<Velocity>(straight).unwrap().linear = Vec3::ZERO;
    sim.run(3.0);
    sim.physics.apply_impulse(straight, Vec3::X * 500.0);
    sim.step();
    assert_near(sim.velocity(straight).linear.x, 1.0, 1e-3);
}

#[test]
fn fast_bodies_do_not_skip_thin_obstacles() {
    let is_stopped = |obstacle: Option<RigidBody>, continuous| {
        let (mut sim, _) = Simulation::new();
        let transform = Transform::from_translation(Vec3::new(10.0, 1.0, 0.0));
        let collider = Collider::cuboid(Vec3::new(0.02, 2.0, 2.0));
        let plate = sim.world.spawn((transform, collider));
        if let Some(body) = obstacle {
            sim.world.insert(plate, (body,)).unwrap();
        }
        let body = RigidBody {
            continuous,
            gravity_scale: 0.0,
            ..RigidBody::dynamic()
        };
        let bullet = sim.spawn(Vec3::Y, Collider::sphere(0.02), body);
        sim.world.get_mut::<Velocity>(bullet).unwrap().linear.x = 300.0;
        sim.run(0.5);
        sim.position(bullet).x < 20.0
    };
    assert!(is_stopped(None, false));
    assert!(is_stopped(None, true));
    // This one shows what `continuous` is for.
    assert!(!is_stopped(Some(RigidBody::kinematic()), false));
    assert!(is_stopped(Some(RigidBody::kinematic()), true));
}

#[test]
fn raycasts_find_the_nearest_accepted_surface() {
    let (mut sim, floor) = Simulation::new();
    let near = Transform::from_translation(Vec3::new(3.0, 1.0, 0.0));
    let near = sim.world.spawn((near, cube(1.0)));
    let far = Transform::from_translation(Vec3::new(6.0, 1.0, 0.0));
    let far = sim.world.spawn((far, Collider::sphere(1.0)));
    let zone = Collider {
        sensor: true,
        ..cube(1.0)
    };
    sim.world
        .spawn((Transform::from_translation(Vec3::new(1.5, 1.0, 0.0)), zone));
    let origin = Vec3::Y;
    assert_eq!(sim.physics.raycast(origin, Vec3::X, 100.0), None);
    sim.step();

    // The direction does not have to be normalized.
    let hit = sim.physics.raycast(origin, Vec3::X * 7.0, 100.0).unwrap();
    assert_eq!(hit.entity, near);
    assert_near(hit.distance, 2.5, 1e-4);
    assert!(hit.point.distance(Vec3::new(2.5, 1.0, 0.0)) < 1e-4);
    assert!(hit.normal.distance(Vec3::NEG_X) < 1e-4);

    let hit = sim
        .physics
        .raycast_where(origin, Vec3::X, 100.0, |entity| entity != near);
    assert_eq!(hit.unwrap().entity, far);
    let down = sim.physics.raycast(origin, Vec3::NEG_Y, 100.0);
    assert_eq!(down.unwrap().entity, floor);
    assert_eq!(sim.physics.raycast(origin, Vec3::X, 2.0), None);
    assert_eq!(sim.physics.raycast(origin, Vec3::Y, 100.0), None);
    assert_eq!(sim.physics.raycast(origin, Vec3::ZERO, 100.0), None);
}

#[test]
fn raycasts_see_moving_bodies_where_they_are_drawn() {
    let (mut sim, _) = Simulation::new();
    let ball = sim.spawn(Vec3::Y * 5.0, Collider::sphere(0.1), RigidBody::dynamic());
    sim.world.get_mut::<Velocity>(ball).unwrap().linear = Vec3::new(40.0, 10.0, 0.0);
    for _ in 0..30 {
        sim.step();
        let above = sim.position(ball) + Vec3::Y;
        let hit = sim.physics.raycast(above, Vec3::NEG_Y, 100.0).unwrap();
        assert_eq!(hit.entity, ball);
        assert_near(hit.distance, 0.9, 1e-3);
    }
}

#[test]
fn unusable_shapes_are_left_out_until_fixed() {
    let flat = Geometry::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]);
    let broken = Geometry::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 9]);
    let (mut sim, _) = Simulation::new();
    let shapes = [
        Shape::ConvexHull(flat.clone()),
        Shape::Mesh(flat),
        Shape::HalfSpace,
        Shape::Sphere { radius: 0.0 },
        Shape::Sphere { radius: f32::NAN },
    ];
    let start = Vec3::Y * 5.0;
    let entities = shapes.map(|s| sim.spawn(start, Collider::new(s), RigidBody::dynamic()));
    let wall = Collider::new(Shape::Mesh(broken));
    sim.world.spawn((Transform::default(), wall));
    sim.run(0.5);
    for entity in entities {
        assert_eq!(sim.position(entity), start);
    }

    *sim.world.get_mut::<Collider>(entities[0]).unwrap() = cube(1.0);
    sim.run(3.0);
    assert_near(sim.position(entities[0]).y, 0.5, 0.01);
}

#[test]
fn the_same_game_gives_the_same_result() {
    let play = || {
        let (mut sim, _) = Simulation::new();
        let mut entities = Vec::new();
        for i in 0..60 {
            let position = Vec3::new((i % 5) as f32 * 0.7, 1.0 + i as f32 * 0.6, 0.0);
            entities.push(sim.spawn(position, cube(1.0), RigidBody::dynamic()));
        }
        sim.run(1.0);
        for entity in entities.drain(10..20) {
            sim.world.despawn(entity).unwrap();
        }
        entities.push(sim.spawn(Vec3::Y * 30.0, cube(2.0), RigidBody::dynamic()));
        sim.run(2.0);
        entities
            .iter()
            .map(|e| *sim.world.get::<Transform>(*e).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(play(), play());
}

#[test]
fn resting_bodies_notice_a_change_of_gravity() {
    let (mut simulation, _) = Simulation::new();
    let body = simulation.spawn(Vec3::Y * 0.5, cube(1.0), RigidBody::dynamic());
    // Long enough to fall asleep.
    simulation.run(5.0);
    assert_near(simulation.position(body).y, 0.5, 0.02);
    simulation.physics.gravity = Vec3::Y;
    simulation.run(1.0);
    assert_near(simulation.position(body).y, 1.0, 0.05);
}

#[test]
fn impacts_report_where_and_how_fast_bodies_hit() {
    let (mut simulation, floor) = Simulation::new();
    let position = Vec3::new(3.0, 5.5, -2.0);
    let ball = simulation.spawn(position, Collider::sphere(0.5), RigidBody::dynamic());
    // Moving sideways makes no difference.
    let sideways = Velocity {
        linear: Vec3::X * 4.0,
        ..Default::default()
    };
    *simulation.world.get_mut::<Velocity>(ball).unwrap() = sideways;
    let collisions = simulation.run(1.2);
    let [collision] = collisions[..] else {
        panic!("{collisions:?}");
    };
    assert_eq!(collision.other(ball), Some(floor));
    let impact = collision.impact.unwrap();
    // It falls 5 m, which takes one second.
    assert_near(impact.speed, 9.9, 0.3);
    assert_near(impact.position.x, 7.0, 0.3);
    assert_near(impact.position.y, 0.0, 0.1);
    assert_near(impact.position.z, -2.0, 0.01);
}

#[test]
fn colliders_follow_when_their_geometry_is_replaced() {
    let (mut simulation, _) = Simulation::new();
    let outline = |size| Geometry::from(&MeshData::cube(size));
    let geometry = outline(1.0);
    let collider = Collider::new(Shape::ConvexHull(geometry.clone()));
    let entity = simulation.spawn(Vec3::Y * 0.5, collider, RigidBody::dynamic());
    simulation.run(1.0);
    assert_near(simulation.position(entity).y, 0.5, 0.02);

    geometry.replace(&outline(2.0));
    simulation.run(2.0);
    assert_near(simulation.position(entity).y, 1.0, 0.02);
}

/// A top of 2 m by 1 m on legs that are 0.9 m high.
fn spawn_table(sim: &mut Simulation, position: Vec3, body: RigidBody) -> (Entity, [Entity; 5]) {
    let transform = Transform::from_translation(position);
    let table = sim.world.spawn((transform, body, Velocity::default()));
    let mut part = |position, scale| {
        let transform = Transform {
            translation: position,
            scale,
            ..Default::default()
        };
        let parts = (transform, cube(1.0), Parent(table));
        sim.world.spawn(parts)
    };
    let top = part(Vec3::Y * 0.95, Vec3::new(2.0, 0.1, 1.0));
    let legs = [(-0.9, -0.4), (0.9, -0.4), (-0.9, 0.4), (0.9, 0.4)];
    let [a, b, c, d] = legs.map(|(x, z)| part(Vec3::new(x, 0.45, z), Vec3::new(0.1, 0.9, 0.1)));
    (table, [top, a, b, c, d])
}

#[test]
fn colliders_of_children_form_one_body() {
    let (mut sim, floor) = Simulation::new();
    let (table, parts) = spawn_table(&mut sim, Vec3::Y * 0.5, RigidBody::dynamic());
    let ball = sim.spawn(Vec3::Y * 3.0, Collider::sphere(0.1), RigidBody::dynamic());
    let collisions = sim.run(3.0);
    assert_near(sim.position(table).y, 0.0, 0.02);
    assert_near(sim.position(ball).y, 1.1, 0.02);
    // The parts themselves are hit, and they do not hit each other.
    let hit = |a, b| {
        let mut collisions = collisions.iter();
        collisions.any(|c| c.other(a) == Some(b))
    };
    assert!(hit(floor, parts[1]) && hit(ball, parts[0]));
    assert!(!hit(floor, parts[0]) && !hit(parts[0], parts[1]));
    assert_eq!(
        sim.world.get::<Transform>(parts[0]).unwrap().translation.y,
        0.95
    );

    // 500 kg/m³
    let mass = sim.physics.mass(table).unwrap();
    assert_near(mass, 500.0 * (0.2 + 4.0 * 0.009), 0.1);
    assert_eq!(sim.physics.mass(parts[3]), Some(mass));
    let down = sim
        .physics
        .raycast(Vec3::new(0.5, 3.0, 0.0), Vec3::NEG_Y, 9.0);
    assert_eq!(down.unwrap().entity, parts[0]);

    // Push it over at the top.
    let edge = Vec3::new(0.0, 1.0, 0.5);
    let push = Vec3::NEG_Z * mass * 6.0;
    sim.physics.apply_impulse_at(parts[0], push, edge);
    sim.run(3.0);
    let up = sim.world.get::<Transform>(table).unwrap().rotation * Vec3::Y;
    assert!(up.y < 0.5, "{up}");
}

#[test]
fn parts_can_come_and_go() {
    let (mut sim, _) = Simulation::new();
    let (table, parts) = spawn_table(&mut sim, Vec3::ZERO, RigidBody::dynamic());
    sim.run(1.0);
    let mass = sim.physics.mass(table).unwrap();
    // Without two of its legs it falls over.
    for leg in [parts[1], parts[3]] {
        sim.world.despawn(leg).unwrap();
    }
    sim.step();
    assert!(sim.physics.mass(table).unwrap() < mass);
    sim.run(2.0);
    let up = sim.world.get::<Transform>(table).unwrap().rotation * Vec3::Y;
    assert!(up.y < 0.95, "{up}");

    // The top becomes a thing of its own.
    crate::hierarchy::detach(&mut sim.world, parts[0]);
    sim.world.insert(parts[0], RigidBody::dynamic()).unwrap();
    sim.run(2.0);
    assert_near(sim.physics.mass(parts[0]).unwrap(), 100.0, 0.1);
    // Two legs are left.
    assert_near(sim.physics.mass(table).unwrap(), 9.0, 0.1);

    for entity in [table, parts[0]] {
        sim.world.despawn(entity).unwrap();
    }
    sim.step();
    crate::hierarchy::despawn_orphans(&mut sim.world);
    sim.step();
    // Only the floor is left.
    assert_eq!(sim.physics.parts.len(), 1);
    assert_eq!(sim.physics.simulation.colliders.len(), 1);
    assert_eq!(sim.physics.body_count(), 1);
}

#[test]
fn colliders_move_with_a_parent_that_is_no_body() {
    let (mut sim, _) = Simulation::new();
    let ship = sim.world.spawn(Transform::from_translation(Vec3::X * 10.0));
    let deck = Transform::from_translation(Vec3::Y * 2.0);
    sim.world.spawn((deck, cube(2.0), Parent(ship)));
    let ball = Collider::sphere(0.1);
    let ball = sim.spawn(Vec3::new(10.0, 3.5, 0.0), ball, RigidBody::dynamic());
    sim.run(1.0);
    assert_near(sim.position(ball).y, 3.1, 0.02);
    // The ball is asleep by now or not. Either way it notices.
    sim.run(3.0);
    sim.world.get_mut::<Transform>(ship).unwrap().translation.x = 20.0;
    sim.run(2.0);
    assert_near(sim.position(ball).y, 0.1, 0.02);
}

#[test]
fn a_turning_parent_swings_its_parts() {
    let (mut sim, _) = Simulation::new();
    let start = Transform::from_translation(Vec3::Y);
    let gate = sim.world.spawn((start, RigidBody::kinematic()));
    let beam = Transform {
        translation: Vec3::X * 2.0,
        scale: Vec3::new(4.0, 0.2, 0.2),
        ..Default::default()
    };
    sim.world.spawn((beam, cube(1.0), Parent(gate)));
    let ball = Vec3::new(3.0, 0.9, 1.0);
    let ball = sim.spawn(ball, Collider::sphere(0.9), RigidBody::dynamic());
    for _ in 0..60 {
        let turn = Quat::from_rotation_y(-DT);
        sim.world.get_mut::<Transform>(gate).unwrap().rotation *= turn;
        sim.step();
    }
    assert!(sim.position(ball).z > 2.0, "{}", sim.position(ball));
}

#[test]
fn bodies_with_a_parent_move_freely_and_come_to_rest() {
    let (mut sim, _) = Simulation::new();
    let world = &mut sim.world;
    let room = world.spawn(Transform {
        translation: Vec3::new(5.0, 1.0, 0.0),
        rotation: Quat::from_rotation_y(0.7),
        scale: Vec3::splat(2.0),
    });
    let crates = [2.0, 4.0].map(|x| {
        let entity = sim.spawn(Vec3::new(x, 2.0, 0.3), cube(0.5), RigidBody::dynamic());
        sim.world.insert(entity, Parent(room)).unwrap();
        entity
    });
    // A body that belongs to a moving body.
    let small = sim.spawn(Vec3::Y * 0.4, cube(0.1), RigidBody::dynamic());
    sim.world.insert(small, Parent(crates[0])).unwrap();
    let place = |sim: &Simulation, entity| world_transform(&sim.world, entity).unwrap();
    let before = place(&sim, crates[0]).translation;
    sim.run(4.0);
    let after = place(&sim, crates[0]);
    assert_near(after.translation.y, 0.5, 0.02);
    assert_near(after.translation.x, before.x, 0.05);
    assert_eq!(after.scale, Vec3::splat(2.0));
    assert_near(place(&sim, small).translation.y, 1.1, 0.02);
    for entity in [crates[0], crates[1], small] {
        let handle = sim.physics.bodies[&entity].handle;
        assert!(sim.physics.simulation.bodies[handle].is_sleeping());
    }

    // They are carried along.
    sim.world.get_mut::<Transform>(room).unwrap().translation.x += 3.0;
    sim.run(1.0);
    assert_near(place(&sim, crates[0]).translation.x, before.x + 3.0, 0.05);
}

#[test]
fn effects_see_solid_things_where_they_are_drawn() {
    let (mut sim, floor) = Simulation::new();
    let falling = Transform {
        translation: Vec3::Y * 10.0,
        scale: Vec3::new(1.0, 2.0, 1.0),
        ..Default::default()
    };
    let spin = Velocity {
        angular: Vec3::Z * 2.0,
        ..Default::default()
    };
    let falling = sim
        .world
        .spawn((falling, cube(1.0), RigidBody::dynamic(), spin));
    // A part of it that is one meter to the side.
    let handle = Collider::new(Shape::Capsule {
        radius: 0.1,
        height: 0.5,
    });
    let place = Transform::from_translation(Vec3::X);
    sim.world.spawn((place, handle, Parent(falling)));
    let sensor = Collider {
        sensor: true,
        ..cube(1.0)
    };
    sim.world.spawn((Transform::default(), sensor));
    let mesh = Collider::new(Shape::Mesh(Geometry::from(&MeshData::cube(1.0))));
    sim.world.spawn((Transform::default(), mesh));
    for _ in 0..30 {
        crate::components::store_previous_transforms(&sim.world);
        sim.step();
    }

    let mut solids = Vec::new();
    let drawn = Drawn::new(&sim.world, 0.5);
    sim.physics.add_solids(&drawn, 0.5, DT, &mut solids);
    assert_eq!(solids.len(), 3);
    assert_eq!(solids[0].id, floor.to_bits() << 5);
    assert_eq!(solids[0].shape, SolidShape::HalfSpace);
    let size = Vec3::new(1.0, 2.0, 1.0);
    assert_eq!(solids[1].shape, SolidShape::Cuboid { size });
    let place = drawn.place(falling).unwrap();
    assert!(solids[1].position.abs_diff_eq(place.translation, 1e-4));
    assert!(place.translation.y > sim.position(falling).y + 0.02);

    let SolidShape::Capsule { radius, length } = solids[2].shape else {
        panic!("{:?}", solids[2]);
    };
    assert_near(radius, 0.1, 1e-5);
    // Capsules do not stretch evenly, but this one is twice as long.
    assert!(length > 0.3, "{length}");
    let handle = place * Transform::from_translation(Vec3::X);
    assert!(solids[2].position.abs_diff_eq(handle.translation, 1e-3));
    // It goes around the center.
    let difference = solids[2].velocity - solids[1].velocity;
    let spin = sim.velocity(falling).angular;
    let arm = solids[2].position - solids[1].position;
    assert!(
        difference.abs_diff_eq(spin.cross(arm), 0.02),
        "{difference}"
    );
}
