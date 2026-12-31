//! Turns text into letters at the right places.

use std::{collections::HashMap, ops::Range, sync::Arc};

use cosmic_text::{
    Align as LineAlign, Attrs, Buffer, Cursor, Family, FontSystem, Metrics, Shaping, Weight, Wrap,
    fontdb,
};
use glam::{Vec2, Vec4};
use l2_render::{Canvas, CanvasVertex, Paint, Rect, Renderer};

use crate::{Align, Font, TextStyle, atlas::Atlas};

const DEFAULT_FONTS: [&[u8]; 2] = [
    include_bytes!("../fonts/OpenSans-Regular.ttf"),
    include_bytes!("../fonts/OpenSans-Semibold.ttf"),
];

/// Distance between lines, compared to the size of the font.
const LINE_HEIGHT: f32 = 1.35;

/// Everything that determines the shape of a text, except its width.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TextKey {
    text: String,
    font: Font,
    /// In pixels, as the bits of an `f32`.
    size: u32,
    weight: u16,
}

impl TextKey {
    pub fn new(text: String, style: &TextStyle, scale: f32) -> Self {
        Self {
            text,
            font: style.font,
            size: (style.size * scale).max(1.0).to_bits(),
            weight: style.weight,
        }
    }
}

/// A text that was shown recently.
struct Paragraph {
    buffer: Buffer,
    /// Sizes for the widths that the layout asked for.
    sizes: Vec<(Option<f32>, Vec2)>,
    last_used: u64,
}

pub(crate) struct Text {
    fonts: FontSystem,
    families: Vec<String>,
    paragraphs: HashMap<TextKey, Paragraph>,
    atlas: Atlas,
    frame: u64,
}

impl Text {
    pub fn new() -> Self {
        // Fonts of the operating system are left out, because the game would look
        // different on every computer.
        let database = fontdb::Database::new();
        // Letters missing in one font are taken from the others that were added.
        let fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
        let mut text = Self {
            fonts,
            families: Vec::new(),
            paragraphs: HashMap::new(),
            atlas: Atlas::new(),
            frame: 0,
        };
        for font in DEFAULT_FONTS {
            text.add_font(font.to_vec());
        }
        text
    }

    /// Returns `None` if the data is not a font.
    pub fn add_font(&mut self, data: Vec<u8>) -> Option<Font> {
        let database = self.fonts.db_mut();
        let faces = database.load_font_source(fontdb::Source::Binary(Arc::new(data)));
        let face = database.face(*faces.first()?)?;
        let family = face.families.first()?.0.clone();
        // It may add something that was missing in a text.
        self.paragraphs.clear();
        let index = self.families.iter().position(|known| *known == family);
        let index = index.unwrap_or_else(|| {
            self.families.push(family);
            self.families.len() - 1
        });
        Some(Font(index as u32))
    }

    /// Must be called before the texts of a new frame are drawn.
    pub fn start_frame(&mut self, renderer: &mut Renderer) {
        let frame = self.frame;
        self.paragraphs.retain(|_, text| text.last_used == frame);
        self.frame += 1;
        self.atlas.trim(renderer);
    }

    /// The size in pixels when lines are broken to fit into a width. A single word
    /// can still be wider.
    pub fn measure(&mut self, key: &TextKey, width: Option<f32>) -> Vec2 {
        let paragraph = paragraph(
            &mut self.paragraphs,
            &mut self.fonts,
            &self.families,
            key,
            self.frame,
        );
        if let Some((_, size)) = paragraph.sizes.iter().find(|(w, _)| *w == width) {
            return *size;
        }
        arrange(&mut paragraph.buffer, &mut self.fonts, width);
        let mut size = Vec2::ZERO;
        for line in paragraph.buffer.layout_runs() {
            size.x = size.x.max(line.line_w);
            size.y = size.y.max(line.line_top + line.line_height);
        }
        let size = size.ceil();
        paragraph.sizes.push((width, size));
        size
    }

    /// The horizontal distance from the start of a line to a byte of its text.
    pub fn offset(&mut self, key: &TextKey, index: usize) -> f32 {
        let line = self.line(key);
        let cursor = Cursor::new(0, index);
        let run = line.layout_runs().next();
        run.and_then(|run| run.cursor_position(&cursor))
            .unwrap_or(0.0)
    }

    /// The byte of a line's text that is closest to a horizontal distance from its start.
    pub fn index_at(&mut self, key: &TextKey, offset: f32) -> usize {
        let cursor = self.line(key).hit(offset, 0.0);
        cursor.map_or(0, |cursor| cursor.index)
    }

