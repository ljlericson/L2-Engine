//! Two computers with a network in between. These need a GPU or a software Vulkan driver.

use std::{collections::VecDeque, path::Path, sync::OnceLock};

use glam::{Quat, Vec3};
use l2_net::{Conditions, SimulatedNetwork};
use l2_render::{GpuContext, Renderer, wgpu};

use super::*;
use crate::{
    Transform,
    animation::{Animations, bone_transform},
    hierarchy::{attach, children, despawn_orphans, detach},
    library::Library,
    physics::{RigidBody, Velocity},
    ragdoll::{Ragdoll, RagdollState},
    scene::{Local, Name},
    time::FIXED_DELTA,
};

const SCENE: &str = r#"(
    materials: {"red": (base_color: (1, 0, 0, 1))},
    prefabs: {
        "box": (
            mesh: (shape: Cube(size: 1), material: "red"),
            transform: (),
            collider: (),
            rigid_body: (),
        ),
        "player": (transform: (), character: ()),
        "car": (prefab: "box", children: [(name: "wheel", mesh: (shape: Cube(size: 1), material: "red"), transform: (translation: (0, 0, 1)))]),
    },
    entities: [
        (transform: (translation: (0, -0.5, 0)), collider: (shape: Cuboid(size: (40, 1, 40)))),
        (name: "wall", transform: (translation: (5, 1, 0)), collider: (shape: Cuboid(size: (1, 2, 10)))),
        (name: "falling", prefab: "box", transform: (translation: (0, 4, -3))),
        (name: "owner", prefab: "player", transform: (translation: (0, 0, 3))),
    ],
)"#;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Health(u32);
impl Component for Health {}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Chat {
    Say(String),
    Point(NetId),
}

/// The engine without a window.
struct Side {
    world: World,
    physics: Physics,
    scenes: Scenes,
    library: Library,
    renderer: Renderer,
    animations: Animations,
    multiplayer: Multiplayer,
}

macro_rules! parts {
    ($side:expr) => {
        Parts {
            world: &mut $side.world,
            physics: &mut $side.physics,
            scenes: &mut $side.scenes,
            resources: Resources {
                library: &mut $side.library,
                renderer: &mut $side.renderer,
            },
        }
    };
}

impl Side {
    fn new(assets: &Path) -> Self {
        static GPU: OnceLock<GpuContext> = OnceLock::new();
        let gpu = GPU
            .get_or_init(|| GpuContext::headless().expect("these tests need a graphics adapter"));
        let mut scenes = Scenes::default();
        scenes.register::<Health>("health");
        let mut library = Library::default();
        library.assets = assets.canonicalize().unwrap();
        Self {
            world: World::new(),
            physics: Physics::new(),
            scenes,
            library,
            renderer: Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb),
            animations: Animations::default(),
            multiplayer: Multiplayer::new("test".into()),
        }
    }

    fn load(&mut self, text: &str) -> SceneId {
        let mut parts = parts!(self);
        let resources = Resources {
            library: parts.resources.library,
            renderer: parts.resources.renderer,
        };
        let loaded = parts.scenes.load_shared(text, &mut parts.world, resources);
        loaded.unwrap().0
    }

    fn step(&mut self, game: impl FnOnce(&mut Self)) {
        self.multiplayer.update(&mut parts!(self));
        crate::components::store_previous_transforms(&self.world);
        self.multiplayer.before_game(&mut parts!(self));
        game(self);
        self.multiplayer.after_game(&self.world);
        despawn_orphans(&mut self.world);
        self.animations.step(&mut self.world, FIXED_DELTA);
        self.physics.step(&mut self.world, FIXED_DELTA);
        self.multiplayer.after_physics(&mut parts!(self));
        self.multiplayer.flush();
    }

    fn find(&self, name: &str) -> Option<Entity> {
        let mut query = self.world.query::<(Entity, &Name)>();
        let found = query.iter().find(|(_, known)| known.0 == name);
        found.map(|(entity, _)| entity)
    }

    fn place(&self, entity: Entity) -> Vec3 {
        self.world.get::<Transform>(entity).unwrap().translation
    }

    fn own(&self) -> Option<Entity> {
        let player = self.multiplayer.player(self.multiplayer.own_id())?;
        player.character
    }

    /// Lets the own character go somewhere.
    fn walk(&mut self, movement: Vec3) {
        if let Some(entity) = self.own() {
            controller(&self.world, entity).unwrap().movement = movement;
        }
    }
}

