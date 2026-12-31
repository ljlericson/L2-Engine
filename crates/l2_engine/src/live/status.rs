//! What the tool `live` tells a running game. The tool uses this file as well, so that it does
//! not need the whole engine.

use std::path::{Path, PathBuf};

/// The variable with the file that contains the [`Status`].
pub const STATUS: &str = "L2_LIVE";
/// The variable with the library that the game was started with.
pub const CODE: &str = "L2_LIVE_CODE";
/// This variable is set if the game was started again and has kept something.
pub const CONTINUES: &str = "L2_LIVE_CONTINUES";

/// What the tool says about the code. It is written to a file, which always describes
/// everything, so that nothing is missed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The library with the latest code that suits the running game.
    pub code: PathBuf,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    Building,
    /// With what is wrong.
    Failed(String),
    /// There is new code that needs the game to start again.
    Restart,
}

impl Status {
    pub fn to_text(&self) -> String {
        let (state, about) = match &self.state {
            State::Ready => ("ready", ""),
            State::Building => ("building", ""),
            State::Failed(problem) => ("failed", &**problem),
            State::Restart => ("restart", ""),
        };
        format!("{}\n{state}\n{about}", self.code.display())
    }

    pub fn from_text(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, '\n');
        let code = parts.next()?.into();
        let state = match (parts.next()?, parts.next()?) {
            ("ready", _) => State::Ready,
            ("building", _) => State::Building,
            ("failed", problem) => State::Failed(problem.into()),
            ("restart", _) => State::Restart,
            _ => return None,
        };
        Some(Self { code, state })
    }
}

/// Exists if the game has kept what is going on. The path is that of the status.
pub fn kept(status: &Path) -> PathBuf {
    status.with_extension("kept")
}
