//! Flat shapes on top of the finished image, for user interfaces.

use std::{
    f32::consts::{FRAC_PI_2, SQRT_2},
    ops::Range,
};

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec4};

use crate::{
    TextureHandle,
    gpu_util::{bind_group, shader, uniform_buffer},
    texture::GpuTexture,
};

/// A rectangle in pixels, starting at the top left of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub fn new(min: Vec2, size: Vec2) -> Self {
        Self {
            min,
            max: min + size,
        }
    }

    pub fn centered(center: Vec2, size: Vec2) -> Self {
        Self::new(center - size / 2.0, size)
    }

    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }

    pub fn contains(&self, point: Vec2) -> bool {
        point.cmpge(self.min).all() && point.cmplt(self.max).all()
    }

    /// Moves every side inward by `distance`.
    pub fn shrink(&self, distance: f32) -> Self {
        Self {
            min: self.min + distance,
            max: self.max - distance,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct CanvasVertex {
    /// In pixels, starting at the top left of the screen.
    pub position: Vec2,
    pub uv: Vec2,
    /// Multiplies the texture. Unlike other colors, this is in sRGB and already
    /// multiplied by alpha; see [`CanvasVertex::encode`].
    pub color: [u8; 4],
}

impl CanvasVertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
        0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4,
    ];

    /// Converts a linear color with separate alpha to the format of a vertex.
    pub fn encode(color: Vec4) -> [u8; 4] {
        let color = color.clamp(Vec4::ZERO, Vec4::ONE);
        let byte = |value: f32| (value * 255.0).round() as u8;
        let srgb = |linear: f32| {
            byte(if linear <= 0.0031308 {
                linear * 12.92
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            })
        };
        let [r, g, b] = (color.truncate() * color.w).to_array().map(srgb);
        [r, g, b, byte(color.w)]
    }
}

/// How to draw triangles on a [`Canvas`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Paint {
    /// Plain colors if `None`.
    pub texture: Option<TextureHandle>,
    /// Whether the texture's colors are already multiplied by its alpha, which
    /// ordinary image files are not.
    pub premultiplied: bool,
    /// Hides everything outside, rounded to whole pixels.
    pub clip: Option<Rect>,
}

#[derive(Clone, Debug)]
struct Batch {
    paint: Paint,
    indices: Range<u32>,
}

/// Flat shapes to draw on top of a scene. Later ones cover earlier ones.
///
/// Positions are in pixels, starting at the top left of the screen. Exposure,
/// tone mapping and bloom do not apply.
#[derive(Clone, Debug, Default)]
pub struct Canvas {
    vertices: Vec<CanvasVertex>,
    indices: Vec<u32>,
    batches: Vec<Batch>,
}

impl Canvas {
    /// Fills a rectangle with a linear color, where the last component is opacity.
    pub fn rect(&mut self, rect: Rect, color: Vec4) {
        self.quad(rect, color, Paint::default());
    }

    /// Stretches a texture over a rectangle and multiplies it by a linear color.
    pub fn image(&mut self, rect: Rect, texture: TextureHandle, tint: Vec4) {
        let paint = Paint {
            texture: Some(texture),
            ..Default::default()
        };
        self.quad(rect, tint, paint);
    }