struct Game {
    network: SimulatedNetwork,
    scene: SceneId,
    host: Side,
    guest: Side,
}

fn address(number: u8) -> SocketAddr {
    SocketAddr::from(([10, 0, 0, number], 4000))
}

const GOOD: Conditions = Conditions {
    latency: Duration::from_millis(30),
    jitter: Duration::ZERO,
    loss: 0.0,
    duplicates: 0.0,
};
const BAD: Conditions = Conditions {
    latency: Duration::from_millis(50),
    jitter: Duration::from_millis(20),
    loss: 0.05,
    duplicates: 0.02,
};

impl Game {
    fn new(conditions: Conditions) -> Self {
        Self::with(conditions, SCENE, &std::env::temp_dir())
    }

    fn with(conditions: Conditions, scene: &str, assets: &Path) -> Self {
        let network = SimulatedNetwork::new(conditions);
        let (mut host, mut guest) = (Side::new(assets), Side::new(assets));
        let scene = host.load(scene);
        let (socket, protocol) = (network.socket(address(1)), host.multiplayer.protocol());
        let options = HostOptions {
            name: " Ann\n".into(),
            ..Default::default()
        };
        let side = HostSide::new(socket, protocol, 4000, scene, options);
        host.multiplayer.role = Role::Host(Box::new(side));
        let owner = host.find("owner");
        host.multiplayer.set_character(PlayerId::HOST, owner);
        let side = GuestSide::new(
            network.socket(address(2)),
            address(1),
            protocol,
            "Ann".into(),
        );
        guest.multiplayer.role = Role::Guest(Box::new(side));
        Self {
            network,
            scene,
            host,
            guest,
        }
    }

    fn step(&mut self, host: impl FnOnce(&mut Side), guest: impl FnOnce(&mut Side)) {
        // The clock of the simulation, instead of the real one.
        let step = Duration::from_secs_f32(FIXED_DELTA);
        self.network.advance(step);
        for side in [&mut self.host, &mut self.guest] {
            let now = side.multiplayer.now() + step;
            side.multiplayer.clock = Some(Instant::now() - now);
        }
        self.host.step(host);
        self.guest.step(guest);
    }

    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step(|_| {}, |_| {});
        }
    }

    /// Waits until the guest has a character.
    fn enter(&mut self) {
        let scene = self.scene;
        for _ in 0..200 {
            let spawn = |host: &mut Side| {
                for event in host.multiplayer.take_events() {
                    if let MultiplayerEvent::Joined(id) = event {
                        let place = Transform::from_translation(Vec3::new(3.0, 0.0, 3.0));
                        let character =
                            host.scenes
                                .spawn_prefab(scene, "player", place, &mut host.world);
                        host.multiplayer.set_character(id, character);
                    }
                }
            };
            self.step(spawn, |_| {});
            if self.guest.own().is_some() {
                self.run(30);
                return;
            }
        }
        panic!("the guest is not there");
    }

    /// The entity of the guest on the host.
    fn same_on_host(&self, entity: Entity) -> Entity {
        let id = self.guest.multiplayer.net_id(entity).unwrap();
        self.host.multiplayer.entity(id).unwrap()
    }

    /// How far any entity is from where it should be.
    fn largest_distance(&self) -> f32 {
        let mut largest = 0.0_f32;
        for (entity, Mirrored(id)) in self.guest.world.query::<(Entity, &Mirrored)>().iter() {
            let original = self.host.multiplayer.entity(*id).unwrap();
            let distance = self.guest.place(entity).distance(self.host.place(original));
            largest = largest.max(distance);
        }
        largest
    }
}

#[test]
fn guests_see_what_the_host_sees() {
    let mut game = Game::new(GOOD);
    game.run(20);
    game.enter();
    let count = |side: &Side| side.world.query::<&Transform>().iter().count();
    assert_eq!(count(&game.host), 5);
    assert_eq!(count(&game.guest), 5);
    let falling = game.guest.find("falling").unwrap();
    let body = *game.guest.world.get::<RigidBody>(falling).unwrap();
    assert_eq!(body.kind, crate::physics::BodyKind::Kinematic);

    // Something appears, falls, and disappears.
    let car = game
        .host
        .scenes
        .spawn_prefab(game.scene, "car", Name("car".into()), &mut game.host.world)
        .unwrap();
    game.host
        .world
        .get_mut::<Transform>(car)
        .unwrap()
        .translation = Vec3::new(-4.0, 5.0, 0.0);
    let hidden = game.host.scenes.spawn_prefab(
        game.scene,
        "box",
        (Local, Name("dust".into())),
        &mut game.host.world,
    );
    game.run(20);
    let mirrored = game.guest.find("car").unwrap();
    let height = game.guest.place(mirrored).y;
    assert!(height < 5.0 && height > 1.0, "{height}");
    assert_eq!(children(&game.guest.world, mirrored).len(), 1);
    assert_eq!(game.same_on_host(mirrored), car);
    assert!(game.guest.find("dust").is_none());
    assert!(game.host.world.contains(hidden.unwrap()));
    game.run(150);
    assert!(
        game.largest_distance() < 0.002,
        "{}",
        game.largest_distance()
    );

    game.host.world.despawn(car).unwrap();
    game.run(30);
    assert!(game.guest.find("car").is_none() && game.guest.find("wheel").is_none());
}

