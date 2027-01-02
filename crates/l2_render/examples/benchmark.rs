//! Measures how long the renderer takes for a scene with many different things: 4000 objects
//! made of 500 meshes and 200 materials.
//!
//! ```sh
//! cargo run --release -p l2_render --example benchmark
//! cargo run --release -p l2_render --example benchmark -- --empty
//! cargo run --release -p l2_render --example benchmark -- --save some/directory
//! ```
//!
//! With `--empty`, nothing but the sky is drawn, which shows what every frame costs. With
//! `--save`, it writes pictures from several places instead of measuring, to compare two
//! versions of the renderer. `--fog` adds fog, and `--frames 1000` measures longer.
//!
//! Frames follow each other as quickly as possible. A GPU that is always busy may lower its
//! clock, so use `--fps 80` to compare GPU times of versions that are not equally fast.

use std::{
    collections::VecDeque,
    error::Error,
    f32::consts::TAU,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use l2_render::{
    Clouds, ColorSpace, Decal, Fog, GpuContext, Material, MaterialHandle, MeshData, MeshHandle,
    PointLight, Renderer, Sampling, Scene, Sun, TextureData, TextureHandle, Vertex, VertexSkin,
    Wrap, wgpu,
};

const OBJECTS: usize = 4000;
const MESHES: usize = 500;
const MATERIALS: usize = 200;
const TEXTURES: usize = 120;

const SIZE: (u32, u32) = (1280, 720);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Frames before anything is measured, until clocks and caches have settled.
const WARM_UP: usize = 200;
/// How many frames the GPU may be behind, as with a window.
const IN_FLIGHT: usize = 2;

/// Random numbers that are the same every time (SplitMix64).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }

    fn range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn below(&mut self, count: usize) -> usize {
        (self.next() % count as u64) as usize
    }

    fn color(&mut self) -> Vec3 {
        Vec3::new(
            self.range(0.1, 0.9),
            self.range(0.1, 0.9),
            self.range(0.1, 0.9),
        )
    }
}

/// A stone, whose shape is different for each seed.
fn stone(random: &mut Random, rings: u32) -> MeshData {
    let segments = rings * 2;
    let waves: Vec<_> = (0..5)
        .map(|i| {
            let frequency = Vec3::new(
                random.range(-3.0, 3.0),
                random.range(-3.0, 3.0),
                random.range(-3.0, 3.0),
            );
            (frequency * (1.0 + i as f32 * 0.5), random.range(0.0, TAU))
        })
        .collect();
    let place = |u: f32, v: f32| {
        let (sin, cos) = (v * TAU / 2.0).sin_cos();
        let (x, z) = (u * TAU).sin_cos();
        let direction = Vec3::new(sin * x, cos, sin * z);
        let wave = |(frequency, phase): &(Vec3, f32)| (direction.dot(*frequency) + phase).sin();
        direction * (0.5 + 0.06 * waves.iter().map(wave).sum::<f32>())
    };
    let mut mesh = MeshData::default();
    for ring in 0..=rings {
        for segment in 0..=segments {
            let uv = Vec2::new(segment as f32 / segments as f32, ring as f32 / rings as f32);
            // Away from the poles, where the sides have no length.
            let v = uv.y.clamp(0.01, 0.99);
            let along = place(uv.x + 0.002, v) - place(uv.x - 0.002, v);
            let down = place(uv.x, v + 0.002) - place(uv.x, v - 0.002);
            mesh.vertices.push(Vertex {
                position: place(uv.x, uv.y),
                normal: down.cross(along).normalize(),
                uv: uv * 2.0,
            });
        }
    }
    for (ring, segment) in (0..rings).flat_map(|r| (0..segments).map(move |s| (r, s))) {
        let a = ring * (segments + 1) + segment;
        let b = a + segments + 1;
        if ring > 0 {
            mesh.indices.extend([a, b, a + 1]);
        }
        if ring < rings - 1 {
            mesh.indices.extend([a + 1, b, b + 1]);
        }
    }
    mesh
}

