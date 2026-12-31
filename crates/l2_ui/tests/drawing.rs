//! Draws interfaces to a texture and checks the resulting pixels. Needs a GPU or
//! a software Vulkan driver such as llvmpipe.

use glam::{Vec2, Vec3, Vec4};
use l2_render::{GpuContext, Renderer, Scene, Sky, Sun, wgpu};
use l2_ui::{Align, Edges, Interface, Length, Style, TextStyle, Ui};

const SIZE: u32 = 128; // The rows of a copy must be a multiple of 256 bytes.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Harness {
    gpu: GpuContext,
    renderer: Renderer,
    interface: Interface,
}

impl Harness {
    fn new() -> Self {
        let gpu = GpuContext::headless().expect("these tests need a graphics adapter");
        Self {
            renderer: Renderer::new(&gpu, FORMAT),
            interface: Interface::new(),
            gpu,
        }
    }

    /// Returns the brightness of each pixel, row by row.
    fn draw(&mut self, scale: f32, describe: impl FnOnce(&mut Ui)) -> Vec<u8> {
        let mut ui = self.interface.start(Vec2::splat(SIZE as f32), scale);
        describe(&mut ui);
        self.interface.finish(ui, &mut self.renderer);
        let mut scene = Scene {
            sun: Sun {
                color: Vec3::ZERO,
                ..Default::default()
            },
            sky: Sky::Uniform(Vec3::ZERO),
            ..Default::default()
        };
        self.interface.paint(&mut scene.canvas);

        let device = &self.gpu.device;
        let size = wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        self.renderer.render(&view, (SIZE, SIZE), &scene);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(SIZE * SIZE * 4),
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
            size,
        );
        self.gpu.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |result| result.unwrap());
        let wait = wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        };
        device.poll(wait).unwrap();
        let pixels = buffer.get_mapped_range(..).unwrap();
        pixels.chunks(4).map(|pixel| pixel[1]).collect()
    }
}

/// The first and last column and row with something visible.
fn bounds(pixels: &[u8]) -> [u32; 4] {
    let visible = (0..SIZE * SIZE).filter(|&i| pixels[i as usize] > 20);
    visible.fold([SIZE, SIZE, 0, 0], |[x0, y0, x1, y1], i| {
        let (x, y) = (i % SIZE, i / SIZE);
        [x0.min(x), y0.min(y), x1.max(x), y1.max(y)]
    })
}

#[test]
fn text_is_drawn_where_it_belongs() {
    let mut harness = Harness::new();
    let mut letter = |scale: f32, align| {
        bounds(&harness.draw(scale, |ui| {
            let style = Style {
                width: Length::Fraction(1.0),
                padding: Edges::all(10.0),
                align: Align::Stretch,
                ..Default::default()
            };
            let text = TextStyle {
                size: 20.0,
                align,
                ..Default::default()
            };
            ui.container(style, |ui| ui.text("H", text));
        }))
    };
    let [left, top, right, bottom] = letter(1.0, Align::Start);
    // A capital letter is about 0.7 times as high as the font.
    assert!((13..=16).contains(&(bottom - top + 1)), "{top} to {bottom}");
    assert!((11..=13).contains(&left), "{left}");
    assert!((12..=18).contains(&top), "{top}");

    let centered = letter(1.0, Align::Center);
    assert!((centered[0] + centered[2]).abs_diff(SIZE - 1) <= 2);
    let end = letter(1.0, Align::End);
    assert!((SIZE - 13..=SIZE - 11).contains(&end[2]), "{end:?}");

    let large = letter(2.0, Align::Start);
    let (small, large) = (right - left + 1, large[2] - large[0] + 1);
    assert!(large.abs_diff(2 * small) <= 2, "{small} and {large}");
}

#[test]
fn heavier_text_is_thicker_and_letters_are_solid() {
    let mut harness = Harness::new();
    let mut sum = |weight| {
        let pixels = harness.draw(1.0, |ui| {
            let style = TextStyle {
                size: 60.0,
                weight,
                ..Default::default()
            };
            ui.text("HI", style);
        });
        assert_eq!(pixels.iter().max(), Some(&255));
        pixels.iter().map(|&pixel| u32::from(pixel)).sum::<u32>()
    };
    assert!(sum(600) as f32 > 1.1 * sum(400) as f32);
}

#[test]
fn many_letters_do_not_mix_up_or_run_out_of_space() {
    let mut harness = Harness::new();
    let sample = |ui: &mut Ui| ui.label("Sample text");
    let before = harness.draw(1.0, sample);
    for i in 0..40 {
        harness.draw(1.0, |ui| {
            let style = TextStyle {
                size: 100.0 + i as f32,
                ..Default::default()
            };
            ui.text("ABCDEFGHIJKLMNOPQRSTUVWXYZ", style);
        });
    }
    assert_eq!(harness.draw(1.0, sample), before);
}

#[test]
fn a_border_hides_the_edge_of_the_background() {
    let mut harness = Harness::new();
    let pixels = harness.draw(1.0, |ui| {
        let style = Style {
            width: 100.0.into(),
            height: 100.0.into(),
            background: Vec4::new(1.0, 1.0, 1.0, 1.0),
            border_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
            border_width: 10.0,
            corner_radius: 30.0,
            ..Default::default()
        };
        ui.container(style, |_| {});
    });
    assert_eq!(bounds(&pixels), [10, 10, 89, 89]);
}

#[test]
fn text_in_a_field_does_not_leave_it() {
    let mut harness = Harness::new();
    let mut draw = |text: &str| {
        let mut text = text.to_owned();
        harness.draw(1.0, |ui| {
            let row = Style {
                width: Length::Fraction(1.0),
                padding: Edges::all(20.0),
                ..Default::default()
            };
            ui.container(row, |ui| ui.text_field("field", &mut text));
        })
    };
    let (empty, short, long) = (draw(""), draw("H"), draw(&"H".repeat(50)));
    assert_eq!(bounds(&long), bounds(&empty));
    let bright = |pixels: &[u8]| pixels.iter().filter(|&&pixel| pixel > 200).count();
    assert_eq!(bright(&empty), 0);
    assert!(bright(&short) > 0 && bright(&long) > 4 * bright(&short));
}