#[test]
fn movements_are_smooth_through_a_bad_network() {
    let mut game = Game::new(BAD);
    game.enter();
    let falling = game.host.find("falling").unwrap();
    let mirrored = game.guest.find("falling").unwrap();
    let start = Vec3::new(-15.0, 0.5, -8.0);
    game.host
        .world
        .get_mut::<Transform>(falling)
        .unwrap()
        .translation = start;
    game.run(30);
    let mut before = game.guest.place(mirrored).x;
    let mut jumps = 0;
    for i in 0..600 {
        let push = |host: &mut Side| {
            let velocity = Velocity {
                linear: Vec3::X * 2.0,
                ..Default::default()
            };
            host.world.insert(falling, velocity).unwrap();
        };
        game.step(push, |_| {});
        let now = game.guest.place(mirrored).x;
        let speed = (now - before) / FIXED_DELTA;
        before = now;
        jumps += usize::from(i > 60 && !(1.2..2.8).contains(&speed));
    }
    assert!(jumps < 40, "{jumps}");
    game.run(100);
    assert!(
        game.largest_distance() < 0.002,
        "{}",
        game.largest_distance()
    );
}

#[test]
fn the_own_character_moves_at_once() {
    let mut game = Game::new(GOOD);
    game.enter();
    let own = game.guest.own().unwrap();
    let on_host = game.same_on_host(own);
    let start = game.guest.place(own);
    for _ in 0..3 {
        game.step(|_| {}, |guest| guest.walk(Vec3::NEG_Z * 3.0));
    }
    assert!(game.guest.place(own).z < start.z - 0.05);
    // The first of these has only just arrived.
    assert!(game.host.place(on_host).z > start.z - 0.01);

    let mut corrected = 0;
    for i in 0..120 {
        let turn = Quat::from_rotation_y(i as f32 * 0.02);
        let act = |guest: &mut Side| {
            guest.walk(turn * Vec3::NEG_Z * 3.0);
            if i == 40 {
                controller(&guest.world, own).unwrap().jump();
            }
        };
        game.step(|_| {}, act);
        let offset = controller(&game.guest.world, own).unwrap().offset(1.0);
        corrected += usize::from(offset != Vec3::ZERO);
    }
    assert_eq!(corrected, 0);
    game.guest.walk(Vec3::ZERO);
    game.run(60);
    let distance = game.guest.place(own).distance(game.host.place(on_host));
    assert!(distance < 0.002, "{distance}");
    assert!(game.guest.place(own).distance(start) > 0.5);
}

#[test]
fn the_host_corrects_the_own_character() {
    let mut game = Game::new(BAD);
    game.enter();
    let own = game.guest.own().unwrap();
    let on_host = game.same_on_host(own);
    // The host throws it to the side, which the guest cannot know.
    let throw = |host: &mut Side| {
        let mut character = controller(&host.world, on_host).unwrap();
        character.set_velocity(Vec3::new(-6.0, 3.0, 0.0));
    };
    game.step(throw, |_| {});
    let mut farthest = 0.0_f32;
    let mut seen = game.guest.place(own);
    for _ in 0..100 {
        game.step(|_| {}, |guest| guest.walk(Vec3::NEG_Z * 1.0));
        let offset = controller(&game.guest.world, own).unwrap().offset(1.0);
        let now = game.guest.place(own) + offset;
        farthest = farthest.max(now.distance(seen));
        seen = now;
    }
    // Faster than anyone moves, but not a jump.
    assert!(farthest < 0.35, "{farthest}");
    game.guest.walk(Vec3::ZERO);
    game.run(60);
    let distance = game.guest.place(own).distance(game.host.place(on_host));
    assert!(distance < 0.01, "{distance}");
    assert!(game.guest.place(own).x < 2.5);
}

