//! Helpers for tests.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// A new directory that is deleted in the end.
pub struct TestDirectory(PathBuf);

impl TestDirectory {
    /// The name must be different in every test.
    pub fn new(name: &str) -> Self {
        let name = format!("l2_engine_{name}_{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