/// Spots on a background. `has_holes` makes the background transparent.
fn spots(random: &mut Random, color_space: ColorSpace, has_holes: bool) -> TextureData {
    let size = 64 << random.below(3);
    let cells = 4 << random.below(2);
    let [light, dark] = [random.color(), random.color()].map(|color| match color_space {
        ColorSpace::Srgb => color,
        // For normals, this points mostly outwards, and is as good a roughness as any.
        ColorSpace::Linear => Vec3::new(color.x * 0.3 + 0.35, color.y * 0.3 + 0.35, 0.95),
    });
    let mut pixels = Vec::new();
    for (x, y) in (0..size).flat_map(|y| (0..size).map(move |x| (x, y))) {
        let place = Vec2::new(x as f32, y as f32) / size as f32 * cells as f32;
        let is_spot = (place.fract() - 0.5).length() < 0.35;
        let color = if is_spot { light } else { dark };
        let alpha = if is_spot || !has_holes { 1.0 } else { 0.0 };
        pixels.extend(color.extend(alpha).to_array().map(|x| (x * 255.0) as u8));
    }
    let wraps = [Wrap::Repeat, Wrap::MirroredRepeat, Wrap::ClampToEdge];
    TextureData {
        width: size,
        height: size,
        pixels,
        color_space,
        sampling: Sampling {
            wrap_u: wraps[random.below(3)],
            wrap_v: wraps[random.below(3)],
            pixelated: random.below(8) == 0,
            ..Default::default()
        },
    }
}

/// A column whose upper end bends.
fn bending(random: &mut Random) -> MeshData {
    let mut mesh = stone(random, 20);
    let skin = mesh.vertices.iter().map(|vertex| {
        let upper = (vertex.position.y + 0.5).clamp(0.0, 1.0);
        VertexSkin {
            bones: [0, 1, 0, 0],
            weights: [1.0 - upper, upper, 0.0, 0.0],
        }
    });
    mesh.skin = skin.collect();
    mesh
}

struct World {
    scene: Scene,
    /// Instances that turn around.
    turning: Vec<usize>,
    bending: Vec<(MeshHandle, MaterialHandle, Mat4)>,
    /// How many instances do not bend. Those that do follow after them.
    still: usize,
}