#[test]
fn walls_stop_everyone() {
    let mut game = Game::new(BAD);
    game.enter();
    for _ in 0..120 {
        game.step(|_| {}, |guest| guest.walk(Vec3::X * 5.0));
    }
    game.guest.walk(Vec3::ZERO);
    game.run(60);
    let own = game.guest.own().unwrap();
    let x = game.guest.place(own).x;
    assert!((4.1..4.25).contains(&x), "{x}");
    assert!((game.host.place(game.same_on_host(own)).x - x).abs() < 0.01);
}

#[test]
fn everyone_can_send_messages() {
    let mut game = Game::new(BAD);
    game.enter();
    let falling = game.guest.find("falling").unwrap();
    let id = game.guest.multiplayer.net_id(falling).unwrap();
    game.guest.multiplayer.send(To::Host, &Chat::Point(id));
    game.guest
        .multiplayer
        .send(To::Host, &Chat::Say("hi".into()));
    game.host
        .multiplayer
        .send(To::Guests, &Chat::Say("all".into()));
    let own = game.guest.multiplayer.own_id();
    let except = To::GuestsExcept(own);
    game.host
        .multiplayer
        .send(except, &Chat::Say("others".into()));
    game.host
        .multiplayer
        .send(To::Player(own), &Chat::Say("you".into()));
    game.run(120);
    let messages = game.host.multiplayer.receive::<Chat>();
    let contents: Vec<_> = messages.iter().map(|message| &message.contents).collect();
    assert_eq!(contents, [&Chat::Point(id), &Chat::Say("hi".into())]);
    assert_eq!(messages[0].from, own);
    // The way there, and what the guest is behind.
    assert!(
        (0.15..0.5).contains(&messages[0].delay),
        "{}",
        messages[0].delay
    );
    assert_eq!(game.host.multiplayer.entity(id), game.host.find("falling"));

    let messages = game.guest.multiplayer.receive::<Chat>();
    let contents: Vec<_> = messages
        .into_iter()
        .map(|message| message.contents)
        .collect();
    assert_eq!(contents, [Chat::Say("all".into()), Chat::Say("you".into())]);
}

#[test]
fn everyone_knows_who_is_there() {
    let mut game = Game::new(GOOD);
    game.enter();
    for side in [&game.host, &game.guest] {
        let players = side.multiplayer.players();
        let names: Vec<_> = players.iter().map(|player| &*player.name).collect();
        assert_eq!(names, ["Ann", "Ann (2)"]);
        assert!(players.iter().all(|player| player.character.is_some()));
    }
    let owner = game.guest.multiplayer.player(PlayerId::HOST).unwrap();
    assert_eq!(owner.character, game.guest.find("owner"));

    let own = game.guest.multiplayer.own_id();
    game.guest.multiplayer.leave();
    game.run(20);
    let events = game.host.multiplayer.take_events();
    assert_eq!(events, [MultiplayerEvent::Left(own, "Ann (2)".into())]);
    assert_eq!(game.host.multiplayer.players().len(), 1);
}

#[test]
fn guests_notice_when_the_host_leaves() {
    let mut game = Game::new(GOOD);
    game.enter();
    game.guest.multiplayer.take_events();
    game.host.multiplayer.leave();
    game.run(20);
    let events = game.guest.multiplayer.take_events();
    let reason = "the game was closed".into();
    assert_eq!(events, [MultiplayerEvent::Disconnected(reason)]);
    assert!(!game.guest.multiplayer.is_online());
}

#[test]
fn mirrored_components_follow_the_host() {
    let mut game = Game::new(BAD);
    game.host.multiplayer.mirror_component("health");
    let wall = game.host.find("wall").unwrap();
    game.host.world.insert(wall, Health(3)).unwrap();
    game.enter();
    let mirrored = game.guest.find("wall").unwrap();
    let health = |game: &Game| game.guest.world.get::<Health>(mirrored).map(|h| h.0);
    assert_eq!(health(&game), Some(3));
    game.host.world.insert(wall, Health(2)).unwrap();
    game.run(90);
    assert_eq!(health(&game), Some(2));
    game.host.world.remove::<Health>(wall);
    game.run(90);
    assert_eq!(health(&game), None);
}

