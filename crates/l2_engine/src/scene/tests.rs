//! These need a GPU or a software Vulkan driver such as llvmpipe.

use std::sync::OnceLock;

use glam::{Quat, Vec3};
use l2_render::{GpuContext, ParticleLook, wgpu};

use super::*;
use crate::{
    Light, MeshRenderer, ModelRenderer, PreviousTransform, SoundSource, ViewModel,
    animation::{Animator, BoneAttachment},
    effects::{DecalRenderer, LiquidEmitter, ParticleEmitter},
    hierarchy::{children, detach},
    physics::{Anchor, BodyKind, Collider, Joint, Physics, RigidBody, Rope, Shape, Velocity},
    ragdoll::{BodyPart, Ragdoll},
    test_util::TestDirectory,
};

struct Test {
    directory: TestDirectory,
    world: World,
    library: Library,
    renderer: Renderer,
    scenes: Scenes,
}

/// A component of a game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Health(u32);
impl Component for Health {}

impl Test {
    fn new(name: &str) -> Self {
        static GPU: OnceLock<GpuContext> = OnceLock::new();
        let gpu = GPU
            .get_or_init(|| GpuContext::headless().expect("these tests need a graphics adapter"));
        let mut scenes = Scenes::default();
        scenes.register::<Health>("health");
        Self {
            directory: TestDirectory::new(name),
            world: World::new(),
            library: Library::default(),
            renderer: Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb),
            scenes,
        }
    }

    /// Writes and loads a scene.
    fn load(&mut self, text: &str) -> Result<SceneId, String> {
        self.directory.write("main.ron", text);
        self.load_file("main.ron")
    }

    fn load_file(&mut self, name: &str) -> Result<SceneId, String> {
        let resources = Resources {
            library: &mut self.library,
            renderer: &mut self.renderer,
        };
        let path = self.directory.path().join(name);
        self.scenes
            .load(&path, &mut self.world, resources)
            .map_err(|error| error.kind.to_string())
    }

    fn reload(&mut self, id: SceneId, text: &str) -> Result<(), String> {
        self.directory.write("main.ron", text);
        self.reload_unchanged(id)
    }

    fn reload_unchanged(&mut self, id: SceneId) -> Result<(), String> {
        let resources = Resources {
            library: &mut self.library,
            renderer: &mut self.renderer,
        };
        self.scenes
            .reload(id, &mut self.world, resources)
            .map_err(|error| error.kind.to_string())
    }

    fn save(&mut self, id: SceneId, name: &str) -> String {
        let resources = Resources {
            library: &mut self.library,
            renderer: &mut self.renderer,
        };
        let path = self.directory.path().join(name);
        self.scenes
            .save(id, &path, None, &self.world, resources)
            .unwrap();
        fs::read_to_string(path).unwrap()
    }

    fn find(&self, name: &str) -> Option<Entity> {
        let mut query = self.world.query::<(Entity, &Name)>();
        let mut entities = query.iter();
        entities
            .find(|(_, n)| n.0 == name)
            .map(|(entity, _)| entity)
    }

    #[track_caller]
    fn get<T: Component + Clone>(&self, name: &str) -> T {
        let entity = self.find(name).expect("no such entity");
        self.world
            .get::<T>(entity)
            .expect("no such component")
            .clone()
    }

    #[track_caller]
    fn move_to(&self, name: &str, position: Vec3) {
        let entity = self.find(name).expect("no such entity");
        let mut transform = self.world.get_mut::<Transform>(entity).unwrap();
        transform.translation = position;
    }

    /// The heights of all entities, sorted.
    fn heights(&self) -> Vec<f32> {
        let mut query = self.world.query::<&Transform>();
        let mut heights: Vec<_> = query.iter().map(|t| t.translation.y).collect();
        heights.sort_by(f32::total_cmp);
        heights
    }
}

/// Half a second of silence.
fn wav(samples: u32) -> Vec<u8> {
    let mut file = b"RIFF".to_vec();
    file.extend((36 + samples * 2).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend([1_u16, 1].map(u16::to_le_bytes).as_flattened());
    file.extend([8000_u32, 16000].map(u32::to_le_bytes).as_flattened());
    file.extend([2_u16, 16].map(u16::to_le_bytes).as_flattened());
    file.extend(b"data");
    file.extend((samples * 2).to_le_bytes());
    file.resize(file.len() + samples as usize * 2, 0);
    file
}

/// A tetrahedron whose vertices are in `shape.bin`.
const MODEL: &str = r#"{
    "asset": {"version": "2.0"},
    "scenes": [{"nodes": [0]}],
    "nodes": [{"mesh": 0}],
    "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
    "accessors": [{"bufferView": 0, "componentType": 5126, "count": 12, "type": "VEC3",
                   "min": [0, 0, 0], "max": [1, 1, 1]}],
    "bufferViews": [{"buffer": 0, "byteLength": 144}],
    "buffers": [{"byteLength": 144, "uri": "shape.bin"}]
}"#;

fn tetrahedron(size: f32) -> Vec<u8> {
    let [o, x, y, z] = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z].map(|v| (v * size).to_array());
    let triangles = [o, y, x, o, z, y, o, x, z, x, y, z];
    let numbers = triangles.as_flattened().iter();
    numbers.flat_map(|number| number.to_le_bytes()).collect()
}

