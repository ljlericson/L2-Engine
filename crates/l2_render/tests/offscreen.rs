//! Renders to a texture and checks the resulting pixels. Needs a GPU or a
//! software Vulkan driver such as llvmpipe.

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use l2_render::{
    Atmosphere, Camera, Canvas, CanvasVertex, Clouds, ColorSpace, Decal, Fog, GpuContext, Liquid,
    LiquidBurst, Material, MaterialHandle, MeshData, Paint, ParticleBurst, ParticleLook,
    PointLight, Quality, Rect, Renderer, Sampling, Scene, Sky, Solid, SolidShape, Sun, TextureData,
    TextureHandle, ToneMapping, VertexSkin, wgpu,
};

const SIZE: u32 = 64; // 64 * 4 bytes is exactly the required 256-byte row alignment.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Harness {
    gpu: GpuContext,
    renderer: Renderer,
}

impl Harness {
    fn new() -> Self {
        Self::without(wgpu::Features::empty())
    }

    /// As if the GPU could not do some things.
    fn without(missing: wgpu::Features) -> Self {
        let mut gpu = GpuContext::headless().expect("these tests need a graphics adapter");
        if !missing.is_empty() {
            let request = gpu.adapter.request_device(&wgpu::DeviceDescriptor {
                required_features: gpu.device.features() - missing,
                required_limits: gpu.device.limits(),
                ..Default::default()
            });
            (gpu.device, gpu.queue) = pollster::block_on(request).unwrap();
        }
        let renderer = Renderer::new(&gpu, FORMAT);
        Self { gpu, renderer }
    }

    /// A material that shows exactly this color.
    fn color(&mut self, color: Vec3) -> MaterialHandle {
        self.renderer.add_material(&glowing(color, None))
    }

    /// Renders the scene and returns a function that looks up a pixel.
    fn render(&mut self, scene: &Scene) -> impl Fn(u32, u32) -> [u8; 3] + use<> {
        let device = &self.gpu.device;
        let extent = wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        self.renderer.render(&view, (SIZE, SIZE), scene);

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (SIZE * SIZE * 4) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(SIZE * 4),
                    rows_per_image: None,
                },
            },
            extent,
        );
        self.gpu.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .unwrap();
        let pixels = buffer.get_mapped_range(..).unwrap().to_vec();

        move |x, y| {
            let i = ((y * SIZE + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        }
    }
}

fn glowing(emissive: Vec3, emissive_texture: Option<TextureHandle>) -> Material {
    Material {
        base_color: Vec3::ZERO.extend(1.0),
        emissive,
        emissive_texture,
        ..Default::default()
    }
}

/// A black void without any light, shown without changes to the colors.
fn scene() -> Scene {
    Scene {
        camera: Camera {
            position: Vec3::new(0.0, 0.0, 5.0),
            ..Default::default()
        },
        sun: Sun {
            color: Vec3::ZERO,
            ..Default::default()
        },
        sky: Sky::Uniform(Vec3::ZERO),
        tone_mapping: ToneMapping::None,
        bloom: 0.0,
        ..Default::default()
    }
}

const CENTER: u32 = SIZE / 2;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [255, 255, 255, 0];

fn texture(width: u32, pixels: &[[u8; 4]]) -> TextureData {
    TextureData {
        width,
        height: pixels.len() as u32 / width,
        pixels: pixels.concat(),
        color_space: ColorSpace::Srgb,
        sampling: Sampling {
            pixelated: true,
            ..Default::default()
        },
    }
}

#[test]
fn cube_covers_the_center_but_not_the_corners() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let mut scene = scene();
    scene.draw(cube, harness.color(Vec3::X), Mat4::IDENTITY);

    let pixel = harness.render(&scene);
    assert_eq!(pixel(CENTER, CENTER), [255, 0, 0]);
    assert_eq!(pixel(0, 0), [0, 0, 0]);
}

#[test]
fn nearer_objects_hide_farther_ones_in_any_draw_order() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let near = (Mat4::from_translation(Vec3::Z), harness.color(Vec3::X));
    let far = (Mat4::from_translation(-Vec3::Z), harness.color(Vec3::Y));

    for order in [[near, far], [far, near]] {
        let mut scene = scene();
        for (transform, material) in order {
            scene.draw(cube, material, transform);
        }
        let pixel = harness.render(&scene);
        assert_eq!(pixel(CENTER, CENTER), [255, 0, 0]);
    }
}

#[test]
fn draws_mixed_meshes_and_grows_past_the_initial_instance_capacity() {
    let mut harness = Harness::new();
    let small = harness.renderer.add_mesh(&MeshData::cube(0.5));
    let large = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let [red, green] = [Vec3::X, Vec3::Y].map(|color| harness.color(color));
    let mut scene = scene();
    // Interleave meshes, all out of view, then add one visible cube of each.
    for i in 0..500 {
        let mesh = if i % 2 == 0 { large } else { small };
        scene.draw(mesh, red, Mat4::from_translation(Vec3::Z * 100.0));
    }
    scene.draw(large, red, Mat4::from_translation(Vec3::X * 1.5));
    scene.draw(small, green, Mat4::from_translation(Vec3::X * -1.5));

    let pixel = harness.render(&scene);
    // At distance 5 and a 60 degree FOV, x = 1.5 lands about 17 pixels off center.
    assert_eq!(pixel(CENTER + 17, CENTER), [255, 0, 0]);
    assert_eq!(pixel(CENTER - 17, CENTER), [0, 255, 0]);
    assert_eq!(pixel(CENTER, CENTER), [0, 0, 0]);
}

#[test]
fn textures_appear_upright_and_unmirrored() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.0));
    let texture = texture(2, &[RED, GREEN, BLUE, [255; 4]]);
    let texture = harness.renderer.add_texture(&texture);
    let material = harness
        .renderer
        .add_material(&glowing(Vec3::ONE, Some(texture)));

    // Each side, turned to face the camera, shows the same image.
    for quarter_turns in 0..4 {
        let mut scene = scene();
        let angle = quarter_turns as f32 * std::f32::consts::FRAC_PI_2;
        scene.draw(cube, material, Mat4::from_rotation_y(angle));
        let pixel = harness.render(&scene);
        assert_eq!(pixel(24, 24), [255, 0, 0]);
        assert_eq!(pixel(40, 24), [0, 255, 0]);
        assert_eq!(pixel(24, 40), [0, 0, 255]);
        assert_eq!(pixel(40, 40), [255, 255, 255]);
    }
}

#[test]
fn distant_textures_fade_to_their_average_in_linear_light() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.0));
    let checkers: Vec<_> = (0..256 * 256)
        .map(|i| [((i % 256 + i / 256) % 2 * 255) as u8; 3])
        .map(|[r, g, b]| [r, g, b, 255])
        .collect();
    let texture = harness.renderer.add_texture(&texture(256, &checkers));
    let material = harness
        .renderer
        .add_material(&glowing(Vec3::ONE, Some(texture)));
    let mut scene = scene();
    scene.draw(cube, material, Mat4::IDENTITY);

    // Half of full brightness is 188 in sRGB; averaging sRGB values gives 128.
    let [value, ..] = harness.render(&scene)(CENTER + 3, CENTER + 5);
    assert!((186..=190).contains(&value), "got {value}");
}

#[test]
fn alpha_cutoff_leaves_holes() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.0));
    let texture = harness.renderer.add_texture(&texture(2, &[RED, CLEAR]));
    for (alpha_cutoff, right) in [(Some(0.5), [0; 3]), (None, [255; 3])] {
        let material = harness.renderer.add_material(&Material {
            base_color: Vec3::ZERO.extend(1.0),
            base_color_texture: Some(texture),
            alpha_cutoff,
            ..glowing(Vec3::ONE, None)
        });
        let mut scene = scene();
        scene.draw(cube, material, Mat4::IDENTITY);
        let pixel = harness.render(&scene);
        assert_eq!(pixel(24, 32), [255; 3]);
        assert_eq!(pixel(40, 32), right);
    }
}

#[test]
fn back_faces_show_only_on_double_sided_materials() {
    let mut harness = Harness::new();
    let plane = harness.renderer.add_mesh(&MeshData::plane(Vec2::ONE));
    let mirror = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
    let quarter = std::f32::consts::FRAC_PI_2;
    let front = Mat4::from_rotation_x(quarter);
    let back = Mat4::from_rotation_x(-quarter);

    for double_sided in [false, true] {
        let material = harness.renderer.add_material(&Material {
            double_sided,
            ..Default::default()
        });
        for (transform, visible) in [(front, true), (back, double_sided)] {
            // Mirroring reverses the winding but must not change what is visible
            // or how it is lit.
            for transform in [transform, mirror * transform] {
                let mut scene = scene();
                scene.sun.color = Vec3::splat(10.0);
                scene.sun.direction = Vec3::NEG_Z;
                scene.draw(plane, material, transform);
                let pixel = harness.render(&scene)(CENTER, CENTER);
                assert_eq!(pixel, [u8::from(visible) * 255; 3]);
            }
        }
    }
}

#[test]
fn white_objects_vanish_under_a_white_sky() {
    // In a room that is equally bright everywhere, an object that absorbs
    // nothing reflects exactly as much light as the background has. Any
    // difference means that shading creates or loses energy.
    let mut harness = Harness::new();
    let sphere = harness.renderer.add_mesh(&MeshData::sphere(1.5));
    for (metallic, roughness) in [(0.0, 0.1), (0.0, 1.0), (1.0, 0.1), (1.0, 0.5), (1.0, 1.0)] {
        let material = harness.renderer.add_material(&Material {
            metallic,
            roughness,
            ..Default::default()
        });
        let mut scene = scene();
        scene.sky = Sky::Uniform(Vec3::splat(0.5));
        scene.draw(sphere, material, Mat4::IDENTITY);
        let pixel = harness.render(&scene);
        let background = pixel(0, 0)[0];
        for x in (CENTER - 14..=CENTER + 14).step_by(4) {
            let difference = pixel(x, CENTER)[0].abs_diff(background);
            assert!(
                difference <= 3,
                "off by {difference} at {x}, metallic {metallic}, roughness {roughness}"
            );
        }
    }
}

/// Looks straight down at a white floor at the origin.
fn floor_scene(harness: &mut Harness) -> Scene {
    let plane = harness
        .renderer
        .add_mesh(&MeshData::plane(Vec2::splat(50.0)));
    let white = harness.renderer.add_material(&Material::default());
    let mut scene = scene();
    scene.camera.position = Vec3::Y * 10.0;
    scene.camera.rotation = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    scene.sun.color = Vec3::ONE;
    scene.draw(plane, white, Mat4::IDENTITY);
    scene
}

