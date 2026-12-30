//! Renders to a texture and checks the resulting pixels. Needs a GPU or a
//! software Vulkan driver such as llvmpipe.

use glam::{Mat4, Vec3};
use l2_render::{Camera, GpuContext, MeshData, Renderer, Scene, wgpu};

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
    scene.draw(cube, Mat4::IDENTITY, Vec3::X);

    let pixel = harness.render(&scene);
    assert_eq!(pixel(SIZE / 2, SIZE / 2), [255, 0, 0]);
    assert_eq!(pixel(0, 0), [0, 0, 0]);
}

#[test]
fn nearer_objects_hide_farther_ones_in_any_draw_order() {
    let mut harness = Harness::new();
    let cube = harness.renderer.add_mesh(&MeshData::cube(1.0));
    let near = (Mat4::from_translation(Vec3::Z), Vec3::X);
    let far = (Mat4::from_translation(-Vec3::Z), Vec3::Y);

    for order in [[near, far], [far, near]] {
        let mut scene = scene();
        for (transform, color) in order {
            scene.draw(cube, transform, color);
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
    scene.draw(cube, Mat4::IDENTITY, Vec3::ONE);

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
    let mut scene = scene();
    // Interleave meshes, all out of view, then add one visible cube of each.
    for i in 0..500 {
        let mesh = if i % 2 == 0 { large } else { small };
        scene.draw(mesh, Mat4::from_translation(Vec3::Z * 100.0), Vec3::ONE);
    }
    scene.draw(large, Mat4::from_translation(Vec3::X * 1.5), Vec3::X);
    scene.draw(small, Mat4::from_translation(Vec3::X * -1.5), Vec3::Y);

    let pixel = harness.render(&scene);
    // At distance 5 and a 60 degree FOV, x = 1.5 lands about 17 pixels off center.
    assert_eq!(pixel(SIZE / 2 + 17, SIZE / 2), [255, 0, 0]);
    assert_eq!(pixel(SIZE / 2 - 17, SIZE / 2), [0, 255, 0]);
    assert_eq!(pixel(SIZE / 2, SIZE / 2), [0, 0, 0]);
}