const LEVEL: &str = r#"
// Comments are allowed.
(
    materials: {
        "red": (base_color: (1, 0, 0), roughness: 0.25),
    },
    prefabs: {
        "crate": (
            mesh: (shape: Cube(size: 1), material: "red"),
            collider: (),
            rigid_body: (),
            health: 3,
        ),
    },
    entities: [
        (name: "lamp", transform: (translation: (0, 3, 0)), light: (color: (20, 11, 5))),
        (name: "box", prefab: "crate", transform: (translation: (2, 0.5, 0), scale: 2)),
        (
            name: "lift",
            prefab: "crate",
            transform: (rotation: (0, 90, 0), scale: (1, 2, 3)),
            rigid_body: (kind: Kinematic),
        ),
    ],
)
"#;

#[test]
fn scenes_describe_entities() {
    let mut test = Test::new("describe");
    let id = test.load(LEVEL).unwrap();

    let light = test.get::<Light>("lamp").0;
    assert_eq!(light.color, Vec3::new(20.0, 11.0, 5.0));
    assert_eq!(light.range, Light::default().0.range);
    let transform = test.get::<Transform>("box");
    assert_eq!(transform.translation, Vec3::new(2.0, 0.5, 0.0));
    assert_eq!(transform.scale, Vec3::splat(2.0));
    let transform = test.get::<Transform>("lift");
    assert_eq!(transform.scale, Vec3::new(1.0, 2.0, 3.0));
    let turn = Quat::from_rotation_y(90_f32.to_radians());
    assert!(transform.rotation.abs_diff_eq(turn, 1e-6));

    // From the prefab, except for what the entity says itself.
    assert_eq!(test.get::<Health>("lift"), Health(3));
    assert_eq!(test.get::<Collider>("lift"), Collider::cuboid(Vec3::ONE));
    assert_eq!(test.get::<RigidBody>("box"), RigidBody::dynamic());
    assert_eq!(test.get::<RigidBody>("lift").kind, BodyKind::Kinematic);
    let meshes = ["box", "lift"].map(|name| test.get::<MeshRenderer>(name));
    assert_eq!(meshes[0].mesh, meshes[1].mesh);
    assert_eq!(meshes[0].material, meshes[1].material);
    let red = &test.scenes.loaded[&id].contents.materials["red"];
    assert_eq!(red.base_color.to_array(), [1.0, 0.0, 0.0, 1.0]);

    test.scenes.unload(id, &mut test.world);
    assert_eq!(test.world.query::<Entity>().iter().count(), 0);
}

#[test]
fn mistakes_are_explained_and_change_nothing() {
    let mistakes = [
        (
            "(entities: [(health 3)])",
            "line 1, column 20: Expected colon",
        ),
        (
            "(\n  entities: [\n    (helth: 3),\n  ],\n)",
            "line 3, column 13: unknown component `helth`; there are name, transform",
        ),
        (
            "(\n entities: [(transform: (\n  scal: 3,\n ))],\n)",
            "line 3, column 3: transform: Unexpected field named `scal`",
        ),
        (
            "(entities: [(health: -3)])",
            "line 1, column 23: health: Integer is out of bounds",
        ),
        (
            "(entities: [(health: 1, health: 2)])",
            "`health` occurs twice",
        ),
        (
            "(entities: [(prefab: \"tree\")])",
            "line 1, column 22: there is no prefab `tree`",
        ),
        (
            "(entities: [(\n children: [\n  (), (children: [(health: -3)]),\n ],\n)])",
            "line 3, column 29: health: Integer is out of bounds",
        ),
        (
            "(entities: [(children: [(helth: 3)])])",
            "line 1, column 33: unknown component `helth`",
        ),
        (
            "(prefabs: {\"b\": (prefab: \"a\"), \"a\": ()})",
            "line 1, column 26: there is no prefab `a`; prefabs can use those above them",
        ),
        (
            "(entities: [(mesh: (shape: Cube(size: 1), material: \"blue\"))])",
            "line 1, column 20: mesh: there is no material `blue`",
        ),
        (
            "(entities: [(), (model: \"none.glb\")])",
            "line 1, column 25: model: could not load",
        ),
        (
            "(materials: {\"wood\": (base_color_texture: \"none.png\")})",
            "material `wood`: could not load",
        ),
    ];
    let mut test = Test::new("mistakes");
    let id = test.load(LEVEL).unwrap();
    for (text, expected) in mistakes {
        let error = test.reload(id, text).unwrap_err();
        assert!(error.contains(expected), "{text}\n{error}");
        assert!(test.load_file("main.ron").is_err());
        assert_eq!(test.world.query::<&Name>().iter().count(), 3);
    }
    test.reload(id, "()").unwrap();
    assert_eq!(test.world.query::<Entity>().iter().count(), 0);
}