#[test]
fn objects_cast_shadows_away_from_the_sun() {
    let mut harness = Harness::new();
    let mut scene = floor_scene(&mut harness);
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let white = harness.renderer.add_material(&Material::default());
    scene.draw(cube, white, Mat4::from_translation(Vec3::Y * 2.0));
    // Moves the shadow by 2.5 meters towards +X: about 14 pixels.
    scene.sun.direction = Vec3::new(1.0, -0.8, 0.0);

    let pixel = harness.render(&scene);
    assert_eq!(pixel(CENTER + 14, CENTER), [0; 3]);
    let lit = pixel(CENTER - 14, CENTER)[0];
    assert!(lit > 100, "got {lit}");
    // The open floor does not shadow itself anywhere.
    for (x, y) in (0..SIZE).flat_map(|x| [(x, 4), (x, SIZE - 5)]) {
        assert!(pixel(x, y)[0].abs_diff(lit) <= 3, "blotch at {x}, {y}");
    }
}

#[test]
fn shadows_soften_with_distance_from_the_caster() {
    let mut harness = Harness::new();
    let mut scene = floor_scene(&mut harness);
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let white = harness.renderer.add_material(&Material::default());
    scene.camera.position.y = 6.0;
    scene.sun.direction = Vec3::new(1.0, -1.0, 0.0);
    scene.sun.angular_radius = 0.03;

    let mut partly_lit = |height: f32| {
        let mut scene = scene.clone();
        // The edge of the shadow is always at x = 0.
        let position = Vec3::new(-2.05 - height, height, 0.0);
        let slab = Mat4::from_scale(Vec3::new(4.0, 0.1, 4.0));
        scene.draw(cube, white, Mat4::from_translation(position) * slab);
        let pixel = harness.render(&scene);
        let row: Vec<_> = (0..SIZE).map(|x| pixel(x, CENTER)[0]).collect();
        let lit = *row.iter().max().unwrap();
        let partial = |&&value: &&u8| value > lit / 5 && value < lit - lit / 10;
        row[CENTER as usize - 8..].iter().filter(partial).count()
    };
    let (near, far) = (partly_lit(0.3), partly_lit(5.0));
    assert!(far > near + 1, "{near} and {far} pixels");
}

/// Undoes the sRGB encoding of a pixel.
fn linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// A floor in darkness, seen from above.
fn dark_floor_scene(harness: &mut Harness) -> Scene {
    let mut scene = floor_scene(harness);
    scene.sun.color = Vec3::ZERO;
    scene
}

#[test]
fn point_lights_fade_with_the_square_of_the_distance_and_end_at_their_range() {
    let mut harness = Harness::new();
    let scene = dark_floor_scene(&mut harness);
    let mut lit = |height: f32, range: f32| {
        let mut scene = scene.clone();
        let light = PointLight {
            color: Vec3::new(1.5, 0.75, 0.0),
            range,
            ..Default::default()
        };
        scene.add_light(light, Vec3::Y * height);
        harness.render(&scene)
    };
    let near = lit(1.0, 1000.0)(CENTER, CENTER);
    let far = lit(2.0, 1000.0)(CENTER, CENTER);
    let ratio = linear(near[0]) / linear(far[0]);
    assert!((ratio - 4.0).abs() < 0.15, "{near:?} and {far:?}");
    assert!((linear(near[0]) / linear(near[1]) - 2.0).abs() < 0.1);
    assert_eq!(near[2], 0);

    // A pixel is 0.18 meters wide here.
    let short = lit(1.0, 3.0);
    assert!(short(CENTER + 8, CENTER)[0] > 0);
    assert_eq!(short(CENTER + 18, CENTER), [0; 3]);
}

#[test]
fn point_lights_cast_shadows_in_all_directions() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let white = harness.renderer.add_material(&Material::default());
    // The sides, an edge and a corner of the cube map.
    for toward in [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
        Vec3::new(1.0, 1.0, 0.0),
        Vec3::new(-1.0, 1.0, -1.0),
    ] {
        // The light shines past a small cube onto a wall, all seen from the side.
        let rotation = Quat::from_rotation_arc(Vec3::NEG_Z, toward.normalize());
        let place = |position: Vec3, scale: Vec3| {
            Mat4::from_translation(Vec3::ONE)
                * Mat4::from_quat(rotation)
                * Mat4::from_translation(position)
                * Mat4::from_scale(scale)
        };
        let mut scene = scene();
        let camera = Mat4::from_rotation_y(0.4636) * Mat4::from_scale(Vec3::ONE);
        scene.camera.position = place(Vec3::X * 2.0, Vec3::ONE).w_axis.truncate();
        scene.camera.rotation = rotation * Quat::from_mat4(&camera);
        let wall = place(Vec3::NEG_Z * 5.0, Vec3::new(20.0, 20.0, 2.0));
        let blocker = place(Vec3::NEG_Z * 2.5, Vec3::splat(0.5));
        scene.draw(cube, white, wall);
        scene.draw(cube, white, blocker);

        let mut center_and_side = |shadows| {
            let light = PointLight {
                color: Vec3::splat(20.0),
                shadows,
                ..Default::default()
            };
            scene.lights.clear();
            scene.add_light(light, Vec3::ONE);
            let pixel = harness.render(&scene);
            [pixel(CENTER, CENTER)[0], pixel(CENTER, 6)[0]]
        };
        let [shadow, beside] = center_and_side(true);
        let [center, unblocked] = center_and_side(false);
        assert_eq!(shadow, 0, "{toward}");
        assert!(center > 100, "{toward}: {center}");
        // Lit surfaces do not shadow themselves.
        assert!(beside.abs_diff(unblocked) <= 1, "{toward}: {beside}");
    }
}

#[test]
fn point_light_shadows_are_clean_and_ignore_the_bulb() {
    let mut harness = Harness::new();
    let mut scene = dark_floor_scene(&mut harness);
    let light = |shadows| PointLight {
        color: Vec3::splat(6.0),
        range: 100.0,
        radius: 0.1,
        shadows,
    };
    let position = Vec3::new(1.0, 1.5, 0.5);
    let bulb = harness.renderer.add_mesh(&MeshData::sphere(0.1));
    let black = harness.color(Vec3::ZERO);
    scene.draw(bulb, black, Mat4::from_translation(position));

    scene.add_light(light(false), position);
    let expected = harness.render(&scene);
    scene.lights.clear();
    scene.add_light(light(true), position);
    let actual = harness.render(&scene);
    for (x, y) in (0..SIZE * SIZE).map(|i| (i % SIZE, i / SIZE)) {
        let (actual, expected) = (actual(x, y)[0], expected(x, y)[0]);
        let difference = actual.abs_diff(expected);
        assert!(difference <= 2, "{actual} at {x}, {y}, not {expected}");
    }
}

#[test]
fn more_lights_than_supported_leave_out_the_least_important() {
    let mut harness = Harness::new();
    let mut scene = dark_floor_scene(&mut harness);
    for i in 0..400 {
        let light = PointLight {
            color: Vec3::Y * 1e-4,
            ..Default::default()
        };
        scene.add_light(light, Vec3::new(i as f32 * 0.01, 1.0, 0.0));
    }
    scene.add_light(PointLight::default(), Vec3::Y);
    let pixel = harness.render(&scene)(CENTER, CENTER);
    assert!(pixel[0] > 200, "{pixel:?}");
}

#[test]
fn clouds_cast_shadows_where_they_block_the_sun() {
    let mut harness = Harness::new();
    let mut scene = floor_scene(&mut harness);
    // Also away from the origin, late, and with the sun from different sides.
    for (sun, spot, time) in [
        (Vec3::new(0.4, -1.0, 0.3), Vec3::ZERO, 0.0),
        (
            Vec3::new(-1.0, -0.9, 0.2),
            Vec3::new(900.0, 0.0, -4000.0),
            500.0,
        ),
    ] {
        scene.sun.direction = sun;
        scene.time = time;
        let mut spots = Vec::new();
        for i in 0..24 {
            let position = spot + Vec3::X * 250.0 * i as f32;
            scene.instances[0].transform = Mat4::from_translation(position);
            scene.camera.position = position + Vec3::Y * 10.0;
            let look_down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
            scene.camera.rotation = look_down;
            scene.sun.color = Vec3::splat(2.0);
            scene.exposure = 1.0;
            scene.clouds = None;
            let full = linear(harness.render(&scene)(CENTER, CENTER)[0]);
            scene.clouds = Some(Clouds::default());
            let floor = linear(harness.render(&scene)(CENTER, CENTER)[0]) / full;

            // Now look at the sun from there, too dark to see anything else.
            scene.clouds = None;
            scene.camera.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, -sun.normalize());
            scene.sun.angular_radius = 0.02;
            scene.exposure = 1.0 / 2000.0;
            let full = linear(harness.render(&scene)(CENTER, CENTER)[0]);
            scene.clouds = Some(Clouds::default());
            let sun_disk = linear(harness.render(&scene)(CENTER, CENTER)[0]) / full;
            scene.sun.angular_radius = Sun::default().angular_radius;
            spots.push((sun_disk, floor));
        }
        // The clouds also light the floor from above, equally everywhere.
        let fill = spots.iter().map(|spot| spot.1).fold(f32::MAX, f32::min);
        for &(sun_disk, floor) in &spots {
            let sunlight = floor - fill;
            // The shadow is blurry where the edge of a cloud covers the sun.
            let is_edge = (0.05..0.95).contains(&sun_disk);
            assert!(
                (sunlight - sun_disk).abs() < if is_edge { 0.3 } else { 0.1 },
                "{sunlight} arrives of {sun_disk}: {spots:.2?}"
            );
        }
        let lit = spots.iter().filter(|spot| spot.0 > 0.8).count();
        let shaded = spots.iter().filter(|spot| spot.0 < 0.2).count();
        assert!(lit >= 4 && shaded >= 4, "{lit} lit, {shaded} shaded");
    }
}

#[test]
fn nearby_surfaces_block_skylight() {
    let mut harness = Harness::new();
    let mut scene = floor_scene(&mut harness);
    scene.sun.color = Vec3::ZERO;
    scene.sky = Sky::Uniform(Vec3::splat(0.5));
    scene.camera.position.y = 4.0;
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    // Dark, because light that bounces between white surfaces fills corners.
    let dark = harness
        .renderer
        .add_material(&Material::colored(Vec3::splat(0.05)));
    let slab = Mat4::from_scale(Vec3::new(2.0, 1.0, 2.0));
    scene.draw(cube, dark, slab);
    for instance in &mut scene.instances {
        instance.material = dark;
    }

    let pixel = harness.render(&scene);
    let open = pixel(4, 4)[0];
    // Just beside the slab, which covers about 16 pixels to each side.
    let corner = pixel(CENTER + 17, CENTER)[0];
    // The effect works with every second pixel, which are quite large in such a small picture.
    assert!(
        f32::from(corner) < 0.93 * f32::from(open),
        "{corner} beside the cube, {open} in the open"
    );
    assert!(
        pixel(CENTER, CENTER)[0].abs_diff(open) <= 2,
        "the top is open"
    );
}