impl World {
    fn new(renderer: &mut Renderer, is_empty: bool) -> Self {
        let mut scene = Scene {
            clouds: Some(Clouds::default()),
            sun: Sun {
                direction: Vec3::new(-0.6, -0.7, -0.4),
                ..Default::default()
            },
            ..Default::default()
        };
        look_from(&mut scene, 0);
        if is_empty {
            return Self {
                scene,
                turning: Vec::new(),
                bending: Vec::new(),
                still: 0,
            };
        }

        let random = &mut Random(1);
        let meshes: Vec<_> = (0..MESHES)
            .map(|i| match i % 10 {
                0 => MeshData::cube(random.range(0.5, 1.0)),
                _ => {
                    let rings = 10 + random.below(30) as u32;
                    stone(random, rings)
                }
            })
            .map(|mesh| renderer.add_mesh(&mesh))
            .collect();
        let mut textures = |color_space, has_holes, count| -> Vec<TextureHandle> {
            let data = (0..count).map(|_| spots(random, color_space, has_holes));
            data.map(|data| renderer.add_texture(&data)).collect()
        };
        let colors = textures(ColorSpace::Srgb, false, TEXTURES / 2);
        let holes = textures(ColorSpace::Srgb, true, TEXTURES / 6);
        let data = textures(ColorSpace::Linear, false, TEXTURES / 3);
        let materials: Vec<_> = (0..MATERIALS)
            .map(|i| {
                let mut pick = |from: &[TextureHandle]| Some(from[random.below(from.len())]);
                let mut material = Material {
                    base_color_texture: pick(&colors),
                    normal_texture: pick(&data).filter(|_| i % 2 == 0),
                    metallic_roughness_texture: pick(&data).filter(|_| i % 3 == 0),
                    double_sided: i % 10 == 1,
                    ..Default::default()
                };
                if i % 10 == 3 {
                    material.base_color_texture = pick(&holes);
                    material.alpha_cutoff = Some(0.5);
                    material.double_sided = i % 20 == 3;
                }
                material.base_color = random.color().extend(1.0);
                material.roughness = random.range(0.2, 1.0);
                material.metallic = if i % 7 == 0 { 1.0 } else { 0.0 };
                material
            })
            .map(|material| renderer.add_material(&material))
            .collect();

        let floor = renderer.add_mesh(&MeshData::plane(Vec2::splat(400.0)));
        let gray = renderer.add_material(&Material::colored(Vec3::splat(0.4)));
        scene.draw(floor, gray, Mat4::IDENTITY);
        let mut turning = Vec::new();
        for i in 0..OBJECTS {
            // Around the middle, closer together in front of the camera.
            let distance = 4.0 + 90.0 * (i as f32 / OBJECTS as f32).sqrt();
            let (sin, cos) = (i as f32 * 2.399_963).sin_cos();
            let size = random.range(0.4, 1.6);
            let position = Vec3::new(
                cos * distance,
                size * 0.5 + random.range(0.0, 2.0),
                sin * distance,
            );
            let mirror = if i % 16 == 5 { -1.0 } else { 1.0 };
            let transform = Mat4::from_scale_rotation_translation(
                Vec3::new(mirror, random.range(0.7, 1.5), 1.0) * size,
                Quat::from_rotation_y(random.range(0.0, TAU)),
                position,
            );
            if i % 20 == 0 {
                turning.push(scene.instances.len());
            }
            let mesh = meshes[random.below(MESHES)];
            scene.draw(mesh, materials[random.below(MATERIALS)], transform);
        }

        // Some that can be seen through.
        let pane = renderer.add_mesh(&MeshData::cube(1.0));
        let glass = [
            Material::glass(Vec3::new(0.4, 0.9, 0.5)),
            Material {
                roughness: 0.3,
                thickness: 0.1,
                ..Material::glass(Vec3::new(0.9, 0.9, 1.0))
            },
            Material {
                blend: true,
                base_color: Vec4::new(0.9, 0.4, 0.2, 0.5),
                double_sided: true,
                ..Default::default()
            },
        ]
        .map(|material| renderer.add_material(&material));
        for i in 0..24 {
            let (sin, cos) = (i as f32 * 2.399_963).sin_cos();
            let distance = 6.0 + i as f32;
            let transform = Mat4::from_scale_rotation_translation(
                Vec3::new(1.5, 2.0, 0.1),
                Quat::from_rotation_y(i as f32),
                Vec3::new(cos * distance, 1.5, sin * distance),
            );
            scene.draw(pane, glass[i % 3], transform);
        }
        let mark = Decal {
            texture: Some(holes[0]),
            ..Default::default()
        };
        for i in 0..20 {
            let position = Vec3::new(i as f32 * 1.5 - 15.0, 0.0, 12.0);
            scene.add_decal(mark, Mat4::from_translation(position));
        }
        for i in 0..12 {
            let (sin, cos) = (i as f32 * 2.399_963).sin_cos();
            let distance = 5.0 + 3.0 * i as f32;
            let light = PointLight {
                color: random.color() * 25.0,
                shadows: i < 4,
                ..Default::default()
            };
            scene.add_light(light, Vec3::new(cos * distance, 3.5, sin * distance));
        }
        let bending = (0..20).map(|i| {
            let (sin, cos) = (i as f32 * 2.399_963 + 1.0).sin_cos();
            let distance = 5.0 + 1.5 * i as f32;
            let mesh = renderer.add_mesh(&bending(random));
            let place = Vec3::new(cos * distance, 1.0, sin * distance);
            (mesh, materials[i * 7], Mat4::from_translation(place))
        });
        Self {
            bending: bending.collect(),
            still: scene.instances.len(),
            scene,
            turning,
        }
    }

    fn update(&mut self, time: f32) {
        self.scene.time = time;
        self.scene.instances.truncate(self.still);
        self.scene.bones.clear();
        for i in &self.turning {
            let transform = &mut self.scene.instances[*i].transform;
            *transform *= Mat4::from_rotation_y(0.01);
        }
        for (i, (mesh, material, place)) in self.bending.iter().enumerate() {
            let angle = (time * 2.0 + i as f32).sin() * 0.5;
            let bones = [Mat4::IDENTITY, Mat4::from_rotation_z(angle)];
            let skin = self.scene.add_skin(&bones);
            self.scene.draw_skinned(*mesh, *material, *place, skin);
        }
    }
}

const PLACES: usize = 6;