#[test]
fn reloading_changes_only_what_is_different() {
    let mut test = Test::new("differences");
    let id = test.load(LEVEL).unwrap();
    let entities = ["lamp", "box", "lift"].map(|name| test.find(name));
    let fallen = Vec3::new(9.0, 8.0, 7.0);
    test.move_to("box", fallen);
    test.move_to("lamp", fallen);

    // Comments, order and formatting do not matter, nor how a number is written.
    let lamp =
        r#"(name: "lamp", transform: (translation: (0, 3, 0)), light: (color: (20, 11, 5))),"#;
    let moved = LEVEL.replace(lamp, "").replace(
        "    ],\n)",
        "(light: (color: (20, 11, 5)), /* here */ name: \"lamp\", transform: (translation: (0.0, 3., 0))),    ],\n)",
    );
    test.reload(id, &moved).unwrap();
    assert_eq!(test.get::<Transform>("lamp").translation, fallen);

    // A changed prefab affects its entities, but they stay where they are.
    let changed = LEVEL
        .replace("health: 3", "health: 5")
        .replace("rigid_body: (),", "velocity: (linear: (1, 0, 0)),")
        .replace("(0, 3, 0)", "(0, 4, 0)");
    test.reload(id, &changed).unwrap();
    assert_eq!(["lamp", "box", "lift"].map(|n| test.find(n)), entities);
    assert_eq!(test.get::<Health>("box"), Health(5));
    assert_eq!(test.get::<Velocity>("box").linear, Vec3::X);
    assert!(test.world.get::<RigidBody>(entities[1].unwrap()).is_none());
    assert_eq!(test.get::<RigidBody>("lift").kind, BodyKind::Kinematic);
    assert_eq!(test.get::<Transform>("box").translation, fallen);
    assert_eq!(test.get::<Transform>("lamp").translation, Vec3::Y * 4.0);
}

#[test]
fn moved_entities_do_not_slide_to_their_new_place() {
    let mut test = Test::new("jump");
    let id = test.load(LEVEL).unwrap();
    let entity = test.find("box").unwrap();
    let previous = PreviousTransform(test.get("box"));
    test.world.insert(entity, previous).unwrap();
    test.reload(id, &LEVEL.replace("(2, 0.5, 0)", "(2, 6, 0)"))
        .unwrap();
    let previous = test.get::<PreviousTransform>("box").0;
    assert_eq!(previous.translation.y, 6.0);
}

#[test]
fn entities_that_the_game_removed_stay_away_until_edited() {
    let mut test = Test::new("removed");
    let id = test.load(LEVEL).unwrap();
    let entity = test.find("box").unwrap();
    test.world.despawn(entity).unwrap();
    test.reload(id, &LEVEL.replace("20, 11, 5", "1, 1, 1"))
        .unwrap();
    assert_eq!(test.find("box"), None);
    test.reload(id, &LEVEL.replace("(2, 0.5, 0)", "(2, 6, 0)"))
        .unwrap();
    assert_eq!(test.get::<Transform>("box").translation.y, 6.0);
    assert_eq!(test.get::<Health>("box"), Health(3));
}

#[test]
fn entities_without_a_name_are_recognized() {
    let mut test = Test::new("unnamed");
    let level = |heights: &[f32]| {
        let entity = |y| format!("(transform: (translation: (0, {y}, 0)), health: 1),");
        let entities: String = heights.iter().map(entity).collect();
        format!("(entities: [{entities}])")
    };
    let id = test.load(&level(&[1.0, 2.0, 3.0])).unwrap();
    for (transform, health) in test.world.query::<(&Transform, &mut Health)>().iter() {
        health.0 = transform.translation.y as u32 * 10;
    }

    // The first is gone, the last was edited and one is new. The health shows which
    // entities these were.
    test.reload(id, &level(&[2.0, 4.0])).unwrap();
    let mut entities: Vec<_> = test
        .world
        .query::<(&Transform, &Health)>()
        .iter()
        .map(|(transform, health)| (transform.translation.y, health.0))
        .collect();
    entities.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(entities[0], (2.0, 20));
    assert_eq!(entities[1].0, 4.0);
    assert_ne!(entities[1].1, 1);

    test.reload(id, &level(&[5.0, 2.0, 4.0])).unwrap();
    assert_eq!(test.heights(), [2.0, 4.0, 5.0]);
    let query = &mut test.world.query::<&Health>();
    assert_eq!(query.iter().filter(|health| health.0 == 1).count(), 1);
}

#[test]
fn saved_scenes_can_be_loaded_again() {
    let mut test = Test::new("save");
    test.directory.write("shape.gltf", MODEL);
    test.directory.write("shape.bin", tetrahedron(1.0));
    test.directory.write("hum.wav", wav(4000));
    let level = LEVEL.replace(
        "    ],\n)",
        r#"(
            name: "bell",
            model: "shape.gltf",
            collider: (shape: ConvexHull("shape.gltf"), sensor: true),
            sound_source: (sound: "hum.wav", volume: 0.5),
        ),
    ],
)"#,
    );
    let id = test.load(&level).unwrap();
    test.move_to("box", Vec3::new(9.0, 0.1, 7.0));
    let resting = Transform {
        rotation: Quat::from_rotation_x(1.5),
        ..Default::default()
    };
    let thrown = (resting, Health(1), Name("thrown".into()));
    let world = &mut test.world;
    let thrown = test
        .scenes
        .spawn_prefab(id, "crate", thrown, world)
        .unwrap();
    test.world.remove::<RigidBody>(thrown);
    // Not part of the scene.
    test.world.spawn((Name("player".into()), resting));

    let text = test.save(id, "saves/one.ron");
    assert!(text.contains("\"../hum.wav\""), "{text}");
    test.scenes.unload(id, &mut test.world);
    assert_eq!(test.world.query::<&Name>().iter().count(), 1);
    let id = test.load_file("saves/one.ron").unwrap();

    assert_eq!(test.world.query::<&Name>().iter().count(), 6);
    assert_eq!(
        test.get::<Transform>("box").translation,
        Vec3::new(9.0, 0.1, 7.0)
    );
    let rotation = test.get::<Transform>("thrown").rotation;
    assert!(rotation.abs_diff_eq(resting.rotation, 1e-6), "{rotation}");
    assert_eq!(test.get::<Health>("thrown"), Health(1));
    let thrown = test.find("thrown").unwrap();
    assert!(test.world.get::<RigidBody>(thrown).is_none());
    assert_eq!(test.get::<Light>("lamp").0.color.y, 11.0);
    assert_eq!(test.get::<SoundSource>("bell").volume, 0.5);
    assert!(test.get::<Collider>("bell").sensor);
    assert_eq!(test.get::<ModelRenderer>("bell").0.parts().len(), 1);

    // Saving what was just loaded gives the same file.
    assert_eq!(test.save(id, "saves/two.ron"), text);
}