#[test]
fn normal_maps_tilt_surfaces_to_the_right_and_up() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.0));
    let mut brightness = |normal: Vec3, to_sun: Vec3, transform: Mat4| {
        let [x, y, z] = ((normal.normalize() + 1.0) * 127.5).to_array();
        let map = harness.renderer.add_texture(&TextureData {
            color_space: ColorSpace::Linear,
            ..texture(1, &[[x as u8, y as u8, z as u8, 255]])
        });
        let material = harness.renderer.add_material(&Material {
            normal_texture: Some(map),
            roughness: 1.0,
            ..Default::default()
        });
        let mut scene = scene();
        scene.sun.color = Vec3::ONE;
        scene.sun.direction = -to_sun;
        scene.draw(cube, material, transform);
        harness.render(&scene)(CENTER + 2, CENTER + 3)[0]
    };
    let (right, up) = (Vec3::new(1.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 1.0));
    let (left, down) = (Vec3::new(-1.0, 0.0, 1.0), Vec3::new(0.0, -1.0, 1.0));
    for angle in [0.0, std::f32::consts::FRAC_PI_2] {
        let turned = Mat4::from_rotation_y(angle);
        for (toward, away) in [(right, left), (left, right), (up, down), (down, up)] {
            let bright = brightness(toward, toward, turned);
            let dark = brightness(away, toward, turned);
            assert!(bright > dark + 50, "{toward}: {bright} and {dark}");
        }
    }
}

/// The color of the sky in a direction, with the sun at an elevation in degrees
/// towards -Z.
fn sky_color(harness: &mut Harness, elevation: f32, look: Vec3, clouds: Option<Clouds>) -> Vec3 {
    let (sin, cos) = elevation.to_radians().sin_cos();
    let mut scene = scene();
    scene.camera.rotation = Quat::from_rotation_arc(Vec3::NEG_Z, look.normalize());
    scene.sun = Sun {
        direction: Vec3::new(0.0, -sin, cos),
        ..Default::default()
    };
    scene.sky = Sky::Atmosphere(Atmosphere::default());
    scene.clouds = clouds;
    scene.exposure = 0.5;
    let pixel = harness.render(&scene);
    let [r, g, b] = pixel(CENTER, CENTER).map(f32::from);
    Vec3::new(r, g, b)
}

#[test]
fn the_sky_is_blue_at_noon_red_at_sunset_and_dark_at_night() {
    let mut harness = Harness::new();
    let up = Vec3::new(0.0, 1.0, 0.3);
    let horizon = Vec3::new(0.0, 0.03, -1.0);

    let noon = sky_color(&mut harness, 60.0, up, None);
    assert!(noon.z > 1.5 * noon.x && noon.z > 60.0, "noon: {noon}");
    let pale = sky_color(&mut harness, 60.0, horizon, None);
    assert!(pale.z / pale.x < noon.z / noon.x, "horizon at noon: {pale}");
    let sunset = sky_color(&mut harness, 1.0, horizon + Vec3::X * 0.2, None);
    assert!(sunset.x > 1.5 * sunset.z, "sunset: {sunset}");
    let night = sky_color(&mut harness, -30.0, up, None);
    assert!(night.max_element() < 5.0, "night: {night}");
}

#[test]
fn clouds_cover_the_sky_according_to_their_coverage() {
    let mut harness = Harness::new();
    let up = Vec3::new(0.1, 1.0, 0.3);
    let clear = sky_color(&mut harness, 50.0, up, None);
    let coverage = |coverage| {
        Some(Clouds {
            coverage,
            ..Default::default()
        })
    };
    let none = sky_color(&mut harness, 50.0, up, coverage(0.0));
    assert!(
        (none - clear).abs().max_element() <= 2.0,
        "{none} is not {clear}"
    );
    // Clouds are averaged over several frames. Start again without them.
    sky_color(&mut harness, 50.0, up, None);
    let overcast = sky_color(&mut harness, 50.0, up, coverage(1.0));
    // Clouds are gray or white rather than blue.
    assert!(overcast.z < 1.25 * overcast.x, "overcast: {overcast}");
    assert!(overcast.min_element() > 20.0, "overcast: {overcast}");
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::new(Vec2::new(x, y), Vec2::new(width, height))
}

#[test]
fn canvas_shapes_cover_exact_pixels_with_exact_colors() {
    let mut harness = Harness::new();
    let mut scene = scene();
    // None of these may affect the canvas.
    scene.exposure = 0.1;
    scene.tone_mapping = ToneMapping::Filmic;
    scene.bloom = 1.0;
    scene
        .canvas
        .rect(rect(10.0, 20.0, 5.0, 3.0), Vec4::new(1.0, 0.5, 0.0, 1.0));
    scene
        .canvas
        .rect(rect(12.0, 21.0, 1.0, 1.0), Vec4::new(0.0, 0.0, 1.0, 1.0));
    let pixel = harness.render(&scene);
    for (x, y) in (0..SIZE * SIZE).map(|i| (i % SIZE, i / SIZE)) {
        let expected = match (x, y) {
            (12, 21) => [0, 0, 255],
            (10..15, 20..23) => [255, 188, 0],
            _ => [0; 3],
        };
        assert_eq!(pixel(x, y), expected, "at {x}, {y}");
    }
}

#[test]
fn canvas_blends_in_linear_light() {
    let mut harness = Harness::new();
    let half = texture(1, &[[255, 255, 255, 128]]);
    let half = harness.renderer.add_texture(&half);
    let half_premultiplied = texture(1, &[[188, 188, 188, 128]]);
    let half_premultiplied = harness.renderer.add_texture(&half_premultiplied);

    let mut scene = scene();
    let canvas = &mut scene.canvas;
    canvas.rect(rect(0.0, 0.0, 64.0, 32.0), Vec4::new(1.0, 0.0, 0.0, 1.0));
    // Three ways to draw white at half opacity.
    canvas.rect(rect(0.0, 0.0, 10.0, 64.0), Vec4::new(1.0, 1.0, 1.0, 0.5));
    canvas.image(rect(10.0, 0.0, 10.0, 64.0), half, Vec4::ONE);
    let paint = Paint {
        texture: Some(half_premultiplied),
        premultiplied: true,
        clip: None,
    };
    let corners = [(20.0, 0.0), (30.0, 0.0), (30.0, 64.0), (20.0, 64.0)];
    let corners = corners.map(|(x, y)| CanvasVertex {
        position: Vec2::new(x, y),
        uv: Vec2::ZERO,
        color: [255; 4],
    });
    canvas.triangles(corners, &[0, 1, 2, 0, 2, 3], paint);
    let pixel = harness.render(&scene);
    for x in [5, 15, 25] {
        for (y, expected) in [(10, [255, 188, 188]), (50, [188; 3])] {
            let pixel = pixel(x, y);
            let close = (0..3).all(|i| pixel[i].abs_diff(expected[i]) <= 1);
            assert!(close, "{pixel:?} instead of {expected:?} at {x}, {y}");
        }
    }
    assert_eq!(pixel(40, 10), [255, 0, 0]);
}

#[test]
fn canvas_clips_and_shows_images_upright() {
    let mut harness = Harness::new();
    let image = harness
        .renderer
        .add_texture(&texture(2, &[RED, GREEN, BLUE, [255; 4]]));
    let mut canvas = Canvas::default();
    canvas.image(rect(0.0, 0.0, 64.0, 64.0), image, Vec4::ONE);
    let mut scene = scene();
    scene.canvas = canvas;
    let pixel = harness.render(&scene);
    assert_eq!(pixel(3, 3), [255, 0, 0]);
    assert_eq!(pixel(60, 3), [0, 255, 0]);
    assert_eq!(pixel(3, 60), [0, 0, 255]);

    scene.canvas.clear();
    let everywhere = [(0.0, 0.0), (999.0, 0.0), (0.0, 999.0)].map(|(x, y)| CanvasVertex {
        position: Vec2::new(x, y),
        uv: Vec2::ZERO,
        color: [255; 4],
    });
    let paint = Paint {
        clip: Some(rect(10.0, 5.0, 4.0, 2.0)),
        ..Default::default()
    };
    // Also in the reverse order, which faces the other way.
    scene.canvas.triangles(everywhere, &[0, 2, 1], paint);
    let pixel = harness.render(&scene);
    for (x, y) in (0..SIZE * SIZE).map(|i| (i % SIZE, i / SIZE)) {
        let inside = (10..14).contains(&x) && (5..7).contains(&y);
        assert_eq!(pixel(x, y), [if inside { 255 } else { 0 }; 3]);
    }
}

#[test]
fn rounded_shapes_have_smooth_corners_and_sharp_sides() {
    let mut harness = Harness::new();
    let mut scene = scene();
    let shape = rect(8.0, 8.0, 48.0, 48.0);
    // White on white: any seam or dark edge would show.
    scene.canvas.rect(rect(0.0, 0.0, 64.0, 64.0), Vec4::ONE);
    scene.canvas.rounded_rect(shape, 16.0, Vec4::ONE);
    let pixel = harness.render(&scene);
    for (x, y) in (0..SIZE * SIZE).map(|i| (i % SIZE, i / SIZE)) {
        let pixel = pixel(x, y);
        assert!(pixel[0] >= 253, "{pixel:?} at {x}, {y}");
    }

    let mut drawn = |canvas: Canvas| {
        scene.canvas = canvas;
        let pixel = harness.render(&scene);
        move |x, y| linear(pixel(x, y)[0])
    };
    let mut canvas = Canvas::default();
    canvas.rounded_rect(shape, 16.0, Vec4::ONE);
    let filled = drawn(canvas);
    let mut canvas = Canvas::default();
    canvas.rounded_border(shape, 16.0, 3.0, Vec4::ONE);
    let border = drawn(canvas);
    for i in 0..SIZE {
        // Straight across the middle, all pixels are either in or out.
        let inside = (8..56).contains(&i);
        assert_eq!(filled(i, 32), f32::from(inside), "at {i}");
        let in_border = inside && !(11..53).contains(&i);
        assert_eq!(border(32, i), f32::from(in_border), "at {i}");
    }
    let sum = |pixel: &dyn Fn(u32, u32) -> f32| -> f32 {
        (0..SIZE * SIZE).map(|i| pixel(i % SIZE, i / SIZE)).sum()
    };
    let area =
        |size: f32, radius: f32| size * size - (4.0 - std::f32::consts::PI) * radius * radius;
    let (outer, inner) = (area(48.0, 16.0), area(42.0, 13.0));
    let (filled, border) = (sum(&filled), sum(&border));
    assert!((filled - outer).abs() < 5.0, "{filled} instead of {outer}");
    let expected = outer - inner;
    assert!(
        (border - expected).abs() < 5.0,
        "{border} instead of {expected}"
    );
}

