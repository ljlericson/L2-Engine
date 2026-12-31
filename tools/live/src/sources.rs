//! Notices when source code changes.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// The files that a program is built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sources(BTreeMap<PathBuf, (SystemTime, u64)>);

impl Sources {
    /// Looks at the sources of packages, and the files of the workspace that Cargo reads.
    pub fn of(packages: &BTreeSet<PathBuf>, root: &Path) -> Self {
        let mut sources = Self::default();
        for package in packages {
            sources.add(&package.join("src"));
            sources.add(&package.join("Cargo.toml"));
            sources.add(&package.join("build.rs"));
        }
        sources.add(&root.join("Cargo.toml"));
        sources.add(&root.join("Cargo.lock"));
        sources
    }

    /// Files can disappear at any moment, for example because an editor replaces them.
    fn add(&mut self, path: &Path) {
        let Ok(metadata) = fs::metadata(path) else {
            return;
        };
        if metadata.is_dir() {
            for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // Editors put their own files there.
                if !name.starts_with('.') && !name.ends_with('~') {
                    self.add(&entry.path());
                }
            }
        } else if let Ok(modified) = metadata.modified() {
            self.0.insert(path.to_owned(), (modified, metadata.len()));
        }
    }

    /// Whether something was written at that time or later.
    pub fn changed_since(&self, time: SystemTime) -> bool {
        // File systems do not have the exact time.
        let time = time - Duration::from_millis(10);
        self.0.values().any(|(modified, _)| *modified >= time)
    }
}

/// Reads the Rust code of a package.
pub fn read_code(package: &Path) -> BTreeMap<PathBuf, String> {
    let mut sources = Sources::default();
    sources.add(&package.join("src"));
    let files = sources.0.into_keys();
    let files = files.filter(|path| path.extension() == Some("rs".as_ref()));
    let read = |path: PathBuf| {
        let text = fs::read_to_string(&path).ok()?;
        let path = path.strip_prefix(package).ok()?.to_owned();
        Some((path, text))
    };
    files.filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_to_sources_are_noticed() {
        let root = std::env::temp_dir().join(format!("l2_live_{}", std::process::id()));
        let package = root.join("game");
        fs::create_dir_all(package.join("src/menu")).unwrap();
        fs::create_dir_all(package.join("assets")).unwrap();
        for file in ["Cargo.toml", "src/lib.rs", "src/menu/a.rs"] {
            fs::write(package.join(file), "a").unwrap();
        }
        let packages = [package.clone()].into();
        let look = || Sources::of(&packages, &root);
        let before = look();
        assert_eq!(before.0.len(), 3);
        assert!(before.changed_since(SystemTime::UNIX_EPOCH));
        assert!(!before.changed_since(SystemTime::now() + Duration::from_secs(5)));

        for ignored in ["assets/level.ron", "src/.lib.rs.swp", "src/lib.rs~"] {
            fs::write(package.join(ignored), "b").unwrap();
        }
        assert_eq!(look(), before);
        fs::write(package.join("src/menu/a.rs"), "ab").unwrap();
        assert_ne!(look(), before);
        fs::write(package.join("src/shader.wgsl"), "c").unwrap();
        assert_eq!(look().0.len(), 4);

        let code = read_code(&package);
        assert_eq!(code.len(), 2);
        assert_eq!(code[Path::new("src/menu/a.rs")], "ab");
        fs::remove_dir_all(root).unwrap();
    }
}
