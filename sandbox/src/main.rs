//! Starts the sandbox. Everything else is in the library, so that its code can be replaced
//! while it runs.

// Without this, Windows would also open a terminal.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    sandbox::main()
}