#[test]
fn textures_can_be_updated_in_place_and_removed() {
    let mut harness = Harness::new();
    let mut data = texture(4, &[RED; 16]);
    data.sampling.mipmaps = false;
    let plain = harness.renderer.add_texture(&data);
    data.sampling.mipmaps = true;
    let with_mipmaps = harness.renderer.add_texture(&data);
    let patch = texture(2, &[GREEN; 4]);
    let mut scene = scene();
    for (i, image) in [plain, with_mipmaps].into_iter().enumerate() {
        harness.renderer.update_texture(image, (2, 0), &patch);
        let y = i as f32 * 32.0;
        scene
            .canvas
            .image(rect(0.0, y, 32.0, 32.0), image, Vec4::ONE);
    }
    // A single pixel shows the average: a quarter is green.
    let tiny = rect(50.0, 50.0, 1.0, 1.0);
    scene.canvas.image(tiny, with_mipmaps, Vec4::ONE);
    let pixel = harness.render(&scene);
    for y in [0, 32] {
        assert_eq!(pixel(4, y + 4), [255, 0, 0]);
        assert_eq!(pixel(28, y + 4), [0, 255, 0]);
        assert_eq!(pixel(28, y + 28), [255, 0, 0]);
    }
    let average = pixel(50, 50);
    assert!(average[1].abs_diff(137) <= 2, "{average:?}");

    // Materials keep the textures they were made with.
    let material = harness
        .renderer
        .add_material(&glowing(Vec3::ONE, Some(plain)));
    let cube = harness.renderer.add_mesh(&MeshData::cube(100.0));
    harness.renderer.remove_texture(plain);
    let next = harness.renderer.add_texture(&patch);
    assert_ne!(next, plain);
    scene.canvas.clear();
    scene.draw(cube, material, Mat4::from_translation(Vec3::Z * -60.0));
    assert_ne!(harness.render(&scene)(CENTER, CENTER), [0; 3]);
    harness
        .renderer
        .update_material(material, &glowing(Vec3::Z, None));
    assert_eq!(harness.render(&scene)(CENTER, CENTER), [0, 0, 255]);
}

#[test]
fn replaced_meshes_and_textures_show_up_everywhere() {
    let mut harness = Harness::new();
    let mut scene = scene();
    let image = |size: u32, pixel: [u8; 4]| TextureData {
        width: size,
        height: size,
        pixels: pixel.repeat((size * size) as usize),
        color_space: ColorSpace::Srgb,
        sampling: Sampling::default(),
    };
    let texture = harness.renderer.add_texture(&image(1, [255, 0, 0, 255]));
    let other = harness.renderer.add_texture(&image(1, [255; 4]));
    let material = Material {
        base_color_texture: Some(other),
        ..glowing(Vec3::ONE, Some(texture))
    };
    let material = harness.renderer.add_material(&material);
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    scene.draw(cube, material, Mat4::IDENTITY);
    let pixel = harness.render(&scene);
    assert_eq!(pixel(CENTER, CENTER), [255, 0, 0]);
    assert_eq!(pixel(2, 2), [0; 3]);

    // This must not need the other texture.
    harness.renderer.remove_texture(other);
    let blue = image(8, [0, 0, 255, 255]);
    harness.renderer.replace_texture(texture, &blue);
    harness.renderer.replace_mesh(cube, &MeshData::cube(8.0));
    scene.instances[0].transform = Mat4::from_translation(Vec3::Z * -4.0);
    let pixel = harness.render(&scene);
    assert_eq!(pixel(CENTER, CENTER), [0, 0, 255]);
    assert_eq!(pixel(2, 2), [0, 0, 255]);

    harness.renderer.replace_mesh(cube, &MeshData::default());
    assert_eq!(harness.render(&scene)(CENTER, CENTER), [0; 3]);
}

#[test]
fn targets_can_change_size_and_be_tiny() {
    let mut harness = Harness::new();
    let mut scene = scene();
    scene.sky = Sky::Uniform(Vec3::ONE);
    scene.clouds = Some(Clouds::default());
    for (width, height) in [(1, 1), (7, 300), (64, 1), (33, 17)] {
        let texture = harness.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        harness.renderer.render(&view, (width, height), &scene);
    }
}

/// Makes every vertex follow the same bones.
fn with_skin(mesh: MeshData, bones: [u16; 4], weights: [f32; 4]) -> MeshData {
    let skin = vec![VertexSkin { bones, weights }; mesh.vertices.len()];
    MeshData { skin, ..mesh }
}

#[test]
fn moving_a_bone_looks_like_moving_the_mesh() {
    let mut harness = Harness::new();
    let rigid = MeshData::sphere(0.7);
    let skinned = with_skin(rigid.clone(), [0, 2, 0, 0], [0.0, 1.0, 0.0, 0.0]);
    let [rigid, skinned] = [rigid, skinned].map(|mesh| harness.renderer.add_mesh(&mesh));
    let ground = MeshData::plane(Vec2::splat(20.0));
    let ground = harness.renderer.add_mesh(&ground);
    let gray = Material::colored(Vec3::splat(0.5));
    let gray = harness.renderer.add_material(&gray);

    let mut scene = scene();
    scene.sun = Sun {
        direction: Vec3::new(-1.0, -1.0, -0.5),
        color: Vec3::splat(2.0),
        ..Default::default()
    };
    let light = PointLight {
        color: Vec3::new(1.0, 2.0, 4.0),
        range: 4.0,
        ..Default::default()
    };
    // Far from where the mesh is without its bone, so its shadow would be missing if the
    // renderer did not know where it went.
    let to = Mat4::from_scale_rotation_translation(
        Vec3::new(1.0, 0.4, 1.6),
        Quat::from_rotation_z(0.6),
        Vec3::new(20.0, 0.2, 0.0),
    );
    scene.camera.position = Vec3::new(20.0, 0.5, 5.0);
    scene.add_light(light, Vec3::new(19.0, 1.5, 1.0));
    let floor = Mat4::from_translation(Vec3::new(20.0, -1.0, 0.0));
    let turn = Mat4::from_rotation_y(0.3);

    let mut expected = scene.clone();
    expected.draw(ground, gray, floor);
    expected.draw(rigid, gray, turn * to);
    let expected = harness.render(&expected);

    // Not the first bones in the scene.
    scene.add_skin(&[Mat4::ZERO; 5]);
    let skin = scene.add_skin(&[Mat4::ZERO, Mat4::ZERO, to]);
    scene.draw(ground, gray, floor);
    scene.draw_skinned(skinned, gray, turn, skin);
    let actual = harness.render(&scene);
    let mut brightest = 0;
    for (x, y) in (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y))) {
        let (a, b) = (actual(x, y), expected(x, y));
        let same = a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3);
        assert!(same, "{a:?} instead of {b:?} at {x}, {y}");
        brightest = brightest.max(b[0]);
    }
    assert!(brightest > 100, "nothing to compare");
}

#[test]
fn characters_share_a_mesh_but_not_their_bones() {
    let mut harness = Harness::new();
    let mesh = with_skin(MeshData::cube(0.5), [0, 1, 9, 9], [0.5, 0.5, 0.0, 0.0]);
    let mesh = harness.renderer.add_mesh(&mesh);
    let [red, green] = [Vec3::X, Vec3::Y].map(|color| harness.color(color));
    let mut scene = scene();
    let at = |x: f32| Mat4::from_translation(Vec3::X * x);
    // Halfway between their two bones.
    let left = scene.add_skin(&[at(-3.0), at(0.0)]);
    let right = scene.add_skin(&[at(1.0), at(2.0)]);
    scene.draw_skinned(mesh, red, Mat4::IDENTITY, left);
    scene.draw_skinned(mesh, green, Mat4::IDENTITY, right);
    // This one does not follow anything.
    let none = scene.add_skin(&[]);
    scene.draw_skinned(mesh, green, Mat4::IDENTITY, none);
    let pixel = harness.render(&scene);

    let camera = scene.camera;
    let column = |x: f32| {
        let point = camera.view_projection(1.0).project_point3(Vec3::X * x);
        ((point.x + 1.0) / 2.0 * SIZE as f32) as u32
    };
    assert_eq!(pixel(column(-1.5), CENTER), [255, 0, 0]);
    assert_eq!(pixel(column(1.5), CENTER), [0, 255, 0]);
    assert_eq!(pixel(column(0.0), CENTER), [0, 255, 0]);
    assert_eq!(pixel(column(-0.7), CENTER), [0, 0, 0]);
    assert_eq!(pixel(column(0.7), CENTER), [0, 0, 0]);

    // The next frame has none of this.
    scene.clear();
    assert_eq!(harness.render(&scene)(column(1.5), CENTER), [0, 0, 0]);
}

/// Renders what follows after `scene` at 60 frames per second, for some seconds. What appeared
/// in it does not appear again.
fn pass_time(
    harness: &mut Harness,
    scene: &mut Scene,
    seconds: f32,
) -> impl Fn(u32, u32) -> [u8; 3] + use<> {
    let mut pixel = harness.render(scene);
    scene.particles.clear();
    scene.liquids.clear();
    for _ in 0..(seconds * 60.0).round() as u32 {
        scene.time += 1.0 / 60.0;
        pixel = harness.render(scene);
    }
    pixel
}

/// Without movement, and all the same.
fn still(look: ParticleLook, count: u32) -> ParticleBurst {
    ParticleBurst {
        look,
        count,
        spread: 0.0,
        variation: 0.0,
        size: (1.0, 1.0),
        drag: 0.0,
        ..Default::default()
    }
}

#[test]
fn sparks_glow_until_their_time_is_over() {
    let mut harness = Harness::new();
    let mut scene = scene();
    scene.particles.push(ParticleBurst {
        glow: Vec3::splat(4.0),
        lifetime: 1.0,
        ..still(ParticleLook::Spark, 1)
    });
    let pixel = pass_time(&mut harness, &mut scene, 0.1);
    assert_eq!(pixel(CENTER, CENTER)[0], 255);
    assert_eq!(pixel(0, 0), [0; 3]);
    let pixel = pass_time(&mut harness, &mut scene, 1.0);
    assert_eq!(pixel(CENTER, CENTER), [0; 3]);
}

#[test]
fn particles_fall_and_hide_behind_objects() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let mut scene = scene();
    scene.draw(cube, harness.color(Vec3::X), Mat4::IDENTITY);
    scene.gravity = Vec3::NEG_Y * 4.0;
    scene.particles.push(ParticleBurst {
        glow: Vec3::Y * 4.0,
        size: (0.3, 0.3),
        position: Vec3::new(0.0, 2.0, -1.5),
        gravity: 1.0,
        lifetime: 5.0,
        ..still(ParticleLook::Spark, 1)
    });
    // The row in the middle of what is green, or 0 if nothing is.
    let green = |pixel: &dyn Fn(u32, u32) -> [u8; 3]| {
        let rows = (0..SIZE).filter(|&y| (0..SIZE).any(|x| pixel(x, y)[1] > 60));
        let rows: Vec<_> = rows.collect();
        rows.iter().sum::<u32>() / rows.len().max(1) as u32
    };
    let above = green(&pass_time(&mut harness, &mut scene, 0.1));
    assert!(above > 0 && above < CENTER - 8, "at {above}");
    // After a second, it has fallen by 2 meters.
    let hidden = pass_time(&mut harness, &mut scene, 0.9);
    assert_eq!(green(&hidden), 0);
    assert_eq!(hidden(CENTER, CENTER), [255, 0, 0]);
    let below = green(&pass_time(&mut harness, &mut scene, 0.4));
    assert!(below > CENTER + 8, "at {below}");
}