    /// Start and width of the parts of a line that belong to a range of its text. There are
    /// several if the text has different directions.
    pub fn parts(&mut self, key: &TextKey, range: Range<usize>) -> Vec<(f32, f32)> {
        let line = self.line(key);
        let (start, end) = (Cursor::new(0, range.start), Cursor::new(0, range.end));
        let run = line.layout_runs().next();
        run.map_or(Vec::new(), |run| run.highlight(start, end).collect())
    }

    /// A text without line breaks.
    fn line(&mut self, key: &TextKey) -> &Buffer {
        let paragraph = paragraph(
            &mut self.paragraphs,
            &mut self.fonts,
            &self.families,
            key,
            self.frame,
        );
        arrange(&mut paragraph.buffer, &mut self.fonts, None);
        &paragraph.buffer
    }

    /// Draws a text whose top left corner is at `position`. Without a width, its lines are
    /// not broken. Only what is inside of `clip` is visible.
    #[expect(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        key: &TextKey,
        position: Vec2,
        width: Option<f32>,
        color: Vec4,
        align: Align,
        clip: Option<Rect>,
        canvas: &mut Canvas,
        renderer: &mut Renderer,
    ) {
        let paragraph = paragraph(
            &mut self.paragraphs,
            &mut self.fonts,
            &self.families,
            key,
            self.frame,
        );
        // Rounding must not break a line that just fits.
        arrange(
            &mut paragraph.buffer,
            &mut self.fonts,
            width.map(|width| width + 1.0),
        );
        let tint = CanvasVertex::encode(color);
        // Keeps the colors of emojis, but not their opacity.
        let white = CanvasVertex::encode(Vec4::ONE.with_w(color.w));
        for line in paragraph.buffer.layout_runs() {
            let space = width.map_or(0.0, |width| width - line.line_w);
            let indent = match align {
                Align::Start | Align::Stretch => 0.0,
                Align::Center => (space / 2.0).round(),
                Align::End => space.round(),
            };
            let start = position + Vec2::new(indent, line.line_y);
            for glyph in line.glyphs {
                let glyph = glyph.physical(start.into(), 1.0);
                let Some(image) = self.atlas.glyph(glyph.cache_key, &mut self.fonts, renderer)
                else {
                    continue;
                };
                let min = Vec2::new(glyph.x as f32, glyph.y as f32) + image.offset.as_vec2();
                let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
                let vertices = corners.map(|corner| CanvasVertex {
                    position: min + image.size * corner,
                    uv: image.uv_min + (image.uv_max - image.uv_min) * corner,
                    color: if image.colored { white } else { tint },
                });
                let paint = Paint {
                    texture: Some(image.texture),
                    clip,
                    ..Default::default()
                };
                canvas.triangles(vertices, &[0, 1, 2, 0, 2, 3], paint);
            }
        }
    }
}

/// Looks up a text or prepares it. Finding the shapes and distances of letters
/// takes much longer than breaking lines, so this is worth remembering.
fn paragraph<'a>(
    paragraphs: &'a mut HashMap<TextKey, Paragraph>,
    fonts: &mut FontSystem,
    families: &[String],
    key: &TextKey,
    frame: u64,
) -> &'a mut Paragraph {
    if !paragraphs.contains_key(key) {
        let size = f32::from_bits(key.size);
        let metrics = Metrics::new(size, (size * LINE_HEIGHT).round());
        let mut buffer = Buffer::new(fonts, metrics);
        // Without this, too narrow elements would break words anywhere.
        buffer.set_wrap(Wrap::Word);
        let attributes = Attrs::new()
            .family(Family::Name(&families[key.font.0 as usize]))
            .weight(Weight(key.weight));
        let align = Some(LineAlign::Left);
        buffer.set_text(&key.text, &attributes, Shaping::Advanced, align);
        let paragraph = Paragraph {
            buffer,
            sizes: Vec::new(),
            last_used: frame,
        };
        paragraphs.insert(key.clone(), paragraph);
    }
    let paragraph = paragraphs.get_mut(key).unwrap();
    paragraph.last_used = frame;
    paragraph
}

/// Breaks the lines of a text.
fn arrange(buffer: &mut Buffer, fonts: &mut FontSystem, width: Option<f32>) {
    buffer.set_size(width, None);
    buffer.shape_until_scroll(fonts, false);
}
