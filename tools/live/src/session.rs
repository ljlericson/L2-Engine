//! The running game.

use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    time::SystemTime,
};

use crate::{
    Result,
    builder::ask,
    status::{self, State, Status},
};

/// Everything that one start of this tool needs on the disk. The game uses copies of the
/// libraries, because Cargo writes to the originals.
pub struct Session {
    directory: PathBuf,
    /// Locked as long as this exists.
    _lock: File,
    /// The arguments for the game.
    arguments: Vec<OsString>,
    /// Where the standard library is.
    rust: PathBuf,
    game: Option<Child>,
    code: PathBuf,
    /// The latest copy of the engine, and when the original was built.
    engine: Option<(SystemTime, PathBuf)>,
    /// The number of versions.
    count: u32,
}

/// The files of one version of the game. Each version has its own, because the system would not
/// load the same file twice.
#[derive(Clone)]
pub struct Libraries {
    code: PathBuf,
    engine: PathBuf,
}

/// How the game has ended.
pub enum End {
    /// To start again with new code.
    Kept,
    /// Someone has closed it.
    Closed,
    Crashed(ExitStatus),
}

impl Session {
    /// `parent` is a directory for such sessions.
    pub fn new(parent: &Path, arguments: Vec<OsString>) -> Result<Self> {
        remove_abandoned(parent);
        let directory = parent.join(std::process::id().to_string());
        fs::create_dir_all(&directory)?;
        let lock = File::create(directory.join("lock"))?;
        lock.try_lock()?;
        let rustc = env::var_os("RUSTC").unwrap_or("rustc".into());
        let rust = ask(Command::new(rustc).args(["--print", "target-libdir"]))?;
        Ok(Self {
            directory,
            _lock: lock,
            arguments,
            rust: rust.into(),
            game: None,
            code: PathBuf::new(),
            engine: None,
            count: 0,
        })
    }

    pub fn is_running(&self) -> bool {
        self.game.is_some()
    }

    /// Copies the libraries of a new version.
    pub fn keep(&mut self, code: &Path, engine: &Path) -> Result<Libraries> {
        /// Functions of older versions can still be in use, but their files are only needed to
        /// tell where a crash was.
        const KEPT: u32 = 5;
        if let Some(old) = self.count.checked_sub(KEPT) {
            let _ = fs::remove_dir_all(self.directory.join(format!("code_{old}")));
        }
        self.count += 1;
        let code = self.copy(code, format!("code_{}", self.count))?;
        // This one is large, and seldom changes.
        let built = fs::metadata(engine)?.modified()?;
        let known = self.engine.as_ref().filter(|(time, _)| *time == built);
        let engine = match known {
            Some((_, copy)) => copy.clone(),
            None => {
                let copy = self.copy(engine, format!("engine_{}", self.count))?;
                self.engine = Some((built, copy.clone()));
                copy
            }
        };
        Ok(Libraries { code, engine })
    }

    /// The game finds the engine by its name, so each version has a directory of its own.
    fn copy(&self, file: &Path, directory: String) -> Result<PathBuf> {
        let directory = self.directory.join(directory);
        fs::create_dir(&directory)?;
        let copy = directory.join(file.file_name().ok_or("a library has no name")?);
        fs::copy(file, &copy)?;
        Ok(copy)
    }

    /// Starts the game.
    pub fn start(&mut self, libraries: &Libraries, continues: bool) -> Result<()> {
        self.code.clone_from(&libraries.code);
        let status = self.status();
        let _ = fs::remove_file(status::kept(&status));
        self.tell(State::Ready)?;

        let variable = match env::consts::OS {
            "windows" => "PATH",
            "macos" => "DYLD_FALLBACK_LIBRARY_PATH",
            _ => "LD_LIBRARY_PATH",
        };
        let others = env::var_os(variable).unwrap_or_default();
        let engine = libraries.engine.parent().unwrap_or(&self.directory);
        let paths = [engine.to_owned(), self.rust.clone()];
        let paths = paths.into_iter().chain(env::split_paths(&others));
        let mut command = Command::new(env::current_exe()?);
        command
            .args(&self.arguments)
            .env(variable, env::join_paths(paths)?)
            .env(status::STATUS, status)
            .env(status::CODE, &self.code)
            .env_remove(status::CONTINUES);
        if continues {
            command.env(status::CONTINUES, "1");
        }
        self.game = Some(command.spawn()?);
        Ok(())
    }

    /// Gives new code to the running game.
    pub fn replace_code(&mut self, libraries: &Libraries) -> Result<()> {
        self.code.clone_from(&libraries.code);
        self.tell(State::Ready)
    }

    fn status(&self) -> PathBuf {
        self.directory.join("status")
    }

    pub fn tell(&self, state: State) -> Result<()> {
        let status = Status {
            code: self.code.clone(),
            state,
        };
        // The game never sees a part of it.
        let new = self.directory.join("status.new");
        fs::write(&new, status.to_text())?;
        fs::rename(new, self.status())?;
        Ok(())
    }

    /// Whether the game has ended since the last call.
    pub fn check(&mut self) -> Result<Option<End>> {
        let Some(game) = &mut self.game else {
            return Ok(None);
        };
        let Some(exit) = game.try_wait()? else {
            return Ok(None);
        };
        self.game = None;
        Ok(Some(match exit.success() {
            true if status::kept(&self.status()).exists() => End::Kept,
            true => End::Closed,
            false => End::Crashed(exit),
        }))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

/// Removes what sessions have left behind that were ended by force.
fn remove_abandoned(parent: &Path) {
    for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
        let lock = File::open(entry.path().join("lock"));
        if lock.is_ok_and(|lock| lock.try_lock().is_ok()) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_version_has_its_own_files_until_it_is_old() {
        let parent = env::temp_dir().join(format!("l2_session_{}", std::process::id()));
        let (code, engine) = (parent.join("game.so"), parent.join("engine.so"));
        let abandoned = parent.join("run/1");
        fs::create_dir_all(&abandoned).unwrap();
        fs::write(abandoned.join("lock"), "").unwrap();
        fs::write(&engine, "engine").unwrap();

        let mut session = Session::new(&parent.join("run"), Vec::new()).unwrap();
        assert!(!abandoned.exists());
        let mut versions = Vec::new();
        for i in 0..8 {
            fs::write(&code, i.to_string()).unwrap();
            versions.push(session.keep(&code, &engine).unwrap());
        }
        assert!(versions.iter().all(|v| v.engine == versions[0].engine));
        let read = |i: usize| fs::read_to_string(&versions[i].code).ok();
        assert_eq!(read(0), None);
        assert_eq!(read(6), Some("6".into()));
        assert_eq!(read(7), Some("7".into()));

        // Another session does not remove what is in use.
        let directory = session.directory.clone();
        remove_abandoned(&parent.join("run"));
        assert!(directory.exists());
        drop(session);
        assert!(!directory.exists());
        fs::remove_dir_all(parent).unwrap();
    }
}
