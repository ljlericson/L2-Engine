//! Puts a game into a directory, and an archive of it, that others can use without the source
//! code:
//!
//! ```sh
//! cargo run -p package -- sandbox
//! ```
//!
//! The result is in `dist`. It contains the program, built for release, the `assets` of the
//! game, and the licenses of all libraries in it, which have to be passed on.
//!
//! The program has to find its files with
//! [`GameFiles`](../l2_engine/files/struct.GameFiles.html). It works on the operating system
//! that it was built on; to support another one, run this there.

mod licenses;
mod metadata;

use std::{
    env,
    error::Error,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use metadata::Metadata;

type Result<T, E = Box<dyn Error>> = std::result::Result<T, E>;

const USAGE: &str = "\
usage: cargo run -p package -- [NAME] [--no-archive]

NAME is the package of the game, for example `sandbox`.";

fn main() -> ExitCode {
    let mut name = None;
    let mut archive = true;
    for argument in env::args().skip(1) {
        match &*argument {
            "--no-archive" => archive = false,
            _ if !argument.starts_with('-') && name.is_none() => name = Some(argument),
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::FAILURE;
            }
        }
    }
    match package(name.as_deref().unwrap_or("sandbox"), archive) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn package(name: &str, archive: bool) -> Result<()> {
    let metadata = Metadata::read()?;
    let game = metadata.workspace_package(name)?;
    let source = game.directory();
    let assets = source.join("assets");
    if !assets.is_dir() {
        return Err(format!("{} does not exist", assets.display()).into());
    }

    println!("Building {name}, which takes a few minutes the first time");
    let program = build(&metadata, name)?;

    let (os, architecture) = (env::consts::OS, env::consts::ARCH);
    let title = format!("{name}-{}-{os}-{architecture}", game.version);
    let dist = metadata.workspace_root.join("dist");
    let target = dist.join(&title);
    // Files that no longer exist must not stay there.
    if target.exists() {
        fs::remove_dir_all(&target)?;
    }
    fs::create_dir_all(&target)?;
    let file_name = program.file_name().ok_or("the program has no name")?;
    fs::copy(&program, target.join(file_name))?;
    let mut size = copy_directory(&assets, &target.join("assets"))?;
    size += fs::metadata(&program)?.len();
    let (licenses, unclear) = licenses::collect(&metadata.dependencies(game));
    fs::write(target.join("LICENSES.txt"), licenses)?;

    println!("{} ({:.1} MB)", target.display(), size as f64 / 1e6);
    if archive {
        let file = pack(&dist, &title)?;
        let size = fs::metadata(&file)?.len();
        println!("{} ({:.1} MB)", file.display(), size as f64 / 1e6);
    }
    if !unclear.is_empty() {
        println!(
            "These libraries come without the text of their license. LICENSES.txt says which one \
             it is: {}",
            unclear.join(", ")
        );
    }
    if let Some((major, minor)) = newest_glibc(&fs::read(&program)?) {
        println!("It needs glibc {major}.{minor} or newer. To support older systems, build there");
    }
    Ok(())
}

/// Builds the game and returns the path of the program.
fn build(metadata: &Metadata, name: &str) -> Result<PathBuf> {
    // Otherwise, the program would contain the names of directories on this computer, and with
    // them that of whoever uses it.
    let mut flags = env::var("RUSTFLAGS").unwrap_or_default();
    let home = env::home_dir().map(|home| (home, "~"));
    let root = Some((metadata.workspace_root.clone(), "game"));
    // The last one that fits is used.
    for (directory, name) in home.into_iter().chain(root) {
        let directory = directory.display().to_string();
        if directory.contains(char::is_whitespace) {
            println!("The program will contain the path {directory}, because of the space in it");
            continue;
        }
        flags += &format!(" --remap-path-prefix={directory}={name}");
    }
    let output = cargo()
        .args([
            "build",
            "--release",
            "--message-format",
            "json-render-diagnostics",
        ])
        .args(["--package", name])
        // The flags are different, and everything would be built again each time.
        .arg("--target-dir")
        .arg(metadata.target_directory.join("package"))
        .env("RUSTFLAGS", flags.trim())
        .env("L2_PACKAGED", "1")
        // Keeps the names of functions, without which nobody could understand crash reports.
        .env("CARGO_PROFILE_RELEASE_STRIP", "debuginfo")
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err("the build failed".into());
    }
    let program = metadata::built_program(&String::from_utf8(output.stdout)?, name);
    program.ok_or_else(|| format!("`{name}` is not a program").into())
}

