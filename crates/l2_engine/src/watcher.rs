//! Notices when files change.

use std::{
    collections::HashMap,
    fs, mem,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError},
    thread,
    time::{Duration, SystemTime},
};

/// Time between looks at the files.
const INTERVAL: Duration = Duration::from_millis(150);

/// Looks at files again and again on its own thread. Unlike the notifications of
/// the operating system, this works the same everywhere, and a few hundred files
/// take well below a millisecond.
#[derive(Default)]
pub(crate) struct FileWatcher {
    files: Arc<Mutex<Files>>,
    running: bool,
}

#[derive(Default)]
struct Files {
    paused: bool,
    watched: HashMap<PathBuf, Watched>,
    changed: Vec<PathBuf>,
}

struct Watched {
    /// The version that the game has seen.
    known: Stamp,
    latest: Stamp,
}

/// Tells versions of a file apart. `None` if there is no file.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

fn lock(files: &Mutex<Files>) -> MutexGuard<'_, Files> {
    files.lock().unwrap_or_else(PoisonError::into_inner)
}

impl FileWatcher {
    /// While paused, changes are not noticed until later.
    pub fn set_paused(&mut self, paused: bool) {
        lock(&self.files).paused = paused;
        if paused || self.running {
            return;
        }
        let files = Arc::downgrade(&self.files);
        let watch = move || {
            // Ends along with the game.
            while let Some(files) = files.upgrade() {
                poll(&files);
                drop(files);
                thread::sleep(INTERVAL);
            }
        };
        match thread::Builder::new()
            .name("file watcher".into())
            .spawn(watch)
        {
            Ok(_) => self.running = true,
            Err(error) => log::warn!("changes to files will go unnoticed: {error}"),
        }
    }

    /// Call this before reading the file, so that no change is missed.
    pub fn watch(&self, path: &Path) {
        let mut files = lock(&self.files);
        if !files.watched.contains_key(path) {
            let stamp = stamp(path);
            let watched = Watched {
                known: stamp,
                latest: stamp,
            };
            files.watched.insert(path.to_owned(), watched);
        }
    }

    /// Call this after changing a watched file, so that it is not reported.
    pub fn ignore_change(&self, path: &Path) {
        let mut files = lock(&self.files);
        if let Some(file) = files.watched.get_mut(path) {
            file.known = stamp(path);
            file.latest = file.known;
        }
    }

    /// Returns the files that were changed since the last call. Never waits.
    pub fn take_changed(&self) -> Vec<PathBuf> {
        match self.files.try_lock() {
            Ok(mut files) => mem::take(&mut files.changed),
            Err(TryLockError::Poisoned(files)) => mem::take(&mut files.into_inner().changed),
            // There is always the next frame.
            Err(TryLockError::WouldBlock) => Vec::new(),
        }
    }
}

fn poll(files: &Mutex<Files>) {
    let paths: Vec<_> = {
        let files = lock(files);
        if files.paused {
            return;
        }
        files.watched.keys().cloned().collect()
    };
    // The disk may be slow, so the game must not wait for this.
    let stamps: Vec<_> = paths.iter().map(|path| stamp(path)).collect();

    let mut files = lock(files);
    let Files {
        watched, changed, ..
    } = &mut *files;
    for (path, stamp) in paths.into_iter().zip(stamps) {
        let Some(file) = watched.get_mut(&path) else {
            continue;
        };
        // A file that is still being written is different every time. Some programs
        // delete it first, so wait for a missing one to come back.
        let finished = stamp == file.latest;
        file.latest = stamp;
        if stamp.is_some() && stamp != file.known && finished {
            file.known = stamp;
            changed.push(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestDirectory;

    #[test]
    fn changes_are_reported_once_they_are_complete() {
        let directory = TestDirectory::new("watcher");
        let path = directory.write("file", "one");
        let missing = directory.path().join("missing");
        // Never started, so that this decides when to look.
        let watcher = FileWatcher::default();
        watcher.watch(&path);
        watcher.watch(&missing);
        let look = || {
            poll(&watcher.files);
            watcher.take_changed()
        };
        assert!(look().is_empty());

        directory.write("file", "one, two");
        assert!(look().is_empty());
        directory.write("file", "one, two, three");
        assert!(look().is_empty());
        assert_eq!(look(), [path.clone()]);
        assert!(look().is_empty());

        directory.write("file", "by the game");
        watcher.ignore_change(&path);
        assert!(look().is_empty() && look().is_empty());

        fs::remove_file(&path).unwrap();
        assert!(look().is_empty() && look().is_empty());
        directory.write("file", "back");
        directory.write("missing", "found");
        assert!(look().is_empty());
        let mut changed = look();
        changed.sort();
        assert_eq!(changed, [path, missing]);
    }

    #[test]
    fn changes_made_during_a_pause_are_noticed_afterwards() {
        let directory = TestDirectory::new("watcher_pause");
        let path = directory.write("file", "one");
        let watcher = FileWatcher::default();
        watcher.watch(&path);
        lock(&watcher.files).paused = true;
        directory.write("file", "one, two");
        poll(&watcher.files);
        poll(&watcher.files);
        assert!(watcher.take_changed().is_empty());

        lock(&watcher.files).paused = false;
        poll(&watcher.files);
        poll(&watcher.files);
        assert_eq!(watcher.take_changed(), [path]);
    }
}
