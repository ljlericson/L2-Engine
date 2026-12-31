//! Lets Cargo build the code, and understands what it says.

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::SystemTime,
};

use serde::Deserialize;

use crate::Result;

pub struct Builder {
    /// The package of the game.
    pub name: String,
    /// The directory of the workspace.
    pub root: PathBuf,
    /// Where Cargo puts everything. Not the usual place, because the flags are different, and
    /// everything would be built again each time.
    pub target: PathBuf,
}

/// What came out of a build.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    /// The library of the game, or `None` if there were errors.
    pub code: Option<PathBuf>,
    /// The library with the engine.
    pub engine: Option<PathBuf>,
    /// Everything else that is part of the game, and when it was built. A running game cannot
    /// replace any of it.
    pub others: BTreeMap<PathBuf, Option<SystemTime>>,
    /// The directory of the game's package, if Cargo got that far.
    pub game: Option<PathBuf>,
    /// The directories of packages that are not from elsewhere.
    pub packages: BTreeSet<PathBuf>,
    pub errors: Vec<String>,
}

#[derive(Deserialize)]
struct Message {
    reason: String,
    package_id: Option<String>,
    manifest_path: Option<PathBuf>,
    target: Option<Target>,
    #[serde(default)]
    filenames: Vec<PathBuf>,
    message: Option<Diagnostic>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct Diagnostic {
    message: String,
    level: String,
    #[serde(default)]
    spans: Vec<Span>,
    rendered: Option<String>,
}

#[derive(Deserialize)]
struct Span {
    file_name: String,
    line_start: usize,
    is_primary: bool,
}

pub fn cargo() -> Command {
    Command::new(env::var_os("CARGO").unwrap_or("cargo".into()))
}

/// Returns what a command prints.
pub fn ask(command: &mut Command) -> Result<String> {
    let output = command.stderr(Stdio::inherit()).output()?;
    if !output.status.success() {
        return Err(format!("{} failed", command.get_program().display()).into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

impl Builder {
    pub fn new(name: String) -> Result<Self> {
        let manifest = ask(cargo().args(["locate-project", "--workspace"]))?;
        #[derive(Deserialize)]
        struct Project {
            root: PathBuf,
        }
        let project: Project = serde_json::from_str(&manifest)?;
        let root = project.root.parent().unwrap_or(Path::new("")).to_owned();
        let target = env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
        let target = target.unwrap_or_else(|| root.join("target")).join("live");
        Ok(Self { name, root, target })
    }

    /// Builds the game as a library, and shows errors and warnings in the terminal.
    pub fn build(&self) -> Result<Outcome> {
        // The game and the engine have to share the standard library as well.
        let flags = env::var("RUSTFLAGS").unwrap_or_default() + " -C prefer-dynamic";
        let mut child = cargo()
            .args(["rustc", "--package", &self.name])
            .args(["--lib", "--crate-type", "dylib", "--features", "live"])
            .args(["--message-format", "json-diagnostic-rendered-ansi"])
            .arg("--target-dir")
            .arg(&self.target)
            .env("RUSTFLAGS", flags.trim())
            // Enough to know the lines of a crash, and much quicker to build.
            .env("CARGO_PROFILE_DEV_DEBUG", "line-tables-only")
            // Only for the game itself. The engine does the hard work, and stays fast.
            .args(["--", "-C", "opt-level=0"])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut outcome = Outcome::default();
        if let Some(output) = child.stdout.take() {
            for line in BufReader::new(output).lines() {
                let line = line?;
                match serde_json::from_str(&line) {
                    Ok(message) => outcome.read(message, &self.name),
                    // From a build script or a macro.
                    Err(_) => println!("{line}"),
                }
            }
        }
        if !child.wait()?.success() {
            outcome.code = None;
            if outcome.errors.is_empty() {
                let problem = "Cargo could not build the game. The terminal says why.";
                outcome.errors.push(problem.into());
            }
        }
        Ok(outcome)
    }
}

impl Outcome {
    fn read(&mut self, message: Message, game: &str) {
        let is_own = message
            .package_id
            .is_some_and(|id| id.starts_with("path+file:"));
        let directory = message.manifest_path.as_deref().and_then(Path::parent);
        let target = message.target;
        let library_name = game.replace('-', "_");
        let is_game = is_own && target.as_ref().is_some_and(|t| t.name == library_name);
        if is_own && let Some(directory) = directory {
            self.packages.insert(directory.to_owned());
            if is_game {
                self.game = Some(directory.to_owned());
            }
        }
        if let Some(diagnostic) = message.message {
            if let Some(text) = &diagnostic.rendered {
                eprint!("{text}");
            }
            // The last one only counts the others.
            if diagnostic.level.starts_with("error") && !diagnostic.spans.is_empty() {
                self.errors.push(diagnostic.short());
            }
            return;
        }
        let Some(target) = target else {
            return;
        };
        if message.reason != "compiler-artifact" {
            return;
        }
        let library = message.filenames.iter().find(|path| is_library(path));
        let is_dylib = target.kind.iter().any(|kind| kind == "dylib");
        if is_game && library.is_some() {
            self.code = library.cloned();
            return;
        }
        if is_own && is_dylib && library.is_some() {
            self.engine = library.cloned();
        }
        for file in message.filenames {
            let modified = fs::metadata(&file).and_then(|file| file.modified());
            self.others.insert(file, modified.ok());
        }
    }
}

impl Diagnostic {
    /// For the screen of the game.
    fn short(&self) -> String {
        let place = self.spans.iter().find(|span| span.is_primary);
        let place = place.map(|span| format!("{}:{}: ", span.file_name, span.line_start));
        format!("{}{}", place.unwrap_or_default(), self.message)
    }
}

/// Whether it can be loaded while a program runs.
fn is_library(path: &Path) -> bool {
    path.extension() == Some(env::consts::DLL_EXTENSION.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(messages: &[&str]) -> Outcome {
        let mut outcome = Outcome::default();
        for message in messages {
            outcome.read(serde_json::from_str(message).unwrap(), "my-game");
        }
        outcome
    }

    fn artifact(package: &str, name: &str, kind: &str, file: &str) -> String {
        let extension = env::consts::DLL_EXTENSION;
        format!(
            r#"{{"reason":"compiler-artifact","package_id":"{package}/{name}#0.1.0",
            "manifest_path":"/work/{name}/Cargo.toml",
            "target":{{"name":"{name}","kind":["{kind}"]}},
            "filenames":["/out/{file}.{extension}"]}}"#
        )
    }

    #[test]
    fn the_game_the_engine_and_the_rest_are_told_apart() {
        let own = "path+file:///work";
        let other = artifact("registry+https://x", "serde", "lib", "libserde");
        let engine = artifact(own, "l2_live", "dylib", "libl2_live");
        let game = artifact(own, "my_game", "dylib", "libmy_game");
        let outcome = read(&[&other, &engine, &game]);
        let path = |name| {
            let path = Path::new("/out").join(name);
            path.with_extension(env::consts::DLL_EXTENSION)
        };
        assert_eq!(outcome.code, Some(path("libmy_game")));
        assert_eq!(outcome.engine, Some(path("libl2_live")));
        assert!(
            outcome
                .others
                .keys()
                .eq(&[path("libl2_live"), path("libserde")])
        );
        assert_eq!(outcome.game, Some("/work/my_game".into()));
        assert_eq!(outcome.packages.len(), 2);
    }

    #[test]
    fn errors_say_where_they_are() {
        let error = r#"{"reason":"compiler-message","package_id":"path+file:///work/g#0.1.0",
            "manifest_path":"/work/g/Cargo.toml","message":{"message":"mismatched types",
            "level":"error","rendered":null,"spans":[
            {"file_name":"g/src/a.rs","line_start":3,"is_primary":false},
            {"file_name":"g/src/b.rs","line_start":7,"is_primary":true}]}}"#;
        let count = error.replace("mismatched types", "aborting").replace(
            r#"{"file_name":"g/src/a.rs","line_start":3,"is_primary":false},
            {"file_name":"g/src/b.rs","line_start":7,"is_primary":true}"#,
            "",
        );
        let warning = error.replace(r#""error""#, r#""warning""#);
        let outcome = read(&[&warning, error, &count]);
        assert_eq!(outcome.errors, ["g/src/b.rs:7: mismatched types"]);
        assert_eq!(outcome.packages.len(), 1);
    }
}
