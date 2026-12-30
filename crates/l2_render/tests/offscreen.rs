//! Renders to a texture and checks the resulting pixels. Needs a GPU or a
//! software Vulkan driver such as llvmpipe.

use glam::{Mat4, Vec2, Vec3};
use l2_render::{
    Camera, GpuContext, Material, MaterialHandle, MeshData, Renderer, Sampling, Scene, TextureData,
    wgpu,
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

    fn color(&mut self, color: Vec3) -> MaterialHandle {
        self.renderer.add_material(&Material::colored(color))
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

fn scene() -> Scene {
    Scene {
        camera: Camera {
            position: Vec3::new(0.0, 0.0, 5.0),
            ..Default::default()
        },
        ambient: Vec3::ONE,
        clear_color: Vec3::ZERO,
        ..Default::default()
    }
}

#[test]
fn cube_covers_the_center_but_not_the_corners() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let mut scene = scene();
    scene.draw(cube, harness.color(Vec3::X), Mat4::IDENTITY);

    let pixel = harness.render(&scene);
    assert_eq!(pixel(SIZE / 2, SIZE / 2), [255, 0, 0]);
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
        assert_eq!(pixel(SIZE / 2, SIZE / 2), [255, 0, 0]);
    }
}

#[test]
fn faces_turned_away_from_the_sun_get_only_ambient_light() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let mut scene = scene();
    scene.ambient = Vec3::ZERO;
    scene.draw(cube, harness.color(Vec3::ONE), Mat4::IDENTITY);

    // The camera sees the +Z face, which light travelling along -Z hits.
    scene.sun.direction = Vec3::NEG_Z;
    assert_eq!(harness.render(&scene)(SIZE / 2, SIZE / 2), [255; 3]);
    scene.sun.direction = Vec3::Z;
    assert_eq!(harness.render(&scene)(SIZE / 2, SIZE / 2), [0; 3]);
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
    assert_eq!(pixel(SIZE / 2 + 17, SIZE / 2), [255, 0, 0]);
    assert_eq!(pixel(SIZE / 2 - 17, SIZE / 2), [0, 255, 0]);
    assert_eq!(pixel(SIZE / 2, SIZE / 2), [0, 0, 0]);
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [255, 255, 255, 0];

fn texture(width: u32, pixels: &[[u8; 4]]) -> TextureData {
    TextureData {
        width,
        height: pixels.len() as u32 / width,
        pixels: pixels.concat(),
        sampling: Sampling {
            pixelated: true,
            ..Default::default()
        },
    }
}

#[test]
fn textures_appear_upright_and_unmirrored() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.0));
    let texture = texture(2, &[RED, GREEN, BLUE, [255; 4]]);
    let texture = harness.renderer.add_texture(&texture);
    let material = harness.renderer.add_material(&Material::textured(texture));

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
    let mut scene = scene();
    let material = harness.renderer.add_material(&Material::textured(texture));
    scene.sun.color = Vec3::ZERO; // Leaves only full ambient light.
    scene.draw(cube, material, Mat4::IDENTITY);

    // Half of full brightness is 188 in sRGB; averaging sRGB values gives 128.
    let [value, ..] = harness.render(&scene)(SIZE / 2 + 3, SIZE / 2 + 5);
    assert!((186..=190).contains(&value), "got {value}");
}

#[test]
fn alpha_cutoff_leaves_holes() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(2.0));
    let texture = harness.renderer.add_texture(&texture(2, &[RED, CLEAR]));
    for (alpha_cutoff, right) in [(Some(0.5), [0; 3]), (None, [255; 3])] {
        let material = harness.renderer.add_material(&Material {
            alpha_cutoff,
            ..Material::textured(texture)
        });
        let mut scene = scene();
        scene.draw(cube, material, Mat4::IDENTITY);
        let pixel = harness.render(&scene);
        assert_eq!(pixel(24, 32), [255, 0, 0]);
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

    for (double_sided, back_color) in [(false, [0; 3]), (true, [255; 3])] {
        let material = harness.renderer.add_material(&Material {
            double_sided,
            ..Default::default()
        });
        for (transform, expected) in [(front, [255; 3]), (back, back_color)] {
            // Mirroring reverses the winding but must not change what is visible
            // or how it is lit.
            for transform in [transform, mirror * transform] {
                let mut scene = scene();
                scene.ambient = Vec3::ZERO;
                scene.sun.direction = Vec3::NEG_Z;
                scene.draw(plane, material, transform);
                assert_eq!(harness.render(&scene)(SIZE / 2, SIZE / 2), expected);
            }
        }
    }
}