/// Something that the game makes a shape for.
#[derive(Clone, Debug, PartialEq)]
struct Shard(f32);
impl Component for Shard {}

impl SceneComponent for Shard {
    type Data = f32;
    const MAKES: &'static [&'static str] = &["mesh", "collider"];

    fn load(size: f32, _: &mut LoadContext) -> Result<Self, crate::BoxError> {
        Ok(Self(size))
    }

    fn save(&self, _: &SaveContext) -> Option<f32> {
        Some(self.0)
    }
}

#[test]
fn saved_games_contain_what_the_game_has_added() {
    let mut test = Test::new("save_game");
    test.scenes.register::<Shard>("shard");
    let id = test.load(LEVEL).unwrap();
    assert_eq!(test.scenes.state::<Health>(id).unwrap(), None);

    let mesh = test.get::<MeshRenderer>("box");
    let shard = (
        Name("shard".into()),
        Transform::default(),
        mesh,
        Shard(0.25),
    );
    let shard = test.world.spawn(shard);
    test.scenes.add(shard, id, &mut test.world);
    let place = Transform::from_translation(Vec3::Y);
    let mark = test.world.spawn((
        Name("mark".into()),
        place,
        Parent(test.find("box").unwrap()),
    ));
    test.scenes.add(mark, id, &mut test.world);

    let state = format::to_text(&Health(7)).unwrap();
    let path = test.directory.path().join("saves/one.ron");
    let resources = Resources {
        library: &mut test.library,
        renderer: &mut test.renderer,
    };
    let saved = test
        .scenes
        .save(id, &path, Some(state), &test.world, resources);
    saved.unwrap();
    test.scenes.unload(id, &mut test.world);
    assert!(!test.world.contains(shard) && !test.world.contains(mark));

    let id = test.load_file("saves/one.ron").unwrap();
    assert_eq!(test.scenes.state(id).unwrap(), Some(Health(7)));
    assert!(test.scenes.state::<String>(id).is_err());
    assert_eq!(test.get::<Shard>("shard"), Shard(0.25));
    let shard = test.find("shard").unwrap();
    assert!(test.world.get::<MeshRenderer>(shard).is_none());
    assert_eq!(test.get::<Parent>("mark").0, test.find("box").unwrap());
    assert_eq!(test.get::<Transform>("mark"), place);

    // Saving without a state keeps the old one.
    let text = test.save(id, "saves/two.ron");
    assert!(text.contains("state: 7,"), "{text}");
}

#[test]
fn saved_games_find_the_assets_from_anywhere() {
    let mut test = Test::new("save_assets");
    fs::create_dir(test.directory.path().join("assets")).unwrap();
    test.library.assets = test.directory.path().join("assets");
    test.directory.write("assets/shape.gltf", MODEL);
    test.directory.write("assets/shape.bin", tetrahedron(1.0));
    let level = r#"(entities: [(name: "bell", model: "shape.gltf")])"#;
    test.directory.write("assets/main.ron", level);
    let id = test.load_file("assets/main.ron").unwrap();
    let text = test.save(id, "assets/copy.ron");
    assert!(text.contains("model: \"shape.gltf\""), "{text}");
    let text = test.save(id, "saves/one.ron");
    assert!(text.contains("model: \"assets:shape.gltf\""), "{text}");
    let id = test.load_file("saves/one.ron").unwrap();
    assert_eq!(test.save(id, "saves/two.ron"), text);
}

#[test]
fn preloaded_files_do_not_have_to_be_read_again() {
    let mut test = Test::new("preload");
    let (shape, bytes) = ("shape.gltf", "shape.bin");
    test.directory.write(shape, MODEL);
    test.directory.write(bytes, tetrahedron(1.0));
    test.directory.write("hum.wav", wav(4000));
    test.directory.write("broken.wav", "noise");
    let level = r#"(entities: [(
        name: "bell",
        model: "shape.gltf",
        collider: (shape: ConvexHull("shape.gltf")),
        sound_source: (sound: "hum.wav"),
    ), (name: "broken.wav"), (name: "missing.wav")])"#;
    let level = test.directory.write("main.ron", level);
    let preload = test.library.preload(&[level]);
    let start = std::time::Instant::now();
    while !preload.is_finished() {
        assert!(start.elapsed().as_secs() < 60, "it never finishes");
        let before = preload.progress();
        let time = std::time::Duration::from_micros(1);
        test.library.receive(time, &mut test.renderer);
        assert!(preload.progress() >= before);
    }
    assert_eq!(preload.progress(), 1.0);

    // Whoever loads the scene does not notice that they are gone.
    for file in [shape, bytes, "hum.wav"] {
        fs::remove_file(test.directory.path().join(file)).unwrap();
    }
    test.load_file("main.ron").unwrap();
    assert_eq!(test.get::<ModelRenderer>("bell").0.parts().len(), 1);
    let bell = test.get::<Collider>("bell").shape;
    assert!(matches!(bell, Shape::ConvexHull(_)));

    // Nothing is left to do for files that are known.
    drop(preload);
    let level = test.directory.path().join("main.ron");
    test.directory.write("broken.wav", wav(1));
    let preload = test.library.preload(&[level]);
    assert!(!preload.is_finished());
    drop(preload);
    test.library
        .receive(std::time::Duration::ZERO, &mut test.renderer);
}

