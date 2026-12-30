use std::path::{Path, PathBuf};

/// A file could not be loaded.
#[derive(Debug, thiserror::Error)]
#[error("could not load {}: {kind}", path.display())]
pub struct LoadError {
    pub path: PathBuf,
    pub kind: LoadErrorKind,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadErrorKind {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Image(#[from] image::ImageError),
    #[error("{0}")]
    Gltf(#[from] gltf::Error),
    /// The file can be parsed, but its contents make no sense.
    #[error("{0}")]
    Invalid(String),
}

impl LoadErrorKind {
    pub(crate) fn at(self, path: &Path) -> LoadError {
        LoadError {
            path: path.to_owned(),
            kind: self,
        }
    }
}