#[test]
fn entities_can_be_attached_to_others() {
    let mut game = Game::new(GOOD);
    game.enter();
    let (falling, wall) = (
        game.host.find("falling").unwrap(),
        game.host.find("wall").unwrap(),
    );
    attach(&mut game.host.world, falling, wall).unwrap();
    game.run(30);
    let mirrored = game.guest.find("falling").unwrap();
    let wall = game.guest.find("wall").unwrap();
    assert_eq!(children(&game.guest.world, wall), [mirrored]);
    detach(&mut game.host.world, falling);
    game.run(30);
    assert!(children(&game.guest.world, wall).is_empty());
    assert!(game.guest.find("falling").is_some());
}

#[test]
fn the_host_can_go_to_another_scene() {
    let mut game = Game::new(GOOD);
    game.enter();
    game.guest.multiplayer.take_events();
    let new = game
        .host
        .load(r#"(entities: [(name: "new", transform: ())])"#);
    let Role::Host(host) = &mut game.host.multiplayer.role else {
        panic!("this is the host");
    };
    host.set_scene(new);
    game.run(30);
    assert!(game.guest.find("new").is_some() && game.guest.find("wall").is_none());
    let events = game.guest.multiplayer.take_events();
    assert!(
        matches!(events[..], [MultiplayerEvent::SceneLoaded(_)]),
        "{events:?}"
    );
}

#[test]
fn scenes_of_others_cannot_use_every_file() {
    let mut side = Side::new(&std::env::temp_dir());
    for path in ["../secret.png", "/etc/secret.png", "assets:../secret.png"] {
        let text = format!(r#"(materials: {{"a": (base_color_texture: "{path}")}})"#);
        let resources = Resources {
            library: &mut side.library,
            renderer: &mut side.renderer,
        };
        let result = side.scenes.load_shared(&text, &mut side.world, resources);
        let error = result.err().unwrap().to_string();
        assert!(error.contains("does not belong to the game"), "{error}");
    }
}

#[test]
fn nothing_happening_takes_little_bandwidth() {
    let mut game = Game::new(GOOD);
    game.enter();
    game.run(240);
    let before = game.network.bytes();
    game.run(300);
    let rate = (game.network.bytes() - before) as f32 / 5.0;
    println!("{rate} bytes per second");
    assert!(rate < 9000.0, "{rate}");
}

#[test]
fn guests_see_every_movement_of_a_body() {
    let scene = r#"(prefabs: {"player": (transform: (), character: ())}, entities: [
        (transform: (), collider: (shape: HalfSpace)),
        (name: "person", transform: (), model: "enemy.glb", animation: (clip: "run"), ragdoll: ()),
    ])"#;
    let assets = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sandbox/assets");
    let mut game = Game::with(GOOD, scene, Path::new(assets));
    game.enter();
    let person = game.guest.find("person").unwrap();
    let original = game.same_on_host(person);
    let bones = ["head", "hand_r", "foot_l", "shin_r"];
    let pose = |world: &World, entity: Entity| {
        bones.map(|bone| bone_transform(world, entity, bone).unwrap().translation)
    };

    // What the guest shows is a little older, but it must have been like that at some point.
    let mut seen: VecDeque<[Vec3; 4]> = VecDeque::new();
    let mut worst: f32 = 0.0;
    for i in 0..240 {
        game.run(1);
        seen.push_front(pose(&game.host.world, original));
        seen.truncate(20);
        if i > 30 {
            let shown = pose(&game.guest.world, person);
            let error = |i: usize| {
                // Between two steps of the host, as a foot moves far in one.
                let (now, before) = (&seen[i / 8], &seen[i / 8 + 1]);
                let then = |k: usize| now[k].lerp(before[k], (i % 8) as f32 / 8.0);
                let errors = shown.iter().enumerate().map(|(k, at)| at.distance(then(k)));
                errors.fold(0.0, f32::max)
            };
            let moments = 0..8 * (seen.len() - 1);
            worst = worst.max(moments.map(error).fold(f32::INFINITY, f32::min));
        }
    }
    assert!(worst < 0.03, "{worst} m");

    let mut ragdoll = game.host.world.get_mut::<Ragdoll>(original).unwrap();
    ragdoll.knock_out(f32::INFINITY);
    drop(ragdoll);
    game.run(300);
    let (there, here) = (
        pose(&game.host.world, original),
        pose(&game.guest.world, person),
    );
    assert!(there[0].y < 0.4, "still stands: {}", there[0]);
    for (a, b) in there.into_iter().zip(here) {
        assert!(a.distance(b) < 0.02, "{a} is shown at {b}");
    }
    let state = game.guest.world.get::<Ragdoll>(person).unwrap().state();
    assert_eq!(state, RagdollState::Down);
}