    /// Fills a rectangle whose corners are quarter circles, with smooth edges.
    pub fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Vec4) {
        if radius <= 0.0 {
            return self.rect(rect, color);
        }
        let outline = Outline::new(rect, radius);
        self.rings(&outline, &[(-0.5, 0.0), (0.5, 1.0)], color);
        // The inner ring is convex, so triangles from one of its points fill it.
        let count = outline.points as u32;
        let first = self.vertices.len() as u32 - count;
        for i in 1..count - 1 {
            self.indices.extend([first, first + i, first + i + 1]);
        }
        self.extend_last_batch();
    }

    /// Draws a line of a given width along the inside of a rounded rectangle.
    pub fn rounded_border(&mut self, rect: Rect, radius: f32, width: f32, color: Vec4) {
        let width = width.max(1.0);
        let rings = [
            (-0.5, 0.0),
            (0.5, 1.0),
            (width - 0.5, 1.0),
            (width + 0.5, 0.0),
        ];
        self.rings(&Outline::new(rect, radius), &rings, color);
    }

    /// Connects outlines at several distances from the edge. Each has its own
    /// opacity, which blends into the next.
    fn rings(&mut self, outline: &Outline, rings: &[(f32, f32)], color: Vec4) {
        let count = outline.points as u32;
        let vertices = rings.iter().flat_map(|&(inset, opacity)| {
            let color = CanvasVertex::encode(color.truncate().extend(color.w * opacity));
            outline.at(inset).map(move |position| CanvasVertex {
                position,
                uv: Vec2::ZERO,
                color,
            })
        });
        let mut indices = Vec::new();
        for ring in 0..rings.len() as u32 - 1 {
            let (outer, inner) = (ring * count, (ring + 1) * count);
            for i in 0..count {
                let next = (i + 1) % count;
                indices.extend([outer + i, outer + next, inner + next]);
                indices.extend([outer + i, inner + next, inner + i]);
            }
        }
        self.triangles(vertices, &indices, Paint::default());
    }

    /// Includes indices that were added after the last batch.
    fn extend_last_batch(&mut self) {
        if let Some(batch) = self.batches.last_mut() {
            batch.indices.end = self.indices.len() as u32;
        }
    }

    /// Draws everything from another canvas on top.
    pub fn append(&mut self, other: &Canvas) {
        let first = self.vertices.len() as u32;
        let start = self.indices.len() as u32;
        self.vertices.extend_from_slice(&other.vertices);
        self.indices.extend(other.indices.iter().map(|i| first + i));
        self.batches.extend(other.batches.iter().map(|batch| Batch {
            paint: batch.paint,
            indices: start + batch.indices.start..start + batch.indices.end,
        }));
    }

    fn quad(&mut self, Rect { min, max }: Rect, color: Vec4, paint: Paint) {
        let color = CanvasVertex::encode(color);
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        let vertices = corners.map(|uv| CanvasVertex {
            position: min + (max - min) * uv,
            uv,
            color,
        });
        self.triangles(vertices, &[0, 1, 2, 0, 2, 3], paint);
    }

    /// Draws any triangles. Every three indices, which count from the first of
    /// these vertices, form one. They can face either way.
    pub fn triangles(
        &mut self,
        vertices: impl IntoIterator<Item = CanvasVertex>,
        indices: &[u32],
        paint: Paint,
    ) {
        let first = self.vertices.len() as u32;
        let start = self.indices.len() as u32;
        self.vertices.extend(vertices);
        self.indices.extend(indices.iter().map(|i| first + i));
        let end = self.indices.len() as u32;
        match self.batches.last_mut() {
            Some(batch) if batch.paint == paint => batch.indices.end = end,
            _ => self.batches.push(Batch {
                paint,
                indices: start..end,
            }),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.batches.clear();
    }
}

/// The edge of a rounded rectangle.
struct Outline {
    rect: Rect,
    radius: f32,
    /// Number of points along the whole edge.
    points: usize,
}

impl Outline {
    fn new(rect: Rect, radius: f32) -> Self {
        let radius = radius.clamp(0.0, rect.size().min_element().max(0.0) / 2.0);
        // Enough that no line strays from the circle by a visible amount.
        let per_corner = (radius.sqrt() * 2.5).ceil() as usize + 1;
        Self {
            rect,
            radius,
            points: per_corner * 4,
        }
    }