#[test]
fn smoke_covers_what_is_behind_it_and_has_the_color_of_the_sky() {
    let mut harness = Harness::new();
    let mut scene = scene();
    scene.sky = Sky::Uniform(Vec3::new(0.0, 0.0, 1.0));
    let wall = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let red = harness.color(Vec3::X);
    let wide = Mat4::from_translation(Vec3::NEG_Z * 6.0) * Mat4::from_scale(Vec3::splat(9.0));
    scene.draw(wall, red, wide);
    scene.particles.push(ParticleBurst {
        color: Vec4::ONE,
        lifetime: 100.0,
        ..still(ParticleLook::Puff, 20)
    });
    let clear = harness.render(&Scene {
        particles: Vec::new(),
        ..scene.clone()
    });
    let pixel = pass_time(&mut harness, &mut scene, 8.0);
    let [r, g, b] = pixel(CENTER, CENTER);
    assert!(r < 40 && g < 40 && b > 200, "{:?}", [r, g, b]);
    assert_eq!(pixel(2, 2), clear(2, 2));
}

#[test]
fn splinters_come_to_rest_on_solids() {
    let mut harness = Harness::new();
    assert!(!harness.renderer.uses_solids());
    let mut scene = scene();
    scene.sky = Sky::Uniform(Vec3::ONE * 1e-3);
    scene.solids.push(Solid {
        id: 1,
        shape: SolidShape::HalfSpace,
        position: Vec3::NEG_Y,
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        spin: Vec3::ZERO,
    });
    scene.particles.push(ParticleBurst {
        color: Vec4::ONE,
        glow: Vec3::Y,
        size: (0.1, 0.1),
        gravity: 1.0,
        lifetime: 20.0,
        bounce: Some(0.3),
        ..still(ParticleLook::Chunk, 5)
    });
    let pixel = pass_time(&mut harness, &mut scene, 3.0);
    assert!(harness.renderer.uses_solids());
    let rows: Vec<_> = (0..SIZE)
        .filter(|&y| (0..SIZE).any(|x| pixel(x, y)[1] > 200))
        .collect();
    let (first, last) = (rows[0], rows[rows.len() - 1]);
    // One meter is about 11 pixels here.
    assert!(
        first >= CENTER + 8 && last <= CENTER + 14,
        "from {first} to {last}"
    );
}

/// Looks at a white floor from half a meter above, with something that liquids land on.
fn liquid_scene(harness: &mut Harness) -> Scene {
    let mut scene = floor_scene(harness);
    scene.camera.position = Vec3::Y * 0.5;
    // Liquids do not mirror it into the camera.
    scene.sun.direction = Vec3::new(1.0, -1.0, 0.0);
    scene.sky = Sky::Uniform(Vec3::splat(0.2));
    scene.solids.push(Solid {
        id: 1,
        shape: SolidShape::Cuboid {
            size: Vec3::new(4.0, 1.0, 4.0),
        },
        position: Vec3::NEG_Y * 0.5,
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        spin: Vec3::ZERO,
    });
    scene
}

fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 15 && r / 2 > g.max(b)
}

#[test]
fn blood_forms_a_red_pool_and_water_a_clear_one() {
    let mut harness = Harness::new();
    let mut scene = liquid_scene(&mut harness);
    let dry = harness.render(&scene)(CENTER, CENTER);
    let burst = |liquid| LiquidBurst {
        liquid,
        amount: 0.15,
        position: Vec3::Y * 0.1,
        ..Default::default()
    };
    scene.liquids.push(burst(Liquid::blood()));
    let pixel = pass_time(&mut harness, &mut scene, 1.0);
    assert!(is_red(pixel(CENTER, CENTER)), "{:?}", pixel(CENTER, CENTER));
    assert!(pixel(1, 1)[1].abs_diff(dry[1]) < 6, "{:?}", pixel(1, 1));

    let mut harness = Harness::new();
    let mut scene = liquid_scene(&mut harness);
    scene.liquids.push(burst(Liquid::water()));
    let pixel = pass_time(&mut harness, &mut scene, 1.0);
    let wet = pixel(CENTER, CENTER);
    assert!(wet[0] > 60 && wet[0].abs_diff(wet[2]) < 30, "{wet:?}");
    let changed = (0..SIZE).filter(|&x| pixel(x, CENTER)[0].abs_diff(dry[0]) > 5);
    assert!(changed.count() > 10);
}

#[test]
fn stains_stay_on_what_was_hit_and_vanish_with_it() {
    let mut harness = Harness::new();
    let mut scene = liquid_scene(&mut harness);
    let drying = Liquid {
        lifetime: 1.0,
        ..Liquid::blood()
    };
    scene.liquids.push(LiquidBurst {
        liquid: drying,
        amount: 0.03,
        position: Vec3::Y * 0.1,
        velocity: Vec3::NEG_Y,
        ..Default::default()
    });
    let red = |pixel: &dyn Fn(u32, u32) -> [u8; 3]| -> Vec<u32> {
        (0..SIZE).filter(|&x| is_red(pixel(x, CENTER))).collect()
    };
    let center = |red: &[u32]| red.iter().sum::<u32>() as f32 / red.len() as f32;
    let before = red(&pass_time(&mut harness, &mut scene, 3.0));
    assert!(before.len() > 3, "{before:?}");

    // One centimeter is about 1.1 pixels.
    scene.solids[0].position.x += 0.1;
    let after = red(&pass_time(&mut harness, &mut scene, 0.1));
    let moved = center(&after) - center(&before);
    assert!((moved - 11.0).abs() < 2.0, "moved by {moved} pixels");

    scene.solids[0].id = 2;
    let gone = red(&pass_time(&mut harness, &mut scene, 0.1));
    assert_eq!(gone, []);
}

#[test]
fn many_stains_that_fade_do_not_replace_those_that_stay() {
    let mut harness = Harness::new();
    let mut scene = liquid_scene(&mut harness);
    let burst = |liquid, amount, position| LiquidBurst {
        liquid: Liquid {
            lifetime: 0.3,
            ..liquid
        },
        amount,
        position,
        velocity: Vec3::NEG_Y * 5.0,
        ..Default::default()
    };
    scene
        .liquids
        .push(burst(Liquid::blood(), 0.03, Vec3::Y * 0.1));
    let red = |pixel: &dyn Fn(u32, u32) -> [u8; 3]| -> Vec<u32> {
        (0..SIZE).filter(|&x| is_red(pixel(x, CENTER))).collect()
    };
    let before = red(&pass_time(&mut harness, &mut scene, 0.5));
    assert!(before.len() > 3, "{before:?}");

    // On another floor, out of sight. Each drop leaves several.
    scene.solids.push(Solid {
        id: 2,
        position: Vec3::new(40.0, -0.5, 0.0),
        ..scene.solids[0]
    });
    let paint = Liquid {
        stain_lifetime: 60.0,
        ..Liquid::blood()
    };
    for _ in 0..6 {
        let place = Vec3::new(40.0, 0.4, 0.0);
        scene.liquids.push(LiquidBurst {
            spread: 3.0,
            ..burst(paint, 3.9, place)
        });
        let _ = pass_time(&mut harness, &mut scene, 0.4);
    }
    let after = red(&pass_time(&mut harness, &mut scene, 0.1));
    assert_eq!(after, before);
}

#[test]
fn decals_cover_only_surfaces_inside_that_face_the_same_way() {
    let mut harness = Harness::new();
    let mut scene = floor_scene(&mut harness);
    scene.sky = Sky::Uniform(Vec3::ONE);
    let picture = harness
        .renderer
        .add_texture(&texture(2, &[RED, GREEN, BLUE, CLEAR]));
    let decal = Decal {
        texture: Some(picture),
        ..Default::default()
    };
    // Four meters wide, which is about 22 pixels.
    let size = Mat4::from_scale(Vec3::new(4.0, 0.5, 4.0));
    scene.add_decal(decal, size);
    let pixel = harness.render(&scene);
    let strongest = |[r, g, b]: [u8; 3]| match r.max(g).max(b) {
        most if r.min(g).min(b) > most / 2 => "white",
        most if most == r => "red",
        most if most == g => "green",
        _ => "blue",
    };
    let looks = |pixel: &dyn Fn(u32, u32) -> [u8; 3]| {
        let (near, far) = (CENTER - 5, CENTER + 5);
        [
            (near, near),
            (far, near),
            (near, far),
            (far, far),
            (CENTER, 5),
        ]
        .map(|(x, y)| strongest(pixel(x, y)))
    };
    assert_eq!(looks(&pixel), ["red", "green", "blue", "white", "white"]);

    let white = ["white"; 5];
    scene.decals.clear();
    scene.add_decal(decal, Mat4::from_translation(Vec3::Y) * size);
    assert_eq!(looks(&harness.render(&scene)), white, "above the floor");
    scene.decals.clear();
    let sideways = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
    scene.add_decal(decal, sideways * Mat4::from_scale(Vec3::splat(4.0)));
    assert_eq!(looks(&harness.render(&scene)), white, "sideways");
}

#[test]
fn some_objects_cast_no_shadow() {
    let mut harness = Harness::new();
    let mut scene = floor_scene(&mut harness);
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let white = harness.renderer.add_material(&Material::default());
    scene.sun.direction = Vec3::new(1.0, -0.8, 0.0);
    scene.draw(cube, white, Mat4::from_translation(Vec3::Y * 2.0));
    assert_eq!(harness.render(&scene)(CENTER + 14, CENTER), [0; 3]);
    scene.instances.last_mut().unwrap().casts_shadow = false;
    let pixel = harness.render(&scene);
    assert!(pixel(CENTER + 14, CENTER)[0] > 100);
    assert_ne!(pixel(CENTER, CENTER), [0; 3]);
}