#[test]
fn saving_over_the_file_of_a_scene_is_not_a_change() {
    let mut test = Test::new("save_over");
    let id = test.load(LEVEL).unwrap();
    test.scenes
        .spawn_prefab(id, "crate", Name("new".into()), &mut test.world)
        .unwrap();
    test.move_to("box", Vec3::ONE);
    let text = test.save(id, "main.ron");
    test.move_to("box", Vec3::ZERO);
    let entities: Vec<_> = test.world.query::<Entity>().iter().collect();
    test.reload_unchanged(id).unwrap();
    assert_eq!(test.get::<Transform>("box").translation, Vec3::ZERO);
    assert_eq!(
        test.world.query::<Entity>().iter().collect::<Vec<_>>(),
        entities
    );

    test.reload(id, &text.replace("health: 3", "health: 4"))
        .unwrap();
    assert_eq!(test.get::<Health>("new"), Health(4));
}

#[test]
fn replaced_files_change_whatever_uses_them() {
    let mut test = Test::new("assets");
    test.directory.write("shape.gltf", MODEL);
    let shape = test.directory.write("shape.bin", tetrahedron(1.0));
    let hum = test.directory.write("hum.wav", wav(4000));
    let level = r#"(entities: [(
        name: "bell",
        model: "shape.gltf",
        collider: (shape: ConvexHull("shape.gltf")),
        sound_source: (sound: "hum.wav"),
    )])"#;
    test.load(level).unwrap();
    // The game can hold on to these as well.
    let sound = test.get::<SoundSource>("bell").sound;
    let Shape::ConvexHull(geometry) = test.get::<Collider>("bell").shape else {
        panic!("wrong shape");
    };
    let before = format!("{geometry:?}");

    test.directory.write("hum.wav", wav(8000));
    assert!(test.library.reload(&hum, &mut test.renderer).unwrap());
    assert_eq!(sound.duration().as_secs_f32(), 1.0);
    // The model consists of two files.
    test.directory.write("shape.bin", tetrahedron(2.0));
    assert!(test.library.reload(&shape, &mut test.renderer).unwrap());
    assert_ne!(format!("{geometry:?}"), before);

    test.directory.write("hum.wav", "noise");
    assert!(test.library.reload(&hum, &mut test.renderer).is_err());
    assert_eq!(sound.duration().as_secs_f32(), 1.0);
    let other = test.directory.write("other.wav", wav(1));
    assert!(!test.library.reload(&other, &mut test.renderer).unwrap());
}

#[test]
fn scenes_wait_for_missing_files() {
    let mut test = Test::new("missing");
    let id = test.load(LEVEL).unwrap();
    let hum = test.directory.path().join("hum.wav");
    let changed = [hum.clone()];
    assert!(test.scenes.affected(&changed).is_empty());

    let level = r#"(entities: [(name: "bell", sound_source: (sound: "hum.wav"))])"#;
    test.reload(id, level).unwrap_err();
    test.directory.write("hum.wav", wav(4000));
    assert_eq!(test.scenes.affected(&changed).len(), 1);
    test.reload_unchanged(id).unwrap();
    assert!(test.find("bell").is_some());
    assert!(test.scenes.affected(&changed).is_empty());
}

const CARS: &str = r#"(
    prefabs: {
        "wheel": (collider: (shape: Sphere(radius: 0.3)), health: 1),
        "car": (
            health: 10,
            children: [
                (prefab: "wheel", transform: (translation: (0, 0, 1))),
                (name: "lamp", transform: (translation: (0, 1, 0)), children: [(name: "bulb", health: 2)]),
            ],
        ),
        "truck": (prefab: "car", health: 20, children: [(name: "trailer", transform: ())]),
    },
    entities: [
        (name: "car", prefab: "car", transform: (translation: (5, 0, 0))),
        (
            name: "truck",
            prefab: "truck",
            transform: (translation: (0, 0, 7)),
            children: [
                (name: "lamp", transform: (translation: (0, 2, 0))),
                (name: "flag", transform: (translation: (0, 3, 0))),
            ],
        ),
    ],
)"#;

impl Test {
    /// The descendants of an entity, as names or `?`, with their heights in the world,
    /// in alphabetical order.
    fn tree(&self, entity: Entity) -> String {
        let name = self.world.get::<Name>(entity);
        let name = name.map_or("?".to_owned(), |name| name.0.clone());
        let height = world_transform(&self.world, entity).unwrap().translation.y;
        let children = children(&self.world, entity).into_iter();
        let mut children: Vec<_> = children.map(|child| self.tree(child)).collect();
        children.sort();
        format!("{name} {height} [{}]", children.join(", "))
    }