fn cargo() -> Command {
    Command::new(env::var_os("CARGO").unwrap_or("cargo".into()))
}

/// Returns the number of bytes.
fn copy_directory(from: &Path, to: &Path) -> io::Result<u64> {
    fs::create_dir_all(to)?;
    let mut size = 0;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        // Such as `.DS_Store`.
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let target = to.join(name);
        size += match fs::metadata(entry.path())?.is_dir() {
            true => copy_directory(&entry.path(), &target)?,
            false => fs::copy(entry.path(), target)?,
        };
    }
    Ok(size)
}

/// Every system has this program, even Windows.
fn pack(directory: &Path, name: &str) -> Result<PathBuf> {
    let (extension, options) = match cfg!(windows) {
        true => ("zip", "-acf"),
        // Keeps the permission to run the program.
        false => ("tar.gz", "-czf"),
    };
    let file = directory.join(format!("{name}.{extension}"));
    let mut tar = Command::new("tar");
    tar.current_dir(directory).arg(options).arg(&file);
    if cfg!(target_os = "linux") {
        // Nobody needs to know who made it.
        tar.args(["--owner=0", "--group=0", "--numeric-owner"]);
    }
    let status = tar.arg(name).status();
    match status {
        Ok(status) if status.success() => Ok(file),
        Ok(_) => Err("could not make the archive".into()),
        Err(error) => Err(format!("could not run tar: {error}").into()),
    }
}

/// The newest version of the C library that a Linux program mentions.
fn newest_glibc(program: &[u8]) -> Option<(u32, u32)> {
    const MARK: &[u8] = b"GLIBC_";
    let places = program
        .windows(MARK.len())
        .enumerate()
        .filter(|(_, window)| *window == MARK)
        .map(|(i, _)| i + MARK.len());
    let versions = places.filter_map(|start| {
        let rest = &program[start..];
        let is_version = |byte: &&u8| byte.is_ascii_digit() || **byte == b'.';
        let version = rest.iter().take_while(is_version).copied().collect();
        let version = String::from_utf8(version).ok()?;
        let mut numbers = version.split('.').map(str::parse);
        Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
    });
    versions.max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_glibc_is_found() {
        let program = b"..GLIBC_2.9\0..GLIBC_PRIVATE\0GLIBC_2.34\0GLIBC_2.2.5\0";
        assert_eq!(newest_glibc(program), Some((2, 34)));
        assert_eq!(newest_glibc(b"nothing"), None);
    }

    #[test]
    fn directories_are_copied_without_hidden_files() {
        let directory = env::temp_dir().join(format!("l2_package_{}", std::process::id()));
        let from = directory.join("from");
        fs::create_dir_all(from.join("sounds")).unwrap();
        for (name, text) in [("a.txt", "abc"), ("sounds/b.txt", "de"), (".hidden", "f")] {
            fs::write(from.join(name), text).unwrap();
        }
        let to = directory.join("to");
        assert_eq!(copy_directory(&from, &to).unwrap(), 5);
        assert_eq!(fs::read_to_string(to.join("sounds/b.txt")).unwrap(), "de");
        assert!(!to.join(".hidden").exists());
        fs::remove_dir_all(directory).unwrap();
    }
}