/// Many different things in all directions around the camera, which looks along `angle`.
fn crowded_scene(harness: &mut Harness, angle: f32) -> Scene {
    let renderer = &mut harness.renderer;
    let cube = renderer.add_mesh(&MeshData::cube(1.0));
    let ball = renderer.add_mesh(&MeshData::sphere(0.6));
    let mut bent = MeshData::cube(1.0);
    let upper = |y: f32| u16::from(y > 0.0);
    let skin = bent.vertices.iter().map(|vertex| VertexSkin {
        bones: [upper(vertex.position.y), 0, 0, 0],
        weights: [1.0, 0.0, 0.0, 0.0],
    });
    bent.skin = skin.collect();
    let bent = renderer.add_mesh(&bent);
    let materials = [Vec4::ONE, Vec4::new(1.0, 0.3, 0.1, 1.0)].map(|base_color| {
        renderer.add_material(&Material {
            base_color,
            ..Default::default()
        })
    });

    let panes = [Vec3::new(0.3, 0.9, 0.4), Vec3::new(0.9, 0.2, 0.7)].map(|color| {
        renderer.add_material(&Material {
            thickness: color.x,
            ..Material::glass(color)
        })
    });

    let mut scene = floor_scene(harness);
    scene.camera.position = Vec3::Y * 2.0;
    scene.camera.rotation = Quat::from_rotation_y(angle) * Quat::from_rotation_x(-0.2);
    scene.sun = Sun {
        color: Vec3::splat(2.0),
        // Low, so that shadows are long.
        direction: Vec3::new(1.0, -0.5, 0.3),
        ..Default::default()
    };
    for i in 0..150 {
        // Spread evenly, up to 35 meters away.
        let i = i as f32;
        let (sin, cos) = (i * 2.399_963).sin_cos();
        let position = Vec3::new(cos, 0.0, sin) * (3.0 + i.sqrt() * 2.6) + Vec3::Y * (i % 5.0);
        let place = Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 1.0 + i % 3.0, 0.5),
            Quat::from_rotation_y(i),
            position,
        );
        let material = materials[i as usize % 2];
        match i as u32 % 4 {
            0 => scene.draw(ball, material, place),
            1 => {
                // The upper half is far away from the lower one.
                let moved = Mat4::from_translation(Vec3::new(4.0, 1.0, 0.0));
                let skin = scene.add_skin(&[Mat4::IDENTITY, moved]);
                scene.draw_skinned(bent, material, place, skin);
            }
            _ => scene.draw(cube, material, place),
        }
    }
    for i in 0..12 {
        let (sin, cos) = (i as f32 * 2.0).sin_cos();
        let place = Mat4::from_translation(Vec3::new(cos * 4.0, 2.5, sin * 4.0));
        scene.draw(cube, panes[i % 2], place);
    }
    for x in [-6.0, 6.0] {
        let light = PointLight {
            color: Vec3::new(3.0, 6.0, 9.0),
            range: 12.0,
            ..Default::default()
        };
        scene.add_light(light, Vec3::new(x, 3.0, -4.0));
    }
    scene
}

#[test]
fn leaving_out_what_is_not_visible_does_not_change_the_picture() {
    let [mut with, mut without] = [Harness::new(), Harness::new()];
    without.renderer.culling = false;
    for i in 0..8 {
        let angle = i as f32 * 0.8;
        let [a, b] = [&mut with, &mut without].map(|harness| {
            let scene = crowded_scene(harness, angle);
            harness.render(&scene)
        });
        for (x, y) in (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y))) {
            assert_eq!(a(x, y), b(x, y), "at {x}, {y} for the angle {angle}");
        }
        let [a, b] = [&with, &without].map(|harness| harness.renderer.stats());
        assert_eq!((a.objects, b.objects), (163, 163));
        assert_eq!((b.in_view, b.only_shadows), (163, 0));
        assert!(a.in_view < 60 && a.only_shadows > 0, "{a:?}");
        assert!(a.triangles < b.triangles / 2, "{a:?} {b:?}");
    }
}

#[test]
fn what_the_camera_sees_of_a_mesh_takes_one_draw_call_per_pass() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(0.1));
    let red = harness.color(Vec3::X);
    let mut scene = scene();
    // Every other one is behind the camera.
    for i in 0..100 {
        let z = if i % 2 == 0 { 0.0 } else { 10.0 };
        scene.draw(cube, red, Mat4::from_translation(Vec3::Z * z));
    }
    harness.render(&scene)(CENTER, CENTER);
    let stats = harness.renderer.stats();
    assert_eq!((stats.objects, stats.in_view), (100, 50));
    // One for the depth and one for the color. There is no light for shadows.
    assert_eq!((stats.draw_calls, stats.only_shadows), (2, 0));
    assert_eq!(stats.triangles, 2 * 50 * 12);
}

#[test]
fn the_gpu_reports_how_long_each_part_of_a_frame_took() {
    let mut harness = Harness::new();
    let scene = crowded_scene(&mut harness, 0.0);
    let _ = harness.render(&scene);
    assert_eq!(harness.renderer.take_gpu_times(), None);

    harness.renderer.set_gpu_timing(true);
    let supported = harness
        .gpu
        .device
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
    // More than can be under way at the same time.
    let mut frames = Vec::new();
    for _ in 0..10 {
        // This waits for the GPU.
        let _ = harness.render(&scene);
        frames.extend(harness.renderer.take_gpu_times());
    }
    if !supported {
        assert!(frames.is_empty());
        return;
    }
    assert!(frames.len() >= 9, "{} frames", frames.len());
    for frame in &frames {
        let names: Vec<_> = frame.iter().map(|(name, _)| *name).collect();
        assert!(names.contains(&"depth") && names.contains(&"shadows of the sun"));
        let total: f32 = frame.iter().map(|(_, time)| time.as_secs_f32()).sum();
        assert!(total > 0.0 && total < 1.0, "{frame:?}");
    }
}

/// A white wall that gives off light, three meters behind the origin.
fn bright_wall_scene(harness: &mut Harness) -> Scene {
    let mut scene = scene();
    let wall = harness.renderer.add_mesh(&MeshData::cube(20.0));
    let white = harness.color(Vec3::splat(0.5));
    scene.draw(wall, white, Mat4::from_translation(Vec3::Z * -13.0));
    scene
}

/// A thin pane, one meter wide and high, that faces the camera.
fn pane(position: Vec3) -> Mat4 {
    Mat4::from_translation(position) * Mat4::from_scale(Vec3::new(1.0, 1.0, 0.01))
}

fn assert_close(actual: [u8; 3], expected: [f32; 3], tolerance: f32) {
    let actual = actual.map(linear);
    let mut pairs = actual.iter().zip(expected);
    let close = pairs.all(|(a, b)| (a - b).abs() < tolerance);
    assert!(close, "{actual:?} instead of {expected:?}");
}

#[test]
fn blended_materials_cover_what_is_behind_them_according_to_alpha() {
    let mut harness = Harness::new();
    let mut scene = bright_wall_scene(&mut harness);
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let mut layer = |emissive, alpha: f32| {
        harness.renderer.add_material(&Material {
            base_color: Vec3::ZERO.extend(alpha),
            refractive_index: 1.0,
            blend: true,
            ..glowing(emissive, None)
        })
    };
    let (red, green) = (layer(Vec3::X, 0.5), layer(Vec3::Y, 0.25));
    let none = layer(Vec3::ONE, 0.0);
    // The nearest first, which is the wrong order to draw them in.
    scene.draw(cube, none, pane(Vec3::Z * 2.0));
    scene.draw(cube, green, pane(Vec3::Z));
    scene.draw(cube, red, pane(Vec3::ZERO));
    let pixel = harness.render(&scene);
    assert_close(pixel(2, 2), [0.5; 3], 0.01);
    assert_close(
        pixel(CENTER, CENTER),
        [0.75 * 0.75, 0.75 * 0.25 + 0.25, 0.75 * 0.25],
        0.02,
    );
}

#[test]
fn clear_glass_tints_what_is_behind_it_however_many_panes_there_are() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let tint = Vec3::new(0.9, 0.5, 0.2);
    let glass = harness.renderer.add_material(&Material::glass(tint));
    for count in [1, 2, 10] {
        let mut scene = bright_wall_scene(&mut harness);
        for i in 0..count {
            scene.draw(cube, glass, pane(Vec3::Z * 0.2 * i as f32));
        }
        // 4 % are reflected, and there is nothing but darkness to reflect.
        let expected = (tint * 0.96).powf(count as f32) * 0.5;
        let pixel = harness.render(&scene);
        assert_close(pixel(CENTER, CENTER), expected.to_array(), 0.012);
        assert_close(pixel(2, 2), [0.5; 3], 0.01);
        assert_eq!(harness.renderer.stats().in_view, count + 1);
    }
}

#[test]
fn glass_reflects_the_sky_and_shows_both_sides_of_a_box() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let [glass, both] = [false, true].map(|double_sided| {
        harness.renderer.add_material(&Material {
            double_sided,
            ..Material::glass(Vec3::ONE)
        })
    });
    let mut scene = scene();
    scene.sky = Sky::Uniform(Vec3::ONE);
    scene.draw(cube, glass, Mat4::IDENTITY);
    // What is reflected is missing from what comes through: it is invisible.
    let pixel = harness.render(&scene);
    assert_close(pixel(CENTER, CENTER), [1.0; 3], 0.01);

    // Reflects nothing itself.
    let black = harness.renderer.add_material(&Material {
        metallic: 1.0,
        ..Material::colored(Vec3::ZERO)
    });
    scene.draw(cube, black, Mat4::from_translation(Vec3::Z * -2.0));
    let one = linear(harness.render(&scene)(CENTER, CENTER)[0]);
    scene.instances[0].material = both;
    let two = linear(harness.render(&scene)(CENTER, CENTER)[0]);
    assert!((one - 0.04).abs() < 0.01, "{one}");
    assert!((two - 0.04 * 1.96).abs() < 0.015, "{two}");
}

#[test]
fn thick_glass_shifts_and_rough_glass_blurs_what_is_behind_it() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let glow = harness.color(Vec3::ONE);
    let mut look = |material: Material, turn: f32, gap: f32| {
        let glass = harness.renderer.add_material(&material);
        let mut scene = scene();
        // The right half is bright.
        let half = Mat4::from_translation(Vec3::new(10.0, 0.0, -0.1 - gap))
            * Mat4::from_scale(Vec3::new(20.0, 20.0, 0.1));
        scene.draw(cube, glow, half);
        let place = Mat4::from_rotation_y(turn) * Mat4::from_scale(Vec3::new(4.0, 4.0, 0.01));
        scene.draw(cube, glass, place);
        let pixel = harness.render(&scene);
        let row: Vec<_> = (16..48).map(|x| linear(pixel(x, CENTER)[0])).collect();
        row
    };
    let bright = |row: &[f32]| row.iter().filter(|value| **value > 0.4).count();
    let soft = |row: &[f32]| {
        let between = |value: &&f32| (0.05..0.85).contains(*value);
        row.iter().filter(between).count()
    };
    let clear = Material::glass(Vec3::ONE);
    let sharp = look(clear, 0.6, 0.0);
    assert_eq!(bright(&sharp), 16);
    assert!(soft(&sharp) <= 1, "{sharp:?}");
    // 0.7 m of glass, in units of the mesh.
    let thick = Material {
        thickness: 70.0,
        ..clear
    };
    let shifted = bright(&look(thick, 0.6, 0.0)).abs_diff(16);
    assert!((1..=6).contains(&shifted), "{shifted}");
    let water = Material {
        refractive_index: 1.0,
        ..thick
    };
    // This bends nothing.
    assert_eq!(bright(&look(water, 0.6, 0.0)), 16);

    let frosted = Material {
        roughness: 0.6,
        ..clear
    };
    let [near, far] = [0.0, 6.0].map(|gap| soft(&look(frosted, 0.0, gap)));
    assert!(near + 8 < far, "{near} {far}");
}

