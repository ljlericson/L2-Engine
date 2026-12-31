//! Loads files on other threads, so that a game can show something meanwhile.

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use l2_assets::{LoadError, ModelData, load_model, load_texture};
use l2_audio::Sound;
use l2_render::{ColorSpace, MeshVersions, Sampling, TextureData};

use crate::{
    library::{absolute, read_file},
    physics::Geometry,
};

/// Files that are being loaded, from
/// [`Engine::preload`](crate::Engine::preload).
///
/// Keep this until what needs the files was loaded. Afterwards, drop it to free the memory
/// that is no longer needed. If it is dropped earlier, the remaining files are not loaded.
pub struct Preload(Arc<Progress>);

struct Progress {
    /// In bytes, which says more than the number of files.
    total: u64,
    done: AtomicU64,
    finished: AtomicBool,
    canceled: AtomicBool,
}

impl Preload {
    /// How much is done, from 0 to 1. It changes at most once per frame.
    pub fn progress(&self) -> f32 {
        if self.is_finished() {
            return 1.0;
        }
        self.0.done.load(Relaxed) as f32 / self.0.total.max(1) as f32
    }

    /// Whether everything was loaded that can be. If a file is missing or broken, whoever
    /// loads it afterwards gets the error.
    pub fn is_finished(&self) -> bool {
        self.0.finished.load(Relaxed)
    }
}

impl Drop for Preload {
    fn drop(&mut self) {
        self.0.canceled.store(true, Relaxed);
    }
}

/// What was read from a file, and does not need anything but the GPU anymore.
pub(crate) enum Loaded {
    /// Also as a shape for the physics.
    Model(Box<ModelFile>, Geometry),
    Image(TextureData),
    Sound(Sound),
}

pub(crate) struct ModelFile {
    pub data: ModelData,
    /// One for each mesh of `data`.
    pub versions: Vec<MeshVersions>,
    /// Other files that belong to the model.
    pub files: Vec<PathBuf>,
}

impl ModelFile {
    pub fn read(path: &Path) -> Result<Self, LoadError> {
        let data = load_model(path)?;
        // Most of the time is spent here.
        let versions = in_parallel(&data.meshes, MeshVersions::new);
        let files = data.files.iter().map(|file| absolute(file)).collect();
        Ok(Self {
            data,
            versions,
            files,
        })
    }
}

