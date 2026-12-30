use std::path::Path;

use l2_render::{ColorSpace, Sampling, TextureData};

use crate::{LoadError, LoadErrorKind};

/// Loads a PNG or JPEG file. Use [`ColorSpace::Srgb`] for images that show
/// colors.
pub fn load_texture(
    path: impl AsRef<Path>,
    color_space: ColorSpace,
    sampling: Sampling,
) -> Result<TextureData, LoadError> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|e| LoadErrorKind::from(e).at(path))?;
    // This goes by the contents, so a wrong file extension does no harm.
    let image = image::load_from_memory(&bytes)
        .map_err(|e| LoadErrorKind::from(e).at(path))?
        .into_rgba8();
    Ok(TextureData {
        width: image.width(),
        height: image.height(),
        pixels: image.into_raw(),
        color_space,
        sampling,
    })
}
