//! Keeps what players have chosen, such as the volume or their
//! [controls](crate::controls), in a file until the next time.
//!
//! The settings are any type that [serde] can read and write. Put `#[serde(default)]` on
//! structs, so that files from an older version of the game, without the newest settings,
//! can still be read.

use std::{fs, io, path::Path};

use l2_assets::{LoadError, LoadErrorKind};
use serde::{Serialize, de::DeserializeOwned};

use crate::{library::read_file, scene::SaveError};

/// Reads settings from a [RON](https://github.com/ron-rs/ron) file. Returns `None` if there
/// is no such file, which is so when a game runs for the first time.
///
/// If the file cannot be understood, it is also copied to one that ends in `.old`, since
/// the game will most likely replace it soon.
pub fn load<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<Option<T>, LoadError> {
    let path = path.as_ref();
    match read_file(path, |data| ron::de::from_bytes(&data)) {
        Ok(settings) => Ok(Some(settings)),
        Err(error) => match &error.kind {
            LoadErrorKind::Io(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            LoadErrorKind::Io(_) => Err(error),
            _ => {
                if let Err(error) = fs::copy(path, with_suffix(path, ".old")) {
                    log::warn!("could not keep {}: {error}", path.display());
                }
                Err(error)
            }
        },
    }
}

/// Writes settings to a file. Missing directories are created.
pub fn save<T: Serialize>(path: impl AsRef<Path>, settings: &T) -> Result<(), SaveError> {
    let path = path.as_ref();
    let text = ron::ser::to_string_pretty(settings, Default::default());
    let result = text.map_err(io::Error::other);
    let result = result.and_then(|text| write_file(path, &(text + "\n")));
    result.map_err(|error| SaveError {
        path: path.to_owned(),
        error,
    })
}

fn with_suffix(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Replaces a file, or creates it together with its directory.
pub(crate) fn write_file(path: &Path, text: &str) -> io::Result<()> {
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory)?;
    }
    // Write another file first, so that a crash cannot leave half of one.
    let temporary = with_suffix(path, ".new");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;
    use crate::test_util::TestDirectory;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Settings {
        volume: f32,
        name: Option<String>,
    }

    #[test]
    fn settings_are_the_same_the_next_time() {
        let directory = TestDirectory::new("settings_saved");
        let path = directory.path().join("some/where/settings.ron");
        assert_eq!(load::<Settings>(&path).unwrap(), None);
        for volume in [0.5, 0.25] {
            let settings = Settings {
                volume,
                name: Some("a \"name\"".into()),
            };
            save(&path, &settings).unwrap();
            assert_eq!(load(&path).unwrap(), Some(settings));
        }
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn older_newer_and_broken_files_are_no_disaster() {
        let directory = TestDirectory::new("settings_versions");
        let path = directory.write("settings.ron", "(volume: 0.5, unknown: [1, 2])");
        let expected = Settings {
            volume: 0.5,
            name: None,
        };
        assert_eq!(load(&path).unwrap(), Some(expected));

        directory.write("settings.ron", "(volume: loud)");
        let error = load::<Settings>(&path).unwrap_err().to_string();
        assert!(error.contains("settings.ron"), "{error}");
        let kept = fs::read_to_string(directory.path().join("settings.ron.old"));
        assert_eq!(kept.unwrap(), "(volume: loud)");
    }
}