/// Calls `f` with every item, on several threads if there are several items.
fn in_parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let size = items.len().div_ceil(threads.min(8)).max(1);
    thread::scope(|scope| {
        let mut chunks = items.chunks(size);
        let first = chunks.next().unwrap_or_default();
        let others: Vec<_> = chunks
            .map(|chunk| scope.spawn(|| chunk.iter().map(&f).collect::<Vec<_>>()))
            .collect();
        let mut results: Vec<_> = first.iter().map(&f).collect();
        for other in others {
            match other.join() {
                Ok(more) => results.extend(more),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        results
    })
}

/// All files that are being loaded, or were loaded early.
#[derive(Default)]
pub(crate) struct Loading {
    batches: Vec<Batch>,
    /// What nobody has asked for yet.
    images: HashMap<PathBuf, TextureData>,
    geometries: HashMap<PathBuf, (Geometry, Vec<PathBuf>)>,
}

struct Batch {
    progress: Arc<Progress>,
    results: Receiver<(PathBuf, u64, Option<Loaded>)>,
    /// Those that were not received yet.
    remaining: usize,
}

impl Loading {
    pub fn start(&mut self, files: BTreeSet<PathBuf>) -> Preload {
        let size = |path: &PathBuf| fs::metadata(path).map_or(0, |data| data.len());
        let mut files: Vec<_> = files.into_iter().map(|path| (size(&path), path)).collect();
        // The largest first, so that no thread is left alone with one in the end.
        files.sort_by(|a, b| b.cmp(a));

        let progress = Arc::new(Progress {
            total: files.iter().map(|(size, _)| size).sum(),
            done: AtomicU64::new(0),
            finished: AtomicBool::new(files.is_empty()),
            canceled: AtomicBool::new(false),
        });
        let (sender, results) = mpsc::channel();
        let remaining = files.len();
        // Leave something for the game, which goes on meanwhile.
        let threads = thread::available_parallelism().map_or(1, usize::from);
        let threads = (threads / 2).clamp(1, 6).min(remaining);
        let queue = Arc::new(Mutex::new(VecDeque::from(files)));
        for _ in 0..threads {
            let (queue, progress, sender) = (queue.clone(), progress.clone(), sender.clone());
            let work = move || work(&queue, &progress, &sender);
            let thread = thread::Builder::new().name("loading".into());
            if let Err(error) = thread.spawn(work) {
                // The others do its work, or the real loading does.
                log::warn!("could not start a thread: {error}");
            }
        }
        self.batches.push(Batch {
            progress: progress.clone(),
            results,
            remaining,
        });
        Preload(progress)
    }

    /// Passes files that were loaded to `finish`, until the time is over.
    pub fn receive(&mut self, time: Duration, mut finish: impl FnMut(&mut Self, PathBuf, Loaded)) {
        let start = Instant::now();
        let mut batches = std::mem::take(&mut self.batches);
        for batch in &mut batches {
            while batch.remaining > 0 && start.elapsed() < time {
                match batch.results.try_recv() {
                    Ok((path, size, loaded)) => {
                        batch.remaining -= 1;
                        if let Some(loaded) = loaded {
                            finish(self, path, loaded);
                        }
                        batch.progress.done.fetch_add(size, Relaxed);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    // All threads are gone.
                    Err(mpsc::TryRecvError::Disconnected) => batch.remaining = 0,
                }
            }
            if batch.remaining == 0 {
                batch.progress.finished.store(true, Relaxed);
            }
        }
        batches.retain(|batch| !batch.progress.canceled.load(Relaxed));
        self.batches = batches;
        if self.batches.is_empty() {
            self.images = HashMap::new();
            self.geometries = HashMap::new();
        }
    }

    pub fn add_image(&mut self, path: PathBuf, image: TextureData) {
        self.images.insert(path, image);
    }

    pub fn add_geometry(&mut self, path: PathBuf, geometry: Geometry, files: Vec<PathBuf>) {
        self.geometries.insert(path, (geometry, files));
    }

    pub fn has_image(&self, path: &Path) -> bool {
        self.images.contains_key(path)
    }

    pub fn take_image(&mut self, path: &Path) -> Option<TextureData> {
        self.images.remove(path)
    }

    pub fn take_geometry(&mut self, path: &Path) -> Option<(Geometry, Vec<PathBuf>)> {
        self.geometries.remove(path)
    }

    /// The file has changed.
    pub fn forget(&mut self, file: &Path) {
        self.images.remove(file);
        self.geometries
            .retain(|path, (_, files)| path != file && files.iter().all(|other| other != file));
    }
}

fn work(
    queue: &Mutex<VecDeque<(u64, PathBuf)>>,
    progress: &Progress,
    sender: &Sender<(PathBuf, u64, Option<Loaded>)>,
) {
    while !progress.canceled.load(Relaxed) {
        let next = queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        let Some((size, path)) = next else {
            return;
        };
        let loaded = kind(&path).and_then(|kind| match kind {
            Kind::Model => ModelFile::read(&path).ok().map(|model| {
                let geometry = Geometry::from_model(&model.data);
                Loaded::Model(model.into(), geometry)
            }),
            Kind::Image => load_texture(&path, ColorSpace::Srgb, Sampling::default())
                .ok()
                .map(Loaded::Image),
            Kind::Sound => read_file(&path, Sound::decode).ok().map(Loaded::Sound),
        });
        if sender.send((path, size, loaded)).is_err() {
            return;
        }
    }
}

enum Kind {
    Model,
    Image,
    Sound,
}

fn kind(path: &Path) -> Option<Kind> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    Some(match &*extension {
        "glb" | "gltf" => Kind::Model,
        "png" | "jpg" | "jpeg" => Kind::Image,
        "wav" | "ogg" | "flac" | "mp3" => Kind::Sound,
        _ => return None,
    })
}

/// Adds a file, those in a directory, or those that a scene mentions.
pub(crate) fn find_files(path: &Path, assets: &Path, files: &mut BTreeSet<PathBuf>) {
    if path.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            let path = entry.path();
            // Scenes only when asked for, because there may be many levels.
            if path.is_dir() || kind(&path).is_some() {
                find_files(&path, assets, files);
            }
        }
    } else if kind(path).is_some() {
        files.insert(absolute(path));
    } else if path.extension().is_some_and(|extension| extension == "ron")
        && let Ok(text) = fs::read_to_string(path)
    {
        // The components of a game can mention files too, so this does not try to
        // understand the scene.
        let directory = path.parent().unwrap_or(Path::new(""));
        for quoted in text.split('"') {
            let mentioned = resolve(quoted, directory, assets);
            if kind(&mentioned).is_some() && mentioned.is_file() {
                files.insert(absolute(&mentioned));
            }
        }
    }
}