    #[track_caller]
    fn child(&self, parent: &str, name: &str) -> Entity {
        let parent = self.find(parent).expect("no such parent");
        let named = |entity: &Entity| {
            let known = self.world.get::<Name>(*entity);
            known.is_some_and(|known| known.0 == name)
        };
        let mut children = children(&self.world, parent).into_iter();
        children.find(named).expect("no such child")
    }

    fn count(&self) -> usize {
        self.world.query::<Entity>().iter().count()
    }
}

#[test]
fn entities_have_children() {
    let mut test = Test::new("children");
    let id = test.load(CARS).unwrap();
    let [car, truck] = ["car", "truck"].map(|name| test.find(name).unwrap());
    assert_eq!(test.tree(car), "car 0 [? 0 [], lamp 1 [bulb 1 []]]");
    // The lamp was changed, the others were added.
    let expected = "truck 0 [? 0 [], flag 3 [], lamp 2 [bulb 2 []], trailer 0 []]";
    assert_eq!(test.tree(truck), expected);
    assert_eq!(test.get::<Health>("truck"), Health(20));
    let wheel = children(&test.world, truck)[0];
    assert_eq!(test.world.get::<Health>(wheel).unwrap().0, 1);
    let place = world_transform(&test.world, wheel).unwrap().translation;
    assert_eq!(place, Vec3::new(0.0, 0.0, 8.0));

    let bundle = Name("new".into());
    let new = test.scenes.spawn_prefab(id, "car", bundle, &mut test.world);
    assert_eq!(
        test.tree(new.unwrap()),
        "new 0 [? 0 [], lamp 1 [bulb 1 []]]"
    );

    test.scenes.unload(id, &mut test.world);
    assert_eq!(test.count(), 0);
}

#[test]
fn reloading_updates_children() {
    let mut test = Test::new("reload_children");
    let id = test.load(CARS).unwrap();
    let [car, truck] = ["car", "truck"].map(|name| test.find(name).unwrap());
    let lamps = ["car", "truck"].map(|name| test.child(name, "lamp"));
    let trailer = test.child("truck", "trailer");
    test.move_to("car", Vec3::Y * 10.0);
    test.world
        .get_mut::<Transform>(trailer)
        .unwrap()
        .translation
        .y = 0.5;

    // Only what comes from the changed line is different. The lamp of the truck has a
    // place of its own.
    let text = CARS
        .replace("(translation: (0, 1, 0))", "(translation: (0, 4, 0))")
        .replace("(name: \"flag\", transform: (translation: (0, 3, 0))),", "")
        .replace("health: 2)]", "health: 2), (name: \"switch\")]");
    test.reload(id, &text).unwrap();
    let expected = "car 10 [? 10 [], lamp 14 [bulb 14 [], switch 14 []]]";
    assert_eq!(test.tree(car), expected);
    let expected = "truck 0 [? 0 [], lamp 2 [bulb 2 [], switch 2 []], trailer 0.5 []]";
    assert_eq!(test.tree(truck), expected);
    let now = ["car", "truck"].map(|name| test.child(name, "lamp"));
    assert_eq!(now, lamps);

    // Removing an entity removes everything below it.
    let count = test.count();
    let text = text.replace(
        "(name: \"car\", prefab: \"car\", transform: (translation: (5, 0, 0))),",
        "",
    );
    test.reload(id, &text).unwrap();
    assert_eq!(test.count(), count - 5);
    assert_eq!(test.find("car"), None);
}

#[test]
fn reloading_respects_what_the_game_did_with_children() {
    let mut test = Test::new("game_children");
    let id = test.load(CARS).unwrap();
    let car = test.find("car").unwrap();
    let lamp = test.child("car", "lamp");
    detach(&mut test.world, lamp);
    let wheel = children(&test.world, car)[0];
    test.world.despawn(wheel).unwrap();

    let text = CARS.replace("health: 10", "health: 11");
    test.reload(id, &text).unwrap();
    assert_eq!(test.tree(car), "car 0 []");
    assert!(test.world.contains(lamp));
    // The wheel comes back when it is edited. The lamp stays detached.
    test.reload(id, &text.replace("health: 1)", "health: 3)"))
        .unwrap();
    assert_eq!(test.tree(car), "car 0 [? 0 []]");
    assert_eq!(test.tree(lamp), "lamp 1 [bulb 1 []]");
}

