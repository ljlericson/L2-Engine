//! The engine as a dynamic library, for [live reloading](l2_engine::live).
//!
//! Every version of a game's code uses this one copy of the engine, so that they agree on what
//! an [`Engine`](l2_engine::Engine) is. Games only depend on it with their feature `live`.

pub use l2_engine;
