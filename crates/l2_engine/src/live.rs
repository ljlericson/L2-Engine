//! Replaces the code of a game while it runs.
//!
//! ```sh
//! cargo run -p live -- sandbox
//! ```
//!
//! This starts the game, and builds it again whenever its source code is saved:
//!
//! - Usually, the new code takes over in the middle of the game. Everything stays the way it
//!   is, because the new code works with the same memory.
//! - If types have changed, or the engine itself, the memory does not suit the new code. The
//!   game [keeps](crate::Game::keep) what is going on in a file, starts again, and
//!   [continues](crate::Engine::continues).
//! - If the new code has errors, the game goes on with the old one, and has them in
//!   [`Engine::reload_errors`](crate::Engine::reload_errors).
//!
//! # What a game needs
//!
//! The game has to be a library, and its program only calls that. In `Cargo.toml`, it needs a
//! feature called `live`:
//!
//! ```toml
//! [features]
//! live = ["dep:l2_live"]
//!
//! [dependencies]
//! l2_engine.workspace = true
//! l2_live = { workspace = true, optional = true }
//! ```
//!
//! In `src/lib.rs`, [`live!`](macro@crate::live) names the [`Game`] and the function
//! that calls [`run`](crate::run):
//!
//! ```ignore
//! l2_engine::live!(Rocket, main);
//!
//! pub fn main() -> ExitCode { .. }
//! ```
//!
//! And in `src/main.rs`:
//!
//! ```ignore
//! fn main() -> std::process::ExitCode {
//!     rocket::main()
//! }
//! ```
//!
//! Without the feature, none of this is part of the game.
//!
//! # What to know
//!
//! - Code that runs only once, such as [`Game::new`], does not run again.
//!   Register components in [`Game::register`].
//! - What was made by the old code still calls the old code: functions and closures that are
//!   stored somewhere, `dyn` objects, and threads.
//! - Every version of the code has its own `static` variables, which start from the beginning.

use std::{
    any::TypeId,
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use l2_render::Scene;
use l2_ui::Ui;

use crate::{BoxError, Engine, Game};

// The tool writes what the engine reads.
#[allow(dead_code)]
mod status;

use status::{CODE, STATUS, Status, kept};
pub(crate) use status::{CONTINUES, State};

/// The name of the function that [`live!`](macro@crate::live) makes.
const SYMBOL: &[u8] = b"l2_live_code";

/// Allows to replace the code of a game while it runs. See [`live`](mod@crate::live).
///
/// It takes the [`Game`](crate::Game), and the function that calls [`run`](crate::run).
#[macro_export]
macro_rules! live {
    ($game:ty, $main:path) => {
        #[cfg(feature = "live")]
        const _: () = {
            // Everything of the engine comes from there.
            extern crate l2_live as _;

            #[unsafe(no_mangle)]
            pub fn l2_live_code() -> $crate::live::Code {
                $crate::live::Code::of::<$game>()
            }

            #[unsafe(no_mangle)]
            pub extern "C" fn l2_live_main() -> bool {
                // The message is already there. Whoever has loaded this cannot handle a panic.
                let run = || ::std::process::Termination::report($main());
                let code = ::std::panic::catch_unwind(run);
                code.is_ok_and(|code| code == ::std::process::ExitCode::SUCCESS)
            }
        };
    };
}

/// A [`Game`] of a type that the engine does not know.
pub(crate) trait AnyGame {
    fn fixed_update(&mut self, engine: &mut Engine);
    fn update(&mut self, engine: &mut Engine);
    fn ui(&mut self, engine: &mut Engine, ui: &mut Ui);
    fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui);
    fn render(&self, engine: &Engine, scene: &mut Scene);
    fn keep(&mut self, engine: &mut Engine) -> Result<(), BoxError>;
    fn game_type(&self) -> TypeId;
}

impl<G: Game> AnyGame for G {
    fn fixed_update(&mut self, engine: &mut Engine) {
        Game::fixed_update(self, engine);
    }

    fn update(&mut self, engine: &mut Engine) {
        Game::update(self, engine);
    }

    fn ui(&mut self, engine: &mut Engine, ui: &mut Ui) {
        Game::ui(self, engine, ui);
    }

    fn debug_ui(&mut self, engine: &mut Engine, ui: &mut egui::Ui) {
        Game::debug_ui(self, engine, ui);
    }

    fn render(&self, engine: &Engine, scene: &mut Scene) {
        Game::render(self, engine, scene);
    }

    fn keep(&mut self, engine: &mut Engine) -> Result<(), BoxError> {
        Game::keep(self, engine)
    }

    fn game_type(&self) -> TypeId {
        TypeId::of::<G>()
    }
}