#[test]
fn saved_children_can_be_loaded_again() {
    let mut test = Test::new("save_children");
    let id = test.load(CARS).unwrap();
    let text = test.save(id, "unchanged.ron");
    // Children that are like those of the prefab are not mentioned.
    let entities = text.split_once("entities:").unwrap().1;
    for (word, count) in [
        ("prefab:", 2),
        ("lamp", 1),
        ("bulb", 0),
        ("trailer", 0),
        ("flag", 1),
    ] {
        assert_eq!(entities.matches(word).count(), count, "{word}\n{text}");
    }

    // A bulb deep inside is different, a truck has lost a wheel, a car was attached to it
    // and another one is on something that is not part of the scene.
    let bulb = children(&test.world, test.child("car", "lamp"))[0];
    test.world.get_mut::<Health>(bulb).unwrap().0 = 77;
    let truck = test.find("truck").unwrap();
    let wheel = children(&test.world, truck)[0];
    test.world.despawn(wheel).unwrap();
    let ship = test
        .world
        .spawn(Transform::from_translation(Vec3::Y * 100.0));
    for (name, parent) in [("towed", truck), ("cargo", ship)] {
        let place = Transform::from_translation(Vec3::Y * 5.0);
        let bundle = (Name(name.into()), Parent(parent), place);
        let world = &mut test.world;
        test.scenes.spawn_prefab(id, "car", bundle, world).unwrap();
    }
    let expected = [
        "car 0 [? 0 [], lamp 1 [bulb 1 []]]",
        "truck 0 [flag 3 [], lamp 2 [bulb 2 []], towed 5 [? 5 [], lamp 6 [bulb 6 []]], trailer 0 []]",
        "cargo 105 [? 105 [], lamp 106 [bulb 106 []]]",
    ];
    let trees = |test: &Test| ["car", "truck", "cargo"].map(|n| test.tree(test.find(n).unwrap()));
    assert_eq!(trees(&test), expected);

    let text = test.save(id, "one.ron");
    test.scenes.unload(id, &mut test.world);
    assert_eq!(test.count(), 1);
    let id = test.load_file("one.ron").unwrap();
    assert_eq!(trees(&test), expected, "{text}");
    let bulb = children(&test.world, test.child("car", "lamp"))[0];
    assert_eq!(test.world.get::<Health>(bulb).unwrap().0, 77);
    let car = text
        .split_once("entities:")
        .unwrap()
        .1
        .split_once("truck")
        .unwrap()
        .0;
    assert!(
        car.contains("prefab: \"car\"") && !car.contains("collider"),
        "{text}"
    );
    assert_eq!(test.save(id, "two.ron"), text);
}

#[test]
fn saving_over_the_file_keeps_track_of_children() {
    let mut test = Test::new("save_over_children");
    let id = test.load(CARS).unwrap();
    let truck = test.find("truck").unwrap();
    let wheel = children(&test.world, truck)[0];
    test.world.despawn(wheel).unwrap();
    let bundle = (Name("towed".into()), Parent(truck));
    let world = &mut test.world;
    test.scenes.spawn_prefab(id, "car", bundle, world).unwrap();
    let flag = test.child("truck", "flag");

    let text = test.save(id, "main.ron");
    let entities = |test: &Test| test.world.query::<Entity>().iter().collect::<Vec<_>>();
    let before = entities(&test);
    test.reload_unchanged(id).unwrap();
    assert_eq!(entities(&test), before);
    test.reload(id, &text.replace("(0.0, 3.0, 0.0)", "(0.0, 9.0, 0.0)"))
        .unwrap();
    assert_eq!(entities(&test), before);
    assert_eq!(
        test.world.get::<Transform>(flag).unwrap().translation.y,
        9.0
    );
    assert_eq!(
        test.save(id, "main.ron"),
        text.replace("(0.0, 3.0, 0.0)", "(0.0, 9.0, 0.0)")
    );
}

#[test]
fn ragdolls_can_name_their_bones() {
    let mut test = Test::new("ragdoll");
    let id = test.load(
        r#"(entities: [
            (name: "usual", ragdoll: ()),
            (name: "giant", ragdoll: (mass: 300, bones: {LeftHand: "claw", Head: "neck 1"})),
        ])"#,
    );
    let text = test.save(id.unwrap(), "saved.ron");
    assert!(text.contains(r#"LeftHand: "claw""#), "{text}");
    assert_eq!(test.get::<Ragdoll>("usual"), Ragdoll::default());
    let giant = test.get::<Ragdoll>("giant");
    assert_eq!((giant.mass, giant.strength), (300.0, 1.0));
    assert_eq!(giant.bones[&BodyPart::Head], "neck 1");
    let problem = test.load(r#"(entities: [(ragdoll: (bones: {Tail: "tail"}))])"#);
    assert!(problem.unwrap_err().contains("Tail"));
}

#[test]
fn characters_keep_their_animation_and_what_they_hold() {
    let mut test = Test::new("animation");
    let model = MODEL.replace(
        "{\"mesh\": 0}",
        "{\"mesh\": 0, \"name\": \"hand\", \"translation\": [0, 5, 0]}",
    );
    test.directory.write("shape.gltf", model);
    test.directory.write("shape.bin", tetrahedron(1.0));
    let id = test
        .load(
            r#"(entities: [(
                name: "person",
                model: "shape.gltf",
                animation: (clip: "walk", speed: 2),
                children: [(name: "sword", bone: "hand", transform: (translation: (0, 1, 0)))],
            )])"#,
        )
        .unwrap();
    let height = |test: &Test, name| {
        let entity = test.find(name).unwrap();
        world_transform(&test.world, entity).unwrap().translation.y
    };
    assert_eq!(height(&test, "sword"), 6.0);
    let person = test.find("person").unwrap();
    let mut animator = Animator::default();
    animator.play_once("jump", 0.0);
    animator.set_time(0.25);
    test.world.insert(person, animator).unwrap();

    let text = test.save(id, "saved.ron");
    test.scenes.unload(id, &mut test.world);
    test.load_file("saved.ron").unwrap();
    let animator = test.get::<Animator>("person");
    assert_eq!((animator.clip(), animator.time()), ("jump", 0.25), "{text}");
    assert!(!animator.looping());
    assert_eq!(test.get::<BoneAttachment>("sword").0, "hand");
    assert_eq!(height(&test, "sword"), 6.0);
}

