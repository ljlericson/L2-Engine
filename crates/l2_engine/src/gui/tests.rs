use egui::{Color32, ColorImage, Event, PointerButton, Pos2, RawInput, pos2, vec2};
use l2_render::{GpuContext, wgpu};

use super::*;

struct Harness {
    context: egui::Context,
    painter: Painter,
    renderer: Renderer,
}

impl Harness {
    fn new() -> Self {
        let gpu = GpuContext::headless().expect("these tests need a graphics adapter");
        Self {
            context: egui::Context::default(),
            painter: Painter::default(),
            renderer: Renderer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb),
        }
    }

    fn run(&mut self, events: Vec<Event>, ui: impl FnMut(&mut egui::Ui)) -> Canvas {
        let input = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
            events,
            ..Default::default()
        };
        let output = self.context.run_ui(input, ui);
        self.painter
            .update(&self.context, output, &mut self.renderer);
        let mut canvas = Canvas::default();
        self.painter.paint(&mut canvas);
        canvas
    }
}

fn window(ui: &mut egui::Ui) {
    egui::Window::new("Test")
        .fixed_pos(pos2(50.0, 50.0))
        .show(ui.ctx(), |ui| ui.label("Hello"));
}

#[test]
fn an_empty_interface_draws_nothing_and_ignores_the_mouse() {
    let mut harness = Harness::new();
    let pointer = Event::PointerMoved(pos2(60.0, 60.0));
    for _ in 0..3 {
        let canvas = harness.run(vec![pointer.clone()], |_| {});
        assert!(canvas.is_empty());
        assert!(!harness.context.egui_wants_pointer_input());
    }
}

#[test]
fn windows_are_drawn_and_only_claim_the_mouse_above_them() {
    let mut harness = Harness::new();
    for (position, claimed) in [((60.0, 60.0), true), ((300.0, 250.0), false)] {
        let mut canvas = Canvas::default();
        // Windows are invisible in their first frame, when their size is unknown.
        for _ in 0..3 {
            let pointer = Event::PointerMoved(position.into());
            canvas = harness.run(vec![pointer], window);
        }
        assert!(!canvas.is_empty());
        assert_eq!(harness.context.egui_wants_pointer_input(), claimed);
    }
}

#[test]
fn clicks_reach_the_interface() {
    let mut harness = Harness::new();
    let button = egui::Rect::from_min_size(pos2(10.0, 10.0), vec2(80.0, 20.0));
    let mut clicks = 0;
    let press = |pressed| Event::PointerButton {
        pos: button.center(),
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    let moved = Event::PointerMoved(button.center());
    for events in [
        vec![],
        vec![moved],
        vec![press(true)],
        vec![press(false)],
        vec![],
    ] {
        harness.run(events, |ui| {
            if ui.put(button, egui::Button::new("Click")).clicked() {
                clicks += 1;
            }
        });
    }
    assert_eq!(clicks, 1);
}

#[test]
fn textures_follow_the_interface() {
    let mut harness = Harness::new();
    harness.run(vec![], window);
    let fonts = harness.painter.textures.len();

    let image = ColorImage::filled([4, 2], Color32::RED);
    let mut texture = harness
        .context
        .load_texture("test", image.clone(), TextureOptions::NEAREST);
    let id = texture.id();
    harness.run(vec![], |ui| {
        ui.image((id, vec2(4.0, 2.0)));
    });
    let first = harness.painter.textures[&id];

    // Changing a part keeps the texture, while new contents may have another size.
    let patch = ColorImage::filled([1, 1], Color32::BLUE);
    texture.set_partial([3, 1], patch, TextureOptions::NEAREST);
    harness.run(vec![], |_| {});
    assert_eq!(harness.painter.textures[&id], first);
    texture.set(
        ColorImage::filled([8, 8], Color32::BLUE),
        TextureOptions::NEAREST,
    );
    harness.run(vec![], |_| {});
    assert_ne!(harness.painter.textures[&id], first);

    drop(texture);
    // The frame in which it is dropped may still show it.
    harness.run(vec![], |_| {});
    harness.run(vec![], |_| {});
    assert_eq!(harness.painter.textures.len(), fonts);
}

#[test]
fn text_is_visible() {
    let mut harness = Harness::new();
    let mut shapes = |text: &str| {
        harness.run(vec![], |ui| {
            ui.label(text);
        });
        let primitives = harness.painter.primitives.iter();
        primitives
            .map(|p| match &p.primitive {
                Primitive::Mesh(mesh) => mesh.vertices.len(),
                _ => 0,
            })
            .sum::<usize>()
    };
    assert_eq!(shapes(""), 0);
    assert_eq!(shapes("Hello"), 5 * 4);
}
