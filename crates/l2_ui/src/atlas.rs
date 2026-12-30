//! Keeps images of letters in textures.

use std::collections::HashMap;

use cosmic_text::{CacheKey, FontSystem, SwashCache, SwashContent};
use glam::{IVec2, UVec2, Vec2};
use l2_render::{ColorSpace, Renderer, Sampling, TextureData, TextureHandle, Wrap};

/// Width and height of a texture.
const PAGE_SIZE: u32 = 1024;
/// When there are more, unused letters are likely among them.
const MAX_PAGES: usize = 4;
/// Keeps neighbors from bleeding into each other.
const GAP: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Glyph {
    pub texture: TextureHandle,
    pub uv_min: Vec2,
    pub uv_max: Vec2,
    /// In pixels.
    pub size: Vec2,
    /// From the start of the letter on the baseline to its top left pixel.
    pub offset: IVec2,
    /// Has its own colors, like an emoji.
    pub colored: bool,
}

pub(crate) struct Atlas {
    swash: SwashCache,
    pages: Vec<Page>,
    /// `None` for those without an image, such as spaces.
    glyphs: HashMap<CacheKey, Option<Glyph>>,
}

struct Page {
    texture: TextureHandle,
    packer: Packer,
}

impl Atlas {
    pub fn new() -> Self {
        Self {
            swash: SwashCache::new(),
            pages: Vec::new(),
            glyphs: HashMap::new(),
        }
    }

    /// Forgets everything if there is too much. Earlier results become invalid, so
    /// this may only be called before drawing a new frame.
    pub fn trim(&mut self, renderer: &mut Renderer) {
        if self.pages.len() > MAX_PAGES {
            self.glyphs.clear();
            for page in self.pages.drain(..) {
                renderer.remove_texture(page.texture);
            }
        }
    }

    pub fn glyph(
        &mut self,
        key: CacheKey,
        fonts: &mut FontSystem,
        renderer: &mut Renderer,
    ) -> Option<Glyph> {
        if let Some(glyph) = self.glyphs.get(&key) {
            return *glyph;
        }
        let glyph = self.draw(key, fonts, renderer);
        self.glyphs.insert(key, glyph);
        glyph
    }

    fn draw(
        &mut self,
        key: CacheKey,
        fonts: &mut FontSystem,
        renderer: &mut Renderer,
    ) -> Option<Glyph> {
        let image = self.swash.get_image_uncached(fonts, key)?;
        let size = UVec2::new(image.placement.width, image.placement.height);
        if size.min_element() == 0 {
            return None;
        }
        if size.max_element() + GAP > PAGE_SIZE {
            log::warn!("a letter of {size} pixels is too large to draw");
            return None;
        }
        let colored = image.content == SwashContent::Color;
        let pixels = if colored {
            image.data
        } else {
            let white = |&coverage| [255, 255, 255, coverage];
            image.data.iter().flat_map(white).collect()
        };

        let (texture, position) = self.allocate(size + GAP, renderer);
        let data = texture_data(size, pixels);
        renderer.update_texture(texture, position.into(), &data);
        let uv = |pixel: UVec2| pixel.as_vec2() / PAGE_SIZE as f32;
        Some(Glyph {
            texture,
            uv_min: uv(position),
            uv_max: uv(position + size),
            size: size.as_vec2(),
            offset: IVec2::new(image.placement.left, -image.placement.top),
            colored,
        })
    }

    fn allocate(&mut self, size: UVec2, renderer: &mut Renderer) -> (TextureHandle, UVec2) {
        for page in &mut self.pages {
            if let Some(position) = page.packer.place(size) {
                return (page.texture, position);
            }
        }
        let empty = vec![0; (PAGE_SIZE * PAGE_SIZE * 4) as usize];
        let texture = renderer.add_texture(&texture_data(UVec2::splat(PAGE_SIZE), empty));
        let mut packer = Packer::default();
        let position = packer.place(size).expect("an empty page has space");
        self.pages.push(Page { texture, packer });
        (texture, position)
    }
}

fn texture_data(size: UVec2, pixels: Vec<u8>) -> TextureData {
    TextureData {
        width: size.x,
        height: size.y,
        pixels,
        color_space: ColorSpace::Srgb,
        sampling: Sampling {
            wrap_u: Wrap::ClampToEdge,
            wrap_v: Wrap::ClampToEdge,
            // Letters are always drawn at their full size, on whole pixels.
            pixelated: true,
            mipmaps: false,
        },
    }
}

/// Finds free places on a page by filling it in rows, like a bookshelf.
#[derive(Default)]
struct Packer {
    rows: Vec<Row>,
}

struct Row {
    top: u32,
    height: u32,
    used_width: u32,
}

impl Packer {
    fn place(&mut self, size: UVec2) -> Option<UVec2> {
        let fits = |row: &&mut Row| {
            // Small letters in a high row would waste space.
            let suitable = size.y <= row.height && row.height <= size.y + size.y / 2;
            suitable && row.used_width + size.x <= PAGE_SIZE
        };
        if let Some(row) = self.rows.iter_mut().find(fits) {
            let position = UVec2::new(row.used_width, row.top);
            row.used_width += size.x;
            return Some(position);
        }
        let top = self.rows.last().map_or(0, |row| row.top + row.height);
        if size.x > PAGE_SIZE || top + size.y > PAGE_SIZE {
            return None;
        }
        self.rows.push(Row {
            top,
            height: size.y,
            used_width: size.x,
        });
        Some(UVec2::new(0, top))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_never_overlap() {
        let mut packer = Packer::default();
        let mut used = vec![false; (PAGE_SIZE * PAGE_SIZE) as usize];
        let mut covered = 0;
        for i in 0.. {
            let size = UVec2::new(10 + i * 7 % 23, 12 + i * 5 % 19);
            let Some(position) = packer.place(size) else {
                break;
            };
            covered += size.element_product();
            for y in position.y..position.y + size.y {
                for x in position.x..position.x + size.x {
                    let pixel = &mut used[(y * PAGE_SIZE + x) as usize];
                    assert!(!*pixel, "{x}, {y} is used twice");
                    *pixel = true;
                }
            }
        }
        let share = covered as f32 / used.len() as f32;
        assert!(share > 0.7, "only {share} of the page can be used");
    }
}
