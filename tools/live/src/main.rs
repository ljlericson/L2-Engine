//! Runs a game, and replaces its code whenever that is saved:
//!
//! ```sh
//! cargo run -p live -- sandbox
//! ```
//!
//! What this needs and what it can do is described in
//! [`l2_engine::live`](../l2_engine/live/index.html).
//!
//! The game is built as a library, and so is the engine. This program starts itself a second
//! time to load both. When the source code changes, it builds the game again and compares the
//! [types]: if they are the same, the running game loads the new library in addition to the old
//! one. If not, or if anything other than the game had to be built, it has to start again.

mod builder;
mod session;
mod sources;
// The game reads what this program writes.
#[allow(dead_code)]
#[path = "../../../crates/l2_engine/src/live/status.rs"]
mod status;
mod types;

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    error::Error,
    ffi::OsString,
    fs,
    path::PathBuf,
    process::ExitCode,
    thread,
    time::{Duration, Instant, SystemTime},
};

use builder::{Builder, Outcome};
use session::{End, Libraries, Session};
use sources::Sources;
use status::State;
use types::Definitions;

type Result<T, E = Box<dyn Error>> = std::result::Result<T, E>;

const USAGE: &str = "\
usage: cargo run -p live -- [NAME] [ARGUMENTS FOR THE GAME]

NAME is the package of the game, for example `sandbox`.";

/// Time between looks at the files.
const INTERVAL: Duration = Duration::from_millis(100);

fn main() -> ExitCode {
    let result = match env::var_os(status::CODE) {
        // This is the program that becomes the game.
        Some(code) => play(code),
        None => watch(env::args_os().skip(1).collect()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs the game in the library, and returns whether all went well.
fn play(code: OsString) -> Result<bool> {
    // SAFETY: This is the game that is meant to run.
    let library = unsafe { libloading::Library::new(code) }?;
    // Nothing is ever unloaded.
    let library = Box::leak(Box::new(library));
    // SAFETY: `l2_engine::live!` makes this function with this type.
    let main = unsafe { library.get::<extern "C" fn() -> bool>(b"l2_live_main") }?;
    Ok(main())
}

fn say(text: impl AsRef<str>) {
    println!("[live] {}", text.as_ref());
}

fn watch(mut arguments: Vec<OsString>) -> Result<bool> {
    let name = match arguments.is_empty() {
        true => "sandbox".into(),
        false => arguments.remove(0),
    };
    let name = name.into_string().map_err(|_| USAGE)?;
    if name.starts_with('-') {
        return Err(USAGE.into());
    }
    let builder = Builder::new(name)?;
    let session = Session::new(&builder.target.join("run"), arguments)?;
    let mut watcher = Watcher {
        builder,
        session,
        packages: BTreeSet::new(),
        sources: Sources::default(),
        latest: None,
        running: None,
    };
    say("Building, which takes a few minutes the first time");
    watcher.build()?;
    if watcher.packages.is_empty() {
        return Err("there is nothing to watch".into());
    }
    loop {
        match watcher.session.check()? {
            Some(End::Kept) => watcher.start(true)?,
            Some(End::Closed) => return Ok(true),
            Some(End::Crashed(exit)) => {
                say(format!("The game has crashed ({exit})"));
                match watcher.is_up_to_date() {
                    true => say("It starts again when the code changes"),
                    false => watcher.start(false)?,
                }
            }
            None => {}
        }
        if watcher.has_changed() {
            watcher.build()?;
        }
        thread::sleep(INTERVAL);
    }
}

struct Watcher {
    builder: Builder,
    session: Session,
    /// Where source code is.
    packages: BTreeSet<PathBuf>,
    /// As they were when they were built.
    sources: Sources,
    /// The latest version that could be built.
    latest: Option<Version>,
    /// The version that the game has now.
    running: Option<Version>,
}

#[derive(Clone)]
struct Version {
    libraries: Libraries,
    /// When the library of the game was built.
    built: SystemTime,
    /// The engine and everything else that the game is made of.
    others: BTreeMap<PathBuf, Option<SystemTime>>,
    types: Definitions,
}

impl Watcher {
    /// Whether there is something to build. Waits until nothing is being written anymore.
    fn has_changed(&self) -> bool {
        let look = || Sources::of(&self.packages, &self.builder.root);
        let mut now = look();
        if now == self.sources {
            return false;
        }
        loop {
            thread::sleep(INTERVAL);
            let later = look();
            if later == now {
                return true;
            }
            now = later;
        }
    }

    /// Builds the code, and gives it to the game.
    fn build(&mut self) -> Result<()> {
        if self.session.is_running() {
            self.session.tell(State::Building)?;
        }
        let begin = Instant::now();
        let started = SystemTime::now();
        let outcome = self.builder.build()?;
        self.packages.extend(outcome.packages.iter().cloned());
        let sources = Sources::of(&self.packages, &self.builder.root);
        if sources.changed_since(started) {
            // Nobody knows which version this is, so the loop builds it again.
            self.sources = Sources::default();
            return Ok(());
        }
        self.sources = sources;
        let problem = outcome.errors.join("\n");
        let Some(version) = Version::new(outcome, &mut self.session)? else {
            say("Waiting for a change that solves this");
            if self.session.is_running() {
                self.session.tell(State::Failed(problem))?;
            }
            return Ok(());
        };
        let time = begin.elapsed().as_secs_f32();
        say(format!("Built in {time:.1} s"));
        self.latest = Some(version.clone());

        let Some(running) = self.running.as_ref().filter(|_| self.session.is_running()) else {
            return self.start(false);
        };
        if let Some(reason) = running.needs_restart(&version) {
            say(format!("The game starts again, because {reason}"));
            return self.session.tell(State::Restart);
        }
        if running.built == version.built {
            return self.session.tell(State::Ready);
        }
        self.session.replace_code(&version.libraries)?;
        self.running = Some(version);
        Ok(())
    }

    /// Starts the latest version.
    fn start(&mut self, continues: bool) -> Result<()> {
        if let Some(latest) = &self.latest {
            self.session.start(&latest.libraries, continues)?;
            self.running = Some(latest.clone());
        }
        Ok(())
    }

    /// Whether the game has the latest version.
    fn is_up_to_date(&self) -> bool {
        let built = |version: &Option<Version>| version.as_ref().map(|version| version.built);
        built(&self.running) == built(&self.latest)
    }
}

impl Version {
    /// `None` if there were errors.
    fn new(outcome: Outcome, session: &mut Session) -> Result<Option<Self>> {
        let (Some(code), Some(engine), Some(game)) = (outcome.code, outcome.engine, outcome.game)
        else {
            return Ok(None);
        };
        let Some(types) = types::definitions(&sources::read_code(&game)) else {
            return Ok(None);
        };
        Ok(Some(Self {
            libraries: session.keep(&code, &engine)?,
            built: fs::metadata(code)?.modified()?,
            others: outcome.others,
            types,
        }))
    }

    /// Why a running game cannot use a newer version.
    fn needs_restart(&self, newer: &Self) -> Option<String> {
        if self.others != newer.others {
            return Some("the engine or a library has changed".into());
        }
        let differences = types::differences(&self.types, &newer.types);
        let names = differences.join(", ");
        (!differences.is_empty()).then(|| format!("these have changed: {names}"))
    }
}
