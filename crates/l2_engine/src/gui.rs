//! Connects [`egui`] to the window and draws it with the renderer's canvas.

use std::{collections::HashMap, mem};

use egui::{
    ClippedPrimitive, FullOutput, ImageData, TextureFilter, TextureId, TextureOptions,
    TextureWrapMode, ViewportId, epaint::Primitive,
};
use glam::Vec2;
use l2_render::{
    Canvas, CanvasVertex, ColorSpace, Paint, Rect, Renderer, Sampling, TextureData, TextureHandle,
    Wrap,
};
use winit::{
    event::{ElementState, WindowEvent},
    window::Window,
};

use crate::Engine;

pub(crate) struct Gui {
    context: egui::Context,
    /// Turns window events into input for egui.
    state: egui_winit::State,
    painter: Painter,
}

impl Gui {
    pub fn new(window: &Window, renderer: &Renderer) -> Self {
        let context = egui::Context::default();
        let state = egui_winit::State::new(
            context.clone(),
            ViewportId::ROOT,
            window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(renderer.max_texture_size() as usize),
        );
        Self {
            context,
            state,
            painter: Painter::default(),
        }
    }

    /// Returns whether the event was meant for the interface, not for the game.
    pub fn window_event(
        &mut self,
        window: &Window,
        event: &WindowEvent,
        cursor_captured: bool,
    ) -> bool {
        // A captured cursor cannot point at anything. Releases still count,
        // because their press may have been what captured the cursor.
        let points = matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                }
        );
        if cursor_captured && points {
            return false;
        }
        let consumed = self.state.on_window_event(window, event).consumed;
        match event {
            // This would also claim Tab when there is nothing to select.
            WindowEvent::KeyboardInput { .. } => self.context.egui_wants_keyboard_input(),
            _ => consumed,
        }
    }

    /// Whether the pointer is above a debug window, or used by one.
    pub fn wants_pointer(&self) -> bool {
        self.context.egui_wants_pointer_input()
    }

    /// Builds the interface for this frame.
    pub fn run(&mut self, engine: &mut Engine, mut ui: impl FnMut(&mut Engine, &mut egui::Ui)) {
        let input = self.state.take_egui_input(&engine.window);
        let mut output = self.context.run_ui(input, |root| ui(engine, root));
        if engine.cursor_captured {
            output.platform_output.cursor_icon = egui::CursorIcon::None;
        } else if engine.interface.points_at_text() {
            output.platform_output.cursor_icon = egui::CursorIcon::Text;
        }
        // The other interface lets input methods work through this as well.
        if output.platform_output.ime.is_none()
            && let Some(cursor) = engine.interface.text_cursor()
        {
            let rect = to_points(cursor, output.pixels_per_point);
            output.platform_output.ime = Some(egui::output::IMEOutput {
                rect,
                cursor_rect: rect,
                should_interrupt_composition: false,
                purpose: egui::IMEPurpose::Normal,
            });
        }
        let platform_output = mem::take(&mut output.platform_output);
        self.state
            .handle_platform_output(&engine.window, platform_output);
        self.painter
            .update(&self.context, output, &mut engine.renderer);
    }

    pub fn clipboard_text(&mut self) -> Option<String> {
        self.state.clipboard_text()
    }

    pub fn set_clipboard_text(&mut self, text: String) {
        self.state.set_clipboard_text(text);
    }

    pub fn paint(&self, canvas: &mut Canvas) {
        self.painter.paint(canvas);
    }
}

fn to_points(rect: Rect, pixels_per_point: f32) -> egui::Rect {
    let point = |v: Vec2| egui::Pos2::from((v / pixels_per_point).to_array());
    egui::Rect::from_min_max(point(rect.min), point(rect.max))
}

/// Keeps the latest output of egui, so that it can be drawn.
#[derive(Default)]
struct Painter {
    textures: HashMap<TextureId, TextureHandle>,
    /// Still needed to draw the latest output, but not after that.
    unused: Vec<TextureId>,
    primitives: Vec<ClippedPrimitive>,
    pixels_per_point: f32,
}

impl Painter {
    fn update(&mut self, context: &egui::Context, mut output: FullOutput, renderer: &mut Renderer) {
        for id in self.unused.drain(..) {
            if let Some(texture) = self.textures.remove(&id) {
                renderer.remove_texture(texture);
            }
        }
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in deltas {
                let data = texture_data(&delta.image, delta.options);
                match (delta.pos, self.textures.get(&id)) {
                    (Some([x, y]), Some(&texture)) => {
                        renderer.update_texture(texture, (x as u32, y as u32), &data);
                    }
                    _ => {
                        let texture = renderer.add_texture(&data);
                        if let Some(replaced) = self.textures.insert(id, texture) {
                            renderer.remove_texture(replaced);
                        }
                    }
                }
            }
        }
        self.unused.extend(output.textures_delta.free.drain());
        self.pixels_per_point = output.pixels_per_point;
        self.primitives = context.tessellate(output.shapes, output.pixels_per_point);
    }

    fn paint(&self, canvas: &mut Canvas) {
        // egui works in points, which are larger than a pixel on dense screens.
        let pixels = |point: egui::Pos2| Vec2::new(point.x, point.y) * self.pixels_per_point;
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in &self.primitives
        {
            // The others are only made by custom painting code for other renderers.
            let Primitive::Mesh(mesh) = primitive else {
                continue;
            };
            let Some(&texture) = self.textures.get(&mesh.texture_id) else {
                continue;
            };
            let vertices = mesh.vertices.iter().map(|vertex| CanvasVertex {
                position: pixels(vertex.pos),
                uv: Vec2::new(vertex.uv.x, vertex.uv.y),
                color: vertex.color.to_array(),
            });
            let paint = Paint {
                texture: Some(texture),
                premultiplied: true,
                clip: Some(Rect {
                    min: pixels(clip_rect.min),
                    max: pixels(clip_rect.max),
                }),
            };
            canvas.triangles(vertices, &mesh.indices, paint);
        }
    }
}

fn texture_data(image: &ImageData, options: TextureOptions) -> TextureData {
    let ImageData::Color(image) = image;
    let wrap = match options.wrap_mode {
        TextureWrapMode::ClampToEdge => Wrap::ClampToEdge,
        TextureWrapMode::Repeat => Wrap::Repeat,
        TextureWrapMode::MirroredRepeat => Wrap::MirroredRepeat,
    };
    TextureData {
        width: image.width() as u32,
        height: image.height() as u32,
        pixels: image.as_raw().to_vec(),
        color_space: ColorSpace::Srgb,
        sampling: Sampling {
            wrap_u: wrap,
            wrap_v: wrap,
            pixelated: options.magnification == TextureFilter::Nearest,
            mipmaps: false,
        },
    }
}

#[cfg(test)]
mod tests;
