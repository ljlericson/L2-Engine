//! Renders to a texture and checks the resulting pixels. Needs a GPU or a
//! software Vulkan driver such as llvmpipe.

use glam::{Mat4, Quat, Vec2, Vec3};
use l2_render::{
    Atmosphere, Camera, Clouds, ColorSpace, GpuContext, Material, MaterialHandle, MeshData,
    Renderer, Sampling, Scene, Sky, Sun, TextureData, TextureHandle, ToneMapping, wgpu,
};

const SIZE: u32 = 64; // 64 * 4 bytes is exactly the required 256-byte row alignment.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Harness {
    gpu: GpuContext,
    renderer: Renderer,
}

impl Harness {
    fn new() -> Self {
        let gpu = GpuContext::headless().expect("these tests need a graphics adapter");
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
    assert!(
        f32::from(corner) < 0.9 * f32::from(open),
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