#[test]
fn bending_glass_shows_other_glass_behind_it() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let [red, green] = [Vec3::new(1.0, 0.1, 0.1), Vec3::new(0.1, 1.0, 0.1)].map(|color| {
        harness.renderer.add_material(&Material {
            thickness: 1.0,
            ..Material::glass(color)
        })
    });
    let mut scene = bright_wall_scene(&mut harness);
    scene.draw(cube, red, pane(Vec3::ZERO));
    scene.draw(cube, green, pane(Vec3::Z));
    let expected = 0.5 * 0.1 * 0.96 * 0.96;
    let pixel = harness.render(&scene);
    assert_close(
        pixel(CENTER, CENTER),
        [expected, expected, expected * 0.1],
        0.01,
    );
}

#[test]
fn objects_in_front_of_glass_hide_it() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let blue = harness.color(Vec3::Z);
    for thickness in [0.0, 1.0] {
        let glass = harness.renderer.add_material(&Material {
            thickness,
            ..Material::glass(Vec3::X)
        });
        let mut scene = bright_wall_scene(&mut harness);
        scene.draw(cube, glass, pane(Vec3::ZERO));
        scene.draw(cube, blue, pane(Vec3::new(0.5, 0.0, 1.0)));
        let pixel = harness.render(&scene);
        assert_eq!(pixel(CENTER + 4, CENTER), [0, 0, 255]);
        assert_close(pixel(CENTER - 4, CENTER), [0.48, 0.0, 0.0], 0.01);
    }
}

#[test]
fn sunlight_takes_on_the_color_of_glass() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let mut scene = floor_scene(&mut harness);
    scene.sky = Sky::Uniform(Vec3::ZERO);
    scene.tone_mapping = ToneMapping::None;
    let open = harness.render(&scene);
    let open = open(CENTER, CENTER).map(linear);
    assert!(open[0] > 0.1);

    let mut under = |material: &Material, height: f32| {
        let material = harness.renderer.add_material(material);
        let mut scene = floor_scene(&mut harness);
        scene.sky = Sky::Uniform(Vec3::ZERO);
        scene.tone_mapping = ToneMapping::None;
        // Between the sun and the floor in the center of the view, but not in the view.
        let away = -scene.sun.direction.normalize() * height;
        let place = Mat4::from_translation(away) * Mat4::from_scale(Vec3::new(3.0, 0.02, 3.0));
        scene.draw(cube, material, place);
        let pixel = harness.render(&scene);
        let color = pixel(CENTER, CENTER).map(linear);
        [0, 1, 2].map(|i| color[i] / open[i])
    };
    let expect = |actual: [f32; 3], expected: [f32; 3]| {
        let close = (0..3).all(|i| (actual[i] - expected[i]).abs() < 0.05);
        assert!(close, "{actual:?} instead of {expected:?}");
    };
    // The camera looks down from below this.
    let height = 12.0;
    let tint = Vec3::new(1.0, 0.5, 0.1);
    expect(under(&Material::glass(tint), height), [0.95, 0.48, 0.1]);
    let double_sided = Material {
        double_sided: true,
        ..Material::glass(tint)
    };
    expect(under(&double_sided, height), [0.91, 0.23, 0.01]);
    let gauze = Material {
        base_color: Vec4::new(1.0, 0.0, 0.0, 0.4),
        blend: true,
        ..Default::default()
    };
    expect(under(&gauze, height), [0.6; 3]);
    expect(under(&Material::default(), height), [0.0; 3]);
}

#[test]
fn only_dark_glass_blocks_the_light_of_lamps() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let mut brightness = |tint: Option<f32>| {
        let mut scene = dark_floor_scene(&mut harness);
        let light = PointLight {
            color: Vec3::splat(4.0),
            shadows: true,
            ..Default::default()
        };
        scene.add_light(light, Vec3::Y * 2.0);
        if let Some(tint) = tint {
            let glass = Material::glass(Vec3::splat(tint));
            let glass = harness.renderer.add_material(&glass);
            let place = Mat4::from_translation(Vec3::Y * 1.5);
            scene.draw(cube, glass, place * Mat4::from_scale(Vec3::splat(0.4)));
        }
        // Beside the glass, but in its shadow.
        linear(harness.render(&scene)(CENTER + 4, CENTER)[0])
    };
    let open = brightness(None);
    assert!(open > 0.01, "{open}");
    assert!((brightness(Some(0.9)) - open).abs() < 0.01);
    assert!(brightness(Some(0.1)) < open * 0.2);
}

#[test]
fn particles_are_tinted_only_behind_glass() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let glass = harness.renderer.add_material(&Material::glass(Vec3::X));
    let mut look = |z: f32| {
        let mut scene = scene();
        scene.draw(cube, glass, pane(Vec3::ZERO));
        scene.particles.push(ParticleBurst {
            position: Vec3::Z * z,
            glow: Vec3::splat(4.0),
            size: (0.3, 0.3),
            ..still(ParticleLook::Flame, 40)
        });
        let pixel = harness.render(&scene);
        pixel(CENTER, CENTER)
    };
    let behind = look(-1.0);
    assert!(behind[0] > 100 && behind[1] < 5, "{behind:?}");
    let in_front = look(1.0);
    assert!(in_front[0] > 100 && in_front[1] > 100, "{in_front:?}");
}

#[test]
fn shadow_maps_of_lamps_are_only_drawn_when_something_moves() {
    let mut harness = Harness::new();
    let mut scene = dark_floor_scene(&mut harness);
    let light = PointLight {
        color: Vec3::splat(20.0),
        range: 100.0,
        ..Default::default()
    };
    scene.add_light(light, Vec3::Y * 4.0);
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let white = harness.renderer.add_material(&Material::default());
    let at = |x: f32| Mat4::from_translation(Vec3::new(x, 1.0, 0.0));
    scene.draw(cube, white, at(1.5));
    let shaded = |pixel: &dyn Fn(u32, u32) -> [u8; 3]| {
        // Where the shadow falls next to the cube.
        [CENTER - 15, CENTER + 15].map(|x| pixel(x, CENTER)[0] < 10)
    };

    assert_eq!(shaded(&harness.render(&scene)), [false, true]);
    let first = harness.renderer.stats().draw_calls;
    assert_eq!(shaded(&harness.render(&scene)), [false, true]);
    assert!(harness.renderer.stats().draw_calls < first);
    // Everything looks right immediately when something changes.
    scene.instances[1].transform = at(-1.5);
    assert_eq!(shaded(&harness.render(&scene)), [true, false]);
    harness.renderer.replace_mesh(cube, &MeshData::cube(0.01));
    assert_eq!(shaded(&harness.render(&scene)), [false, false]);
    harness.renderer.replace_mesh(cube, &MeshData::cube(1.0));
    scene.lights[0].position.x = -4.0;
    scene.instances[1].transform = at(0.0);
    assert_eq!(shaded(&harness.render(&scene)), [false, true]);
}

#[test]
fn with_fewer_pixels_the_scene_looks_the_same_and_the_canvas_stays_sharp() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.0));
    let mut scene = scene();
    scene.draw(cube, harness.color(Vec3::X), Mat4::IDENTITY);
    let full = harness.render(&scene);
    harness.renderer.set_quality(Quality {
        resolution: 0.5,
        ..Quality::LOW
    });
    let small = harness.render(&scene);
    assert_eq!(harness.renderer.stats().size, (SIZE / 2, SIZE / 2));
    let mut different = 0;
    for (x, y) in (0..SIZE * SIZE).map(|i| (i % SIZE, i / SIZE)) {
        let (a, b) = (full(x, y), small(x, y));
        different += u32::from((0..3).any(|i| a[i].abs_diff(b[i]) > 8));
    }
    // Only the edges of the cube, which are about 100 pixels long.
    assert!(different < 220, "{different} pixels differ");

    harness.renderer.resolution_scale = 0.5;
    scene.canvas.rect(
        Rect {
            min: Vec2::new(10.0, 10.0),
            max: Vec2::new(11.0, 11.0),
        },
        Vec4::ONE,
    );
    let pixel = harness.render(&scene);
    assert_eq!(harness.renderer.stats().size, (SIZE / 4, SIZE / 4));
    assert_eq!((pixel(10, 10), pixel(11, 10)), ([255; 3], full(11, 10)));
}

#[test]
fn distant_meshes_become_simpler_without_looking_different() {
    let mut harness = Harness::new();
    let ball = harness.renderer.add_mesh(&MeshData::sphere(1.0));
    let red = harness.color(Vec3::X);
    let mut render = |mesh_error, distance: f32| {
        harness.renderer.set_quality(Quality {
            mesh_error,
            ..Quality::HIGH
        });
        let mut scene = scene();
        scene.draw(ball, red, Mat4::from_translation(Vec3::Z * -distance));
        let pixel = harness.render(&scene);
        (pixel, harness.renderer.stats().triangles)
    };
    let (exact, all) = render(0.0, 3.0);
    let (simple, fewer) = render(0.4, 3.0);
    assert!(fewer < all / 4, "{fewer} of {all} triangles");
    for (x, y) in (0..SIZE * SIZE).map(|i| (i % SIZE, i / SIZE)) {
        // At most half of an edge pixel, in sRGB.
        let (a, b) = (exact(x, y)[0], simple(x, y)[0]);
        assert!(a.abs_diff(b) <= 140, "{x} {y}: {a} {b}");
    }
    let (_, farther) = render(0.4, 30.0);
    assert!(farther < fewer);
}

#[test]
fn edges_of_bright_things_are_smooth() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.4));
    // Fifty times as bright as white, like a lamp.
    let lamp = harness.color(Vec3::splat(50.0));
    let mut scene = scene();
    scene.tone_mapping = ToneMapping::default();
    scene.draw(cube, lamp, Mat4::from_rotation_z(0.2));
    let mut render = |smooth_edges| {
        harness.renderer.set_quality(Quality {
            smooth_edges,
            ..Quality::HIGH
        });
        harness.render(&scene)
    };
    let pictures = [false, true].map(&mut render);
    // How many of the columns have something between black and white at the upper edge, which
    // is not level.
    let [rough, smooth] = pictures.each_ref().map(|pixel| {
        let columns = CENTER - 10..CENTER + 10;
        let gray = |x: &u32| (0..CENTER).any(|y| (50..200).contains(&pixel(*x, y)[0]));
        columns.filter(gray).count()
    });
    assert!(rough < 8 && smooth > 15, "{rough} and {smooth} of 20");
    let [rough, smooth] = pictures;
    for (x, y) in [(0, 0), (CENTER, CENTER), (CENTER, 2)] {
        let difference = rough(x, y)[0].abs_diff(smooth(x, y)[0]);
        assert!(difference <= 2, "{x} {y}: {difference}");
    }
}