#[test]
fn effects_can_be_saved_and_loaded_again() {
    let mut test = Test::new("effects");
    // One red pixel.
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 2,
        0, 0, 0, 144, 119, 83, 222, 0, 0, 0, 12, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0, 0,
        3, 1, 1, 0, 201, 254, 146, 239, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    test.directory.write("poster.png", png);
    let text = r#"(entities: [
        (name: "tap", transform: (), liquid: (flow: 0.5, liquid: (stain_lifetime: inf))),
        (name: "chimney", transform: (), particles: (rate: 20, burst: (count: 2, bounce: 0.5))),
        (name: "fire", transform: (), particles: (burst: (look: Flame))),
        (name: "wall", transform: (), decal: (texture: "poster.png", roughness: 0.25)),
        (name: "gun", transform: (), view_model: ()),
    ])"#;
    let id = test.load(text).unwrap();
    let check = |test: &Test| {
        let tap = test.get::<LiquidEmitter>("tap");
        assert_eq!((tap.flow, tap.enabled), (0.5, true));
        assert_eq!(tap.liquid.stain_lifetime, f32::INFINITY);
        let chimney = test.get::<ParticleEmitter>("chimney");
        assert_eq!((chimney.rate, chimney.burst.count), (20.0, 2));
        assert_eq!(chimney.burst.bounce, Some(0.5));
        let fire = test.get::<ParticleEmitter>("fire");
        assert_eq!(fire.burst.look, ParticleLook::Flame);
        let decal = test.get::<DecalRenderer>("wall").0;
        assert!(decal.texture.is_some());
        assert_eq!(decal.roughness, 0.25);
        test.get::<ViewModel>("gun");
    };
    check(&test);
    let saved = test.save(id, "saved.ron");
    assert!(saved.contains("poster.png"), "{saved}");
    let mut again = Test::new("effects_again");
    again.directory.write("poster.png", png);
    again.load(&saved).unwrap();
    check(&again);
}

#[test]
fn doors_and_ropes_can_be_saved_while_they_move() {
    let mut test = Test::new("doors");
    let text = r#"(
        materials: { "hemp": (roughness: 0.9) },
        entities: [
            (
                name: "door",
                transform: (translation: (2, 1, 0)),
                rigid_body: (),
                joint: (
                    kind: Hinge(axis: (0, 1, 0), range: (-100, 100)),
                    motor: (goal: Speed(60), force: 1000),
                ),
                children: [(transform: (translation: (0.5, 0, 0)), collider: (shape: Cuboid(size: (1, 1.8, 0.05))))],
            ),
            (name: "cargo", transform: (translation: (5, 1, 0)), collider: (), rigid_body: (),
             rope: (at: (0, 0.5, 0), to: Point((5, 3, 0)), material: "hemp")),
            (name: "hook", transform: (translation: (5.5, 3, 0)),
             rope: (to: Body(to: Named("cargo"), at: (0.5, 0.5, 0)), radius: 0.02)),
            (name: "wheel", transform: (translation: (9, 1, 0)), collider: (), rigid_body: (),
             joint: (to: Named("door"), kind: Ball, strength: 900)),
        ],
    )"#;
    let id = test.load(text).unwrap();
    assert!(test.get::<Rope>("cargo").material.is_some());
    assert_eq!(test.get::<Joint>("wheel").strength, 900.0);
    assert_eq!(test.get::<Joint>("wheel").to, Anchor::Named("door".into()));

    let mut physics = Physics::default();
    let mut run = |world: &mut World, steps: usize| {
        for _ in 0..steps {
            physics.step(world, 1.0 / 60.0);
        }
    };
    let door = test.find("door").unwrap();
    test.world.remove::<Joint>(test.find("wheel").unwrap());
    run(&mut test.world, 60);
    let saved = test.save(id, "saved.ron");

    let mut again = Test::new("doors_again");
    again.load(&saved).unwrap();
    assert_eq!(again.get::<Joint>("door"), test.get::<Joint>("door"));
    assert!(again.get::<Joint>("door").rest.is_some());
    assert_eq!(again.get::<Rope>("hook"), test.get::<Rope>("hook"));
    let mut others = Physics::default();
    others.step(&mut again.world, 1.0 / 60.0);
    let copy = again.find("door").unwrap();
    let angle = others.joint_position(copy).unwrap();
    assert!((50.0..70.0).contains(&angle), "{angle}");
    run(&mut test.world, 1);
    let original = physics.joint_position(door).unwrap();
    assert!((angle - original).abs() < 2.0, "{angle} {original}");
}

#[test]
fn new_code_can_register_its_components_again() {
    let mut scenes = Scenes::default();
    let register = |scenes: &mut Scenes| {
        scenes.register::<Health>("health");
        scenes.register::<Shard>("shard");
    };
    register(&mut scenes);
    let names = |scenes: &Scenes| -> Vec<_> {
        scenes
            .types
            .iter()
            .map(|known| known.name.clone())
            .collect()
    };
    let before = names(&scenes);
    scenes.register_again();
    register(&mut scenes);
    assert_eq!(names(&scenes), before);
    // But only once.
    let twice = || scenes.register::<Health>("health");
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(twice)).is_err());
}