/// One version of the code of a game.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct Code {
    register: fn(&mut Engine),
    start: fn(&mut Engine) -> Result<Box<dyn AnyGame>, BoxError>,
    adopt: unsafe fn(Box<dyn AnyGame>) -> Box<dyn AnyGame>,
    game: TypeId,
}

impl Code {
    pub fn of<G: Game>() -> Self {
        Self {
            register: G::register,
            start: |engine| Ok(Box::new(G::new(engine)?)),
            adopt: adopt::<G>,
            game: TypeId::of::<G>(),
        }
    }

    pub(crate) fn start(&self, engine: &mut Engine) -> Result<Box<dyn AnyGame>, BoxError> {
        (self.register)(engine);
        (self.start)(engine)
    }

    /// Lets this code continue with a game that was made by another version. Gives the game
    /// back if it is of another type.
    ///
    /// # Safety
    ///
    /// All types that both versions know have to be the same in memory.
    pub(crate) unsafe fn take_over(
        &self,
        game: Box<dyn AnyGame>,
        engine: &mut Engine,
    ) -> Result<Box<dyn AnyGame>, Box<dyn AnyGame>> {
        if game.game_type() != self.game {
            return Err(game);
        }
        // SAFETY: It is of this type, which is the same in memory.
        let game = unsafe { (self.adopt)(game) };
        engine.scenes.register_again();
        (self.register)(engine);
        Ok(game)
    }
}

/// Changes which code is called for a game.
///
/// # Safety
///
/// It has to be a `G`, though it can be from another version of the code.
unsafe fn adopt<G: Game>(game: Box<dyn AnyGame>) -> Box<dyn AnyGame> {
    let game = Box::into_raw(game).cast::<G>();
    // SAFETY: This is where it came from, and the caller knows the type.
    unsafe { Box::from_raw(game) }
}

/// The connection to the tool that builds the code.
pub(crate) struct Live {
    file: PathBuf,
    /// What the file contained.
    seen: String,
    status: Status,
    /// The library that is in use, or could not be.
    code: PathBuf,
    next_look: Instant,
    /// When to ask the game again whether it can start again.
    next_question: Instant,
}

/// What the game has to do.
pub(crate) enum Change {
    /// The state is different.
    State(State),
    /// There is new code to load.
    Code(PathBuf),
    /// The game should end, so that it can start again.
    Restart,
}

impl Live {
    /// `None` if the game was started in the usual way.
    pub fn connect() -> Option<Self> {
        if !cfg!(debug_assertions) {
            return None;
        }
        let code = PathBuf::from(env::var_os(CODE)?);
        Some(Self::new(env::var_os(STATUS)?.into(), code))
    }

    fn new(file: PathBuf, code: PathBuf) -> Self {
        let now = Instant::now();
        Self {
            file,
            seen: String::new(),
            status: Status {
                code: code.clone(),
                state: State::Ready,
            },
            code,
            next_look: now,
            next_question: now,
        }
    }

    pub fn is_building(&self) -> bool {
        self.status.state == State::Building
    }

    /// Finds out what is new. This is meant to be called in every frame.
    pub fn look(&mut self, now: Instant) -> Option<Change> {
        const INTERVAL: Duration = Duration::from_millis(50);
        const PATIENCE: Duration = Duration::from_millis(500);
        if self.status.code != self.code {
            self.code.clone_from(&self.status.code);
            return Some(Change::Code(self.code.clone()));
        }
        if self.status.state == State::Restart && now >= self.next_question {
            self.next_question = now + PATIENCE;
            return Some(Change::Restart);
        }
        if now < self.next_look {
            return None;
        }
        self.next_look = now + INTERVAL;
        let text = fs::read_to_string(&self.file).ok()?;
        if text == self.seen {
            return None;
        }
        let status = Status::from_text(&text)?;
        self.seen = text;
        let old = std::mem::replace(&mut self.status, status);
        let state = &self.status.state;
        (old.state != *state).then(|| Change::State(state.clone()))
    }

    /// Tells the tool that the game ends in order to start again.
    pub fn leave(&self) {
        if let Err(error) = fs::write(kept(&self.file), "") {
            log::error!("could not write {}: {error}", self.file.display());
        }
    }
}

/// Loads code. It is never unloaded again, because what it has made can still be in use.
pub(crate) fn load(path: &Path) -> Result<Code, BoxError> {
    // SAFETY: The tool has just built this from the game's own source code, for this very
    // build of the engine. Whatever runs when it is loaded is part of the game as well.
    let library = unsafe { libloading::Library::new(path) }?;
    let library = Box::leak(Box::new(library));
    // SAFETY: `live!` makes this function with this type.
    let code = unsafe { library.get::<fn() -> Code>(SYMBOL) }?;
    Ok(code())
}

#[cfg(test)]
mod tests;