/// Like `crowded_scene`, with everything that materials can do. Some of the meshes, textures
/// and materials have been replaced since they were added.
fn varied_scene(harness: &mut Harness, angle: f32) -> Scene {
    let mut scene = crowded_scene(harness, angle);
    let renderer = &mut harness.renderer;
    let images = [
        [RED, GREEN, BLUE, [255; 4]],
        [CLEAR, GREEN, RED, CLEAR],
        [[128, 128, 255, 255], [200, 128, 220, 255], BLUE, RED],
    ]
    .map(|pixels| renderer.add_texture(&texture(2, &pixels)));
    renderer.replace_texture(images[0], &texture(1, &[BLUE, GREEN, RED, [255; 4]]));
    let cube = renderer.add_mesh(&MeshData::sphere(0.3));
    renderer.replace_mesh(cube, &MeshData::cube(1.3));
    let plane = renderer.add_mesh(&MeshData::plane(Vec2::splat(2.0)));

    for i in 0..60 {
        let image = |n: usize| Some(images[(i + n) % 3]);
        let material = Material {
            base_color_texture: image(0),
            normal_texture: if i % 2 == 0 { image(1) } else { None },
            metallic_roughness_texture: if i % 5 == 0 { image(2) } else { None },
            emissive_texture: image(2),
            emissive: Vec3::splat(0.02 * (i % 4) as f32),
            alpha_cutoff: if i % 3 == 1 { Some(0.5) } else { None },
            blend: i % 7 == 3,
            double_sided: i % 4 == 1,
            roughness: 0.2 + 0.1 * (i % 8) as f32,
            ..Default::default()
        };
        let handle = renderer.add_material(&Material::default());
        renderer.update_material(handle, &material);
        let (sin, cos) = (i as f32 * 2.1).sin_cos();
        let position = Vec3::new(cos, 0.1, sin) * (4.0 + i as f32 * 0.2);
        // Every other one is mirrored.
        let side = if i % 2 == 0 { 1.0 } else { -1.0 };
        let place = Mat4::from_scale_rotation_translation(
            Vec3::new(side, 1.0, 1.0),
            Quat::from_rotation_y(i as f32) * Quat::from_rotation_x(0.9),
            position,
        );
        scene.draw(if i % 3 == 0 { plane } else { cube }, handle, place);
    }
    let decal = Decal {
        texture: Some(images[0]),
        ..Default::default()
    };
    for i in 0..6 {
        let (sin, cos) = (i as f32).sin_cos();
        let place = Mat4::from_translation(Vec3::new(cos * 5.0, 0.0, sin * 5.0));
        scene.add_decal(decal, place * Mat4::from_scale(Vec3::new(3.0, 0.5, 3.0)));
    }
    scene
}

#[test]
fn gpus_that_can_do_less_draw_the_same_picture() {
    let arrays = wgpu::Features::TEXTURE_BINDING_ARRAY
        | wgpu::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING;
    let gaps = wgpu::Features::PARTIALLY_BOUND_BINDING_ARRAY;
    let count = wgpu::Features::MULTI_DRAW_INDIRECT_COUNT;
    let lists = count | wgpu::Features::INDIRECT_FIRST_INSTANCE;
    let pictures = |missing| {
        let mut harness = Harness::without(missing);
        [0.0, 2.5].map(|angle| {
            let scene = varied_scene(&mut harness, angle);
            let pixel = harness.render(&scene);
            let all = (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| (x, y)));
            let pixels: Vec<_> = all.map(|(x, y)| pixel(x, y)).collect();
            let stats = harness.renderer.stats();
            (pixels, stats.triangles, stats.in_view)
        })
    };
    let best = pictures(wgpu::Features::empty());
    assert!(best[0].0 != best[1].0);
    for missing in [gaps, count, lists, arrays | gaps, arrays | gaps | lists] {
        for (i, (a, b)) in pictures(missing).iter().zip(&best).enumerate() {
            let different = a.0.iter().zip(&b.0).filter(|(a, b)| a != b).count();
            assert_eq!(different, 0, "pixels in picture {i} without {missing:?}");
            assert_eq!((a.1, a.2), (b.1, b.2), "without {missing:?}");
        }
    }
}

/// Starts at the origin of the other tests, which is five meters away.
fn blue_fog() -> Fog {
    Fog {
        color: Vec3::new(0.0, 0.0, 0.8),
        start: 5.0,
        end: 15.0,
        density: 0.5,
        falloff: 0.1,
    }
}

#[test]
fn fog_hides_things_according_to_their_distance() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let red = harness.color(Vec3::X * 0.6);
    // The distance of the front, and how much fog there should be.
    for (distance, amount) in [
        (3.0, 0.0),
        (5.0, 0.0),
        (10.0, 0.25),
        (15.0, 0.5),
        (60.0, 0.5),
    ] {
        let mut scene = scene();
        scene.fog = Some(blue_fog());
        let place = Mat4::from_translation(Vec3::Z * (4.5 - distance));
        scene.draw(
            cube,
            red,
            place * Mat4::from_scale(Vec3::new(9.0, 9.0, 1.0)),
        );
        let expected = [0.6 * (1.0 - amount), 0.0, 0.8 * amount];
        assert_close(harness.render(&scene)(CENTER, CENTER), expected, 0.01);
    }
}

#[test]
fn fog_blends_land_and_sky_at_the_horizon_and_leaves_the_sky_above_clear() {
    let mut harness = Harness::new();
    let mut scene = scene();
    let plane = harness
        .renderer
        .add_mesh(&MeshData::plane(Vec2::splat(1e5)));
    let brown = harness.color(Vec3::new(0.3, 0.1, 0.0));
    scene.draw(plane, brown, Mat4::from_translation(Vec3::NEG_Y));
    scene.sky = Sky::Uniform(Vec3::new(0.0, 0.9, 0.0));
    let fog = Fog {
        density: 1.0,
        ..blue_fog()
    };
    let row = |harness: &mut Harness, scene: &Scene| {
        let pixel = harness.render(scene);
        (0..SIZE).map(|y| pixel(CENTER, y)).collect::<Vec<_>>()
    };
    let clear = row(&mut harness, &scene);
    scene.fog = Some(fog);
    let foggy = row(&mut harness, &scene);
    // The land is completely hidden, and so is the sky right above it.
    for y in [CENTER - 1, CENTER, CENTER + 1] {
        assert_close(foggy[y as usize], [0.0, 0.0, 0.8], 0.04);
    }
    assert_ne!(clear[CENTER as usize - 1], clear[CENTER as usize + 1]);
    // It changes little by little, never back.
    for y in 1..CENTER as usize {
        let [above, below] = [foggy[y - 1], foggy[y]].map(|color| linear(color[1]));
        assert!(
            (-0.002..0.05).contains(&(above - below)),
            "at {y}: {foggy:?}"
        );
    }

    scene.camera.rotation = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    scene.fog = Some(Fog {
        falloff: 2.0,
        ..fog
    });
    assert_close(
        row(&mut harness, &scene)[CENTER as usize],
        [0.0, 0.9, 0.0],
        0.01,
    );
    scene.fog = Some(Fog {
        falloff: 0.0,
        ..fog
    });
    assert_close(
        row(&mut harness, &scene)[CENTER as usize],
        [0.0, 0.0, 0.8],
        0.01,
    );
}

#[test]
fn glass_in_the_fog_neither_tints_nor_doubles_the_fog_in_front_of_it() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let fog = blue_fog();
    // The pane is 10 meters away and the wall much farther.
    let (near, far) = (0.25, 0.5);
    let wall = 0.5 * (1.0 - far);
    for (tint, thickness) in [(1.0, 0.0), (0.2, 0.0), (1.0, 1.0), (0.2, 1.0)] {
        let glass = harness.renderer.add_material(&Material {
            thickness,
            ..Material::glass(Vec3::splat(tint))
        });
        let mut scene = bright_wall_scene(&mut harness);
        scene.instances[0].transform =
            Mat4::from_translation(Vec3::Z * -40.0) * Mat4::from_scale(Vec3::new(20.0, 20.0, 1.0));
        scene.fog = Some(fog);
        let size = Mat4::from_scale(Vec3::new(4.0, 4.0, 1.0));
        scene.draw(cube, glass, pane(Vec3::Z * -5.0) * size);
        // What the fog between the glass and the wall adds is tinted, but not the rest.
        let through = tint * 0.96;
        let blue = 0.8 * near + through * (wall + 0.8 * (far - near));
        let pixel = harness.render(&scene);
        let expected = [through * wall, through * wall, blue];
        assert_close(pixel(CENTER, CENTER), expected, 0.015);
        assert_close(pixel(2, CENTER), [wall, wall, wall + 0.8 * far], 0.01);
    }

    // Something that covers half.
    let black = harness.renderer.add_material(&Material {
        refractive_index: 1.0,
        blend: true,
        base_color: Vec4::new(0.0, 0.0, 0.0, 0.5),
        ..Default::default()
    });
    let mut scene = scene();
    scene.fog = Some(fog);
    let size = Mat4::from_scale(Vec3::new(4.0, 4.0, 1.0));
    scene.draw(cube, black, pane(Vec3::Z * -5.0) * size);
    let blue = 0.8 * (far + near) / 2.0;
    assert_close(
        harness.render(&scene)(CENTER, CENTER),
        [0.0, 0.0, blue],
        0.01,
    );
}

#[test]
fn fog_weakens_what_glows_and_covers_smoke() {
    let mut harness = Harness::new();
    let fog = Fog {
        density: 1.0,
        falloff: 0.0,
        ..blue_fog()
    };
    let mut look = |fog, kind, glow: f32| {
        let mut scene = scene();
        // Behind the end of the fog.
        scene.camera.position = Vec3::Z * 20.0;
        scene.fog = fog;
        scene.particles.push(ParticleBurst {
            glow: Vec3::splat(glow),
            size: (2.0, 2.0),
            ..still(kind, 40)
        });
        harness.render(&scene)(CENTER, CENTER)
    };
    assert!(look(None, ParticleLook::Flame, 4.0)[0] > 100);
    assert!(look(None, ParticleLook::Puff, 4.0)[0] > 100);
    // All that is left is fog, and not more than that.
    assert_close(
        look(Some(fog), ParticleLook::Flame, 4.0),
        [0.0, 0.0, 0.8],
        0.01,
    );
    assert_close(
        look(Some(fog), ParticleLook::Puff, 4.0),
        [0.0, 0.0, 0.8],
        0.01,
    );
}

#[test]
fn liquids_lie_in_the_fog_like_what_is_around_them() {
    let mut harness = Harness::new();
    let mut scene = liquid_scene(&mut harness);
    scene.liquids.push(LiquidBurst {
        liquid: Liquid::blood(),
        amount: 0.15,
        position: Vec3::Y * 0.1,
        ..Default::default()
    });
    assert!(is_red(pass_time(&mut harness, &mut scene, 1.0)(
        CENTER, CENTER
    )));
    let fog = Fog {
        start: 0.0,
        end: 0.1,
        density: 1.0,
        ..blue_fog()
    };
    scene.fog = Some(fog);
    let pixel = harness.render(&scene);
    assert_close(pixel(CENTER, CENTER), [0.0, 0.0, 0.8], 0.01);
    scene.fog = Some(Fog {
        density: 0.5,
        ..fog
    });
    let [red, _, blue] = harness.render(&scene)(CENTER, CENTER).map(linear);
    assert!(red > 0.003 && (0.39..0.45).contains(&blue), "{red} {blue}");
}