/// How paths in scenes begin if they start at the assets, not at the scene.
const ASSETS: &str = "assets:";

/// The file that is meant by a path in a scene in `directory`.
pub(crate) fn resolve(path: &str, directory: &Path, assets: &Path) -> PathBuf {
    match path.strip_prefix(ASSETS) {
        Some(path) => assets.join(path),
        None => directory.join(path),
    }
}

/// Whether a path in a scene stays in the directory where it starts.
pub(crate) fn is_inside(path: &str) -> bool {
    let path = Path::new(path.strip_prefix(ASSETS).unwrap_or(path));
    let mut parts = path.components();
    parts.all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// How to write a path in a scene. All of them must be absolute.
pub(crate) fn describe(file: &Path, directory: &Path, assets: &Path) -> String {
    // A saved game can be far away from the assets, and still work after either was moved.
    if !directory.starts_with(assets)
        && let Ok(inside) = file.strip_prefix(assets)
    {
        return format!("{ASSETS}{}", join(inside.components()));
    }
    let same = directory.components().zip(file.components());
    let same = same.take_while(|(a, b)| a == b).count();
    if same == 0 {
        // On Windows, they can be on different drives.
        return file.to_string_lossy().into_owned();
    }
    let up = directory.components().skip(same);
    let up = up.map(|_| std::path::Component::ParentDir);
    join(up.chain(file.components().skip(same)))
}

fn join<'a>(parts: impl Iterator<Item = std::path::Component<'a>>) -> String {
    let parts = parts.map(|part| part.as_os_str().to_string_lossy());
    parts.collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_start_at_the_scene_or_the_assets() {
        let assets = Path::new("/game/assets");
        for (directory, file, expected) in [
            (
                "/game/assets/levels",
                "/game/assets/levels/rock.glb",
                "rock.glb",
            ),
            (
                "/game/assets/levels",
                "/game/assets/levels/a/b.wav",
                "a/b.wav",
            ),
            (
                "/game/assets/levels",
                "/game/assets/sounds/b.wav",
                "../sounds/b.wav",
            ),
            (
                "/game/assets/levels",
                "/other/b.wav",
                "../../../other/b.wav",
            ),
            (
                "/home/saves",
                "/game/assets/sounds/b.wav",
                "assets:sounds/b.wav",
            ),
            ("/home/saves", "/home/b.wav", "../b.wav"),
        ] {
            let directory = Path::new(directory);
            let path = describe(Path::new(file), directory, assets);
            assert_eq!(path, expected);
            let resolved = resolve(&path, directory, assets);
            assert!(resolved.ends_with(Path::new(file).file_name().unwrap()));
        }
    }

    #[test]
    fn everything_is_done_exactly_once_and_in_order() {
        for count in [0, 1, 7, 100] {
            let items: Vec<_> = (0..count).collect();
            let doubled: Vec<_> = items.iter().map(|i| i * 2).collect();
            assert_eq!(in_parallel(&items, |i| i * 2), doubled);
        }
    }
}
