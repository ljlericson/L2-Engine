//! Where a game finds its assets, and where it keeps what players make.

use std::{
    env, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

/// The places of a game's files. Set them in the
/// [`WindowConfig`](crate::WindowConfig), and find them in
/// [`Engine::files`](crate::Engine::files).
///
/// ```no_run
/// use l2_engine::{WindowConfig, game_files};
///
/// let config = WindowConfig {
///     files: game_files!("my-game"),
///     ..Default::default()
/// };
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameFiles {
    assets: PathBuf,
    user: PathBuf,
    installed: bool,
}

impl Default for GameFiles {
    /// `assets` and `saves` in the current directory.
    fn default() -> Self {
        Self {
            assets: "assets".into(),
            user: "saves".into(),
            installed: false,
        }
    }
}

impl GameFiles {
    /// Finds out whether the game was given to a player, or is being developed.
    ///
    /// If there is a directory called `assets` next to the program, that one is used, and
    /// what players make goes where the operating system wants it, in a directory with the
    /// given name. The same is true for the other usual places: `../Resources/assets` in an
    /// app bundle of macOS, and `../share/<name>/assets` on Linux.
    ///
    /// Otherwise, everything is in `source`, the directory of the game's `Cargo.toml`: its
    /// assets in `assets`, and the rest in `saves`.
    pub fn find(name: &str, source: impl AsRef<Path>) -> Self {
        // Someone may start the game through a link to it.
        let program = env::current_exe().and_then(|path| path.canonicalize());
        let program = program.ok();
        let directory = program.as_deref().and_then(Path::parent);
        Self::find_from(name, source.as_ref(), directory, |name| {
            env::var_os(name).map(Into::into)
        })
    }

    fn find_from(
        name: &str,
        source: &Path,
        program: Option<&Path>,
        variable: impl Fn(&str) -> Option<PathBuf>,
    ) -> Self {
        let places = program.into_iter().flat_map(|directory| {
            let above = directory.parent().unwrap_or(directory);
            [
                directory.join("assets"),
                above.join("Resources/assets"),
                above.join("share").join(name).join("assets"),
            ]
        });
        match places.into_iter().find(|place| place.is_dir()) {
            Some(assets) => Self {
                user: match user_directory(variable) {
                    Some(directory) => directory.join(name),
                    // Better than losing everything.
                    None => assets.with_file_name("saves"),
                },
                assets,
                installed: true,
            },
            None => Self {
                assets: source.join("assets"),
                user: source.join("saves"),
                installed: false,
            },
        }
    }

    /// As if the game was installed there.
    #[cfg(test)]
    pub(crate) fn find_from_directory(directory: impl Into<PathBuf>) -> Self {
        let directory = directory.into();
        Self {
            assets: directory.join("assets"),
            user: directory.join("user"),
            installed: true,
        }
    }

    /// The path of a file that belongs to the game.
    pub fn asset(&self, path: impl AsRef<Path>) -> PathBuf {
        self.assets.join(path)
    }

    /// The path of a file that belongs to the player, such as settings or a saved game. Its
    /// directory may not exist yet; everything in the engine that writes files creates it.
    pub fn user(&self, path: impl AsRef<Path>) -> PathBuf {
        self.user.join(path)
    }

    /// Whether the game runs outside of its source code.
    pub fn is_installed(&self) -> bool {
        self.installed
    }
}

/// Shows a file or directory in the program that the system uses for it.
pub fn show(path: impl AsRef<Path>) -> io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(program)
        .arg(path.as_ref())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Unless someone waits for it, the system remembers it until the game ends.
    thread::spawn(move || child.wait());
    Ok(())
}

/// Finds the [`GameFiles`](crate::files::GameFiles) of the game that uses this, by its name.
/// See [`GameFiles::find`](crate::files::GameFiles::find).
///
/// The program remembers where its source code is, except if it was made with
/// `cargo run -p package`, because that is nobody else's business.
#[macro_export]
macro_rules! game_files {
    ($name:expr) => {
        $crate::files::GameFiles::find(
            $name,
            const {
                match option_env!("L2_PACKAGED") {
                    Some(_) => "",
                    None => env!("CARGO_MANIFEST_DIR"),
                }
            },
        )
    };
}

/// Where programs keep their data.
fn user_directory(variable: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    // The specification says to ignore relative paths.
    let absolute = |name| variable(name).filter(|path| path.is_absolute());
    if cfg!(windows) {
        absolute("APPDATA")
    } else if cfg!(target_os = "macos") {
        Some(absolute("HOME")?.join("Library/Application Support"))
    } else {
        absolute("XDG_DATA_HOME").or_else(|| Some(absolute("HOME")?.join(".local/share")))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_util::TestDirectory;

    #[test]
    fn games_find_their_files_wherever_they_are() {
        let directory = TestDirectory::new("files");
        let source = directory.path().join("source");
        let home = directory.path().join("home");
        let variable = |name: &str| (name != "XDG_DATA_HOME").then(|| home.clone());
        let find =
            |program: &Path| GameFiles::find_from("rocket", &source, Some(program), variable);

        let build = directory.path().join("target/debug");
        fs::create_dir_all(&build).unwrap();
        let files = find(&build);
        assert_eq!(files.asset("rock.glb"), source.join("assets/rock.glb"));
        assert_eq!(
            files.user("settings.ron"),
            source.join("saves/settings.ron")
        );
        assert!(!files.is_installed());

        for assets in ["game/assets", "Resources/assets", "share/rocket/assets"] {
            let assets = directory.path().join(assets);
            fs::create_dir_all(&assets).unwrap();
            let files = find(&directory.path().join("game"));
            assert_eq!(files.asset("rock.glb"), assets.join("rock.glb"));
            assert!(files.is_installed());
            let user = files.user("settings.ron");
            assert!(user.starts_with(&home), "{user:?}");
            assert!(user.ends_with("rocket/settings.ron"), "{user:?}");
            fs::remove_dir_all(assets).unwrap();
        }
    }
}
