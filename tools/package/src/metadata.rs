//! What Cargo knows about the workspace.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{Result, cargo};

#[derive(Deserialize)]
pub struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
    pub workspace_root: PathBuf,
    pub target_directory: PathBuf,
}

#[derive(Clone, Default, Deserialize)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    /// `None` if it belongs to the workspace.
    pub source: Option<String>,
    pub license: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    pub repository: Option<String>,
    pub manifest_path: PathBuf,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    pkg: String,
    dep_kinds: Vec<Kind>,
}

#[derive(Deserialize)]
struct Kind {
    /// `None` for the usual ones, which end up in the program.
    kind: Option<String>,
}

impl Package {
    /// Whether it belongs to the workspace.
    pub fn is_own(&self) -> bool {
        self.source.is_none()
    }

    pub fn directory(&self) -> &Path {
        self.manifest_path.parent().unwrap_or(Path::new(""))
    }
}

impl Metadata {
    pub fn read() -> Result<Self> {
        let output = cargo().args(["-vV"]).output()?;
        let version = String::from_utf8(output.stdout)?;
        let mut lines = version.lines();
        let host = lines.find_map(|line| line.strip_prefix("host: "));
        let host = host.ok_or("cargo does not say what it builds for")?;
        let output = cargo()
            .args(["metadata", "--format-version", "1"])
            .args(["--filter-platform", host])
            .stderr(std::process::Stdio::inherit())
            .output()?;
        if !output.status.success() {
            return Err("cargo could not describe the workspace".into());
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    pub fn workspace_package(&self, name: &str) -> Result<&Package> {
        let mut own = self.packages.iter().filter(|p| p.is_own());
        let found = own.find(|package| package.name == name);
        found.ok_or_else(|| format!("the workspace has no package `{name}`").into())
    }

    /// All libraries that become part of a program, sorted by name. That includes the
    /// program itself and other packages of the workspace.
    pub fn dependencies(&self, program: &Package) -> Vec<&Package> {
        let nodes = self.resolve.nodes.iter();
        let nodes: BTreeMap<_, _> = nodes.map(|node| (&*node.id, node)).collect();
        let mut found = BTreeSet::new();
        let mut next = vec![&*program.id];
        while let Some(id) = next.pop() {
            if !found.insert(id) {
                continue;
            }
            let dependencies = nodes.get(id).into_iter().flat_map(|node| &node.deps);
            // Others only help to build or test it.
            let used = dependencies.filter(|d| d.dep_kinds.iter().any(|kind| kind.kind.is_none()));
            next.extend(used.map(|dependency| &*dependency.pkg));
        }
        let packages = self.packages.iter();
        let mut packages: Vec<_> = packages
            .filter(|package| found.contains(&*package.id))
            .collect();
        packages.sort_by_key(|package| (&package.name, &package.version));
        packages
    }
}

/// Finds the program in the messages of `cargo build`.
pub fn built_program(messages: &str, name: &str) -> Option<PathBuf> {
    #[derive(Deserialize)]
    struct Message {
        executable: Option<PathBuf>,
        target: Option<Target>,
    }
    #[derive(Deserialize)]
    struct Target {
        name: String,
    }
    let messages = messages.lines();
    let messages = messages.filter_map(|line| serde_json::from_str::<Message>(line).ok());
    let programs = messages.filter_map(|message| Some((message.target?.name, message.executable?)));
    let programs: Vec<_> = programs.collect();
    let same_name = programs.iter().find(|(target, _)| target == name);
    same_name.or(programs.first()).map(|(_, path)| path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_ends_up_in_the_program_counts() {
        let package = |name: &str, source: &str| {
            format!(
                r#"{{"id": "{name}", "name": "{name}", "version": "1.0.0", "source": {source},
                "license": "MIT", "repository": null, "manifest_path": "/{name}/Cargo.toml"}}"#
            )
        };
        let text = format!(
            r#"{{"packages": [{}, {}, {}, {}, {}], "workspace_root": "/", "target_directory": "/t",
            "resolve": {{"nodes": [
                {{"id": "game", "deps": [
                    {{"pkg": "engine", "dep_kinds": [{{"kind": null}}]}},
                    {{"pkg": "builder", "dep_kinds": [{{"kind": "build"}}, {{"kind": "dev"}}]}}
                ]}},
                {{"id": "engine", "deps": [{{"pkg": "math", "dep_kinds": [{{"kind": null}}]}}]}},
                {{"id": "math", "deps": []}}
            ]}}}}"#,
            package("game", "null"),
            package("engine", "null"),
            package("math", "\"registry\""),
            package("builder", "\"registry\""),
            package("unused", "\"registry\""),
        );
        let metadata: Metadata = serde_json::from_str(&text).unwrap();
        let game = metadata.workspace_package("game").unwrap();
        assert_eq!(game.directory(), Path::new("/game"));
        let names: Vec<_> = metadata
            .dependencies(game)
            .iter()
            .map(|p| &p.name)
            .collect();
        assert_eq!(names, ["engine", "game", "math"]);
        assert!(metadata.workspace_package("math").is_err());
    }

    #[test]
    fn the_program_is_found_among_the_messages() {
        let messages = r#"{"reason": "compiler-artifact", "target": {"name": "l2_ui"}, "executable": null}
{"reason": "compiler-artifact", "target": {"name": "other"}, "executable": "/t/other"}
{"reason": "compiler-artifact", "target": {"name": "game"}, "executable": "/t/game"}
{"reason": "build-finished", "success": true}"#;
        assert_eq!(built_program(messages, "game"), Some("/t/game".into()));
        assert_eq!(built_program(messages, "renamed"), Some("/t/other".into()));
        assert_eq!(built_program("", "game"), None);
    }
}