fn look_from(scene: &mut Scene, place: usize) {
    let (position, yaw, pitch): (Vec3, f32, f32) = [
        // Sees most of it.
        (Vec3::new(0.0, 22.0, 105.0), 0.0, -0.2),
        (Vec3::new(0.0, 1.7, 16.0), 0.0, 0.0),
        (Vec3::new(4.0, 5.0, 0.0), 2.0, -0.4),
        (Vec3::new(-20.0, 2.0, -12.0), 4.0, -0.1),
        (Vec3::new(0.0, 7.0, 20.0), 0.1, -0.6),
        (Vec3::new(60.0, 1.0, 60.0), 0.8, 0.1),
    ][place];
    scene.camera.position = position;
    scene.camera.rotation = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch);
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut frames = 600;
    let mut directory: Option<PathBuf> = None;
    let mut is_empty = false;
    let mut is_foggy = false;
    let mut shortest = Duration::ZERO;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match argument.as_str() {
            "--empty" => is_empty = true,
            "--fog" => is_foggy = true,
            "--fps" => shortest = Duration::try_from_secs_f32(1.0 / value()?.parse::<f32>()?)?,
            "--frames" => frames = value()?.parse::<usize>()?.max(1),
            "--save" => directory = Some(value()?.into()),
            _ => return Err(format!("unknown argument {argument}").into()),
        }
    }

    let gpu = GpuContext::headless()?;
    let mut renderer = Renderer::new(&gpu, FORMAT);
    let mut world = World::new(&mut renderer, is_empty);
    world.scene.fog = is_foggy.then(Fog::default);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("picture"),
        size: wgpu::Extent3d {
            width: SIZE.0,
            height: SIZE.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&Default::default());

    if let Some(directory) = directory {
        fs::create_dir_all(&directory)?;
        for place in 0..PLACES {
            look_from(&mut world.scene, place);
            world.update(place as f32);
            renderer.render(&view, SIZE, &world.scene);
            save(&gpu, &target, &directory.join(format!("{place}.ppm")))?;
        }
        return Ok(());
    }

    renderer.set_gpu_timing(true);
    let mut submissions = VecDeque::new();
    let mut total = Vec::new();
    let mut cpu: Parts = Vec::new();
    let mut graphics: Parts = Vec::new();
    let mut last = Instant::now();
    for frame in 0..WARM_UP + frames {
        // Sleeping is not precise enough.
        while last.elapsed() < shortest {
            std::hint::spin_loop();
        }
        last = Instant::now();
        world.update(frame as f32 / 60.0);
        let start = Instant::now();
        renderer.render(&view, SIZE, &world.scene);
        let time = start.elapsed();
        let gpu_times = renderer.take_gpu_times();
        submissions.push_back(gpu.queue.submit([]));
        if submissions.len() > IN_FLIGHT {
            gpu.device.poll(wgpu::PollType::Wait {
                submission_index: submissions.pop_front().flatten(),
                timeout: None,
            })?;
        }
        if frame < WARM_UP {
            continue;
        }
        total.push(time);
        add(&mut cpu, renderer.cpu_times());
        if let Some(times) = gpu_times {
            add(&mut graphics, &times);
        }
    }

    let info = gpu.adapter.get_info();
    println!("{} ({:?}), {}x{}", info.name, info.backend, SIZE.0, SIZE.1);
    println!("{:?}", renderer.stats());
    println!("median and 95th percentile of {frames} frames in ms");
    println!("\nprocessor");
    for (name, times) in &mut cpu {
        print_row(name, times);
    }
    print_row("everything", &mut total);
    println!("\nGPU");
    for (name, times) in &mut graphics {
        print_row(name, times);
    }
    let count = graphics.iter().map(|(_, times)| times.len()).min();
    let sum = |i: usize| graphics.iter().map(|(_, times)| times[i]).sum();
    // The parts are sorted by now, so this is the sum of their medians.
    if let Some(count) = count.filter(|count| *count > 0) {
        print_row("everything", &mut [sum(count / 2)]);
    }
    Ok(())
}

/// The names of parts of a frame, and how long they took in each frame.
type Parts = Vec<(&'static str, Vec<Duration>)>;

fn add(parts: &mut Parts, times: &[(&'static str, Duration)]) {
    for (name, time) in times {
        match parts.iter_mut().find(|(known, _)| known == name) {
            Some((_, times)) => times.push(*time),
            None => parts.push((name, vec![*time])),
        }
    }
}

fn print_row(name: &str, times: &mut [Duration]) {
    times.sort();
    let at = |share: f32| {
        let i = (times.len() as f32 * share) as usize;
        times[i.min(times.len() - 1)].as_secs_f64() * 1000.0
    };
    println!("  {name:<30} {:7.3} {:7.3}", at(0.5), at(0.95));
}

/// Writes a picture in the simplest format there is.
fn save(gpu: &GpuContext, texture: &wgpu::Texture, path: &Path) -> Result<(), Box<dyn Error>> {
    let (width, height) = SIZE;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("picture"),
        size: u64::from(width * height * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |_| {});
    gpu.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    })?;
    let pixels = buffer.get_mapped_range(..)?.to_vec();
    let mut file = format!("P6 {width} {height} 255\n").into_bytes();
    file.extend(pixels.chunks_exact(4).flat_map(|pixel| &pixel[..3]));
    fs::write(path, file)?;
    Ok(())
}