    /// The points at a distance from the edge, where positive is inside.
    fn at(&self, inset: f32) -> impl Iterator<Item = Vec2> + use<> {
        let per_corner = self.points / 4;
        let radius = (self.radius - inset).max(0.0);
        let centers = self.rect.shrink(self.radius.max(inset));
        let steps = (per_corner - 1).max(1) as f32;
        (0..self.points).map(move |i| {
            let (corner, step) = (i / per_corner, i % per_corner);
            let center = match corner {
                0 => centers.max,
                1 => Vec2::new(centers.min.x, centers.max.y),
                2 => centers.min,
                _ => Vec2::new(centers.max.x, centers.min.y),
            };
            let direction = match per_corner {
                // A sharp corner is a single point that moves diagonally.
                1 => Vec2::from_angle((corner as f32 + 0.5) * FRAC_PI_2) * SQRT_2,
                _ => Vec2::from_angle((corner as f32 + step as f32 / steps) * FRAC_PI_2),
            };
            center + direction * radius
        })
    }
}

pub(crate) struct CanvasRenderer {
    /// Indexed by whether the texture is premultiplied.
    pipelines: [wgpu::RenderPipeline; 2],
    screen: wgpu::Buffer,
    screen_bind_group: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
}

impl CanvasRenderer {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let module = shader(device, "canvas", &[include_str!("shaders/canvas.wgsl")]);
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let screen_layout = layout(
            "canvas screen",
            &[entry(
                0,
                wgpu::ShaderStages::VERTEX,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            )],
        );
        let texture_layout = layout(
            "canvas texture",
            &[
                entry(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        );
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("canvas"),
            bind_group_layouts: &[Some(&screen_layout), Some(&texture_layout)],
            ..Default::default()
        });
        let entry_points = [
            ("vs_straight", "fs_straight"),
            ("vs_premultiplied", "fs_premultiplied"),
        ];
        let pipelines = entry_points.map(|(vertex, fragment)| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("canvas"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<CanvasVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &CanvasVertex::ATTRIBUTES,
                    })],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        });

        let screen = uniform_buffer(device, "canvas screen", 16);
        Self {
            pipelines,
            screen_bind_group: bind_group(
                device,
                "canvas screen",
                &screen_layout,
                &[(0, screen.as_entire_binding())],
            ),
            screen,
            texture_layout,
            vertices: create_buffer(device, wgpu::BufferUsages::VERTEX, 1 << 12),
            indices: create_buffer(device, wgpu::BufferUsages::INDEX, 1 << 12),
        }
    }

    pub fn draw<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        canvas: &Canvas,
        texture: impl Fn(Option<TextureHandle>) -> &'a GpuTexture,
    ) {
        if canvas.is_empty() {
            return;
        }
        let screen = [size.0 as f32, size.1 as f32, 0.0, 0.0];
        queue.write_buffer(&self.screen, 0, bytemuck::bytes_of(&screen));
        upload(device, queue, &mut self.vertices, &canvas.vertices);
        upload(device, queue, &mut self.indices, &canvas.indices);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("canvas"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_bind_group(0, &self.screen_bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for Batch { paint, indices } in &canvas.batches {
            let Some([x, y, width, height]) = scissor(paint.clip, size) else {
                continue;
            };
            let texture = texture(paint.texture);
            let bind_group = bind_group(
                device,
                "canvas texture",
                &self.texture_layout,
                &[
                    (0, wgpu::BindingResource::TextureView(&texture.view)),
                    (1, wgpu::BindingResource::Sampler(&texture.sampler)),
                ],
            );
            pass.set_pipeline(&self.pipelines[usize::from(paint.premultiplied)]);
            pass.set_scissor_rect(x, y, width, height);
            pass.set_bind_group(1, &bind_group, &[]);
            pass.draw_indexed(indices.clone(), 0, 0..1);
        }
    }
}

/// The visible pixels as x, y, width and height, or `None` if there are none.
fn scissor(clip: Option<Rect>, size: (u32, u32)) -> Option<[u32; 4]> {
    let Some(clip) = clip else {
        return Some([0, 0, size.0, size.1]);
    };
    // Converting to integers also turns negative numbers into 0.
    let x = |value: f32| (value.round() as u32).min(size.0);
    let y = |value: f32| (value.round() as u32).min(size.1);
    let (left, right) = (x(clip.min.x), x(clip.max.x));
    let (top, bottom) = (y(clip.min.y), y(clip.max.y));
    (left < right && top < bottom).then(|| [left, top, right - left, bottom - top])
}

fn create_buffer(device: &wgpu::Device, usage: wgpu::BufferUsages, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("canvas"),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Fills a buffer, after replacing it by a larger one if necessary.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buffer: &mut wgpu::Buffer,
    data: &[impl Pod],
) {
    let bytes: &[u8] = bytemuck::cast_slice(data);
    let size = bytes.len() as u64;
    if size > buffer.size() {
        *buffer = create_buffer(device, buffer.usage(), size.next_power_of_two());
    }
    queue.write_buffer(buffer, 0, bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_with_the_same_paint_are_drawn_together() {
        let mut canvas = Canvas::default();
        let rect = Rect::new(Vec2::ZERO, Vec2::ONE);
        canvas.rect(rect, Vec4::ONE);
        canvas.rect(rect, Vec4::W);
        canvas.image(rect, TextureHandle::for_test(3), Vec4::ONE);
        canvas.rect(rect, Vec4::ONE);
        let ranges: Vec<_> = canvas.batches.iter().map(|b| b.indices.clone()).collect();
        assert_eq!(ranges, [0..12, 12..18, 18..24]);
        assert_eq!(canvas.indices[6..12], [4, 5, 6, 4, 6, 7]);
    }

    #[test]
    fn appended_shapes_keep_their_own_vertices() {
        let rect = Rect::new(Vec2::ZERO, Vec2::ONE);
        let mut first = Canvas::default();
        first.rect(rect, Vec4::ONE);
        let mut second = first.clone();
        second.image(rect, TextureHandle::for_test(1), Vec4::ONE);
        first.append(&second);
        assert_eq!(first.vertices.len(), 12);
        assert_eq!(first.indices[12..], [8, 9, 10, 8, 10, 11]);
        let last = first.batches.last().unwrap();
        assert_eq!(last.indices, 12..18);
        assert!(last.paint.texture.is_some());
    }

    #[test]
    fn outlines_follow_the_edge() {
        let rect = Rect::new(Vec2::ZERO, Vec2::splat(100.0));
        let bounds = |radius, inset| {
            let points: Vec<_> = Outline::new(rect, radius).at(inset).collect();
            let min = points.iter().copied().reduce(Vec2::min).unwrap();
            let max = points.iter().copied().reduce(Vec2::max).unwrap();
            (min, max)
        };
        for radius in [0.0, 0.3, 10.0, 50.0, 999.0] {
            for inset in [-0.5, 0.0, 0.5, 20.0] {
                let (min, max) = bounds(radius, inset);
                assert!(min.abs_diff_eq(Vec2::splat(inset), 1e-3), "{radius} {min}");
                assert!(max.abs_diff_eq(Vec2::splat(100.0 - inset), 1e-3));
            }
        }
    }

    #[test]
    fn clipping_stays_on_the_screen() {
        let clip = |x0, y0, x1, y1| {
            let rect = Rect {
                min: Vec2::new(x0, y0),
                max: Vec2::new(x1, y1),
            };
            scissor(Some(rect), (100, 50))
        };
        assert_eq!(scissor(None, (100, 50)), Some([0, 0, 100, 50]));
        assert_eq!(clip(10.4, 9.6, 20.0, 30.0), Some([10, 10, 10, 20]));
        assert_eq!(
            clip(-5.0, 40.0, 500.0, f32::INFINITY),
            Some([0, 40, 100, 10])
        );
        assert_eq!(clip(100.0, 0.0, 120.0, 50.0), None);
        assert_eq!(clip(30.0, 0.0, 20.0, 50.0), None);
    }

    #[test]
    fn colors_are_multiplied_by_alpha_before_encoding() {
        assert_eq!(CanvasVertex::encode(Vec4::ONE), [255; 4]);
        let half_white = Vec4::new(1.0, 1.0, 1.0, 0.5);
        assert_eq!(CanvasVertex::encode(half_white), [188, 188, 188, 128]);
        assert_eq!(CanvasVertex::encode(Vec4::W * 0.25), [0, 0, 0, 64]);
    }
}
