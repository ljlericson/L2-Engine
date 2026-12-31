//! Collects the licenses of libraries. Nearly all of them ask for that.

use std::{collections::BTreeMap, fmt::Write, fs};

use crate::metadata::Package;

/// Returns the text for the file, and the names of the packages that do not contain their
/// license.
pub fn collect(packages: &[&Package]) -> (String, Vec<String>) {
    let mut text = String::from(
        "This program contains the following libraries. The texts of their licenses follow after \
         the list.\n\n",
    );
    // Many of them are the same.
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut unclear = Vec::new();
    for package in packages {
        let name = format!("{} {}", package.name, package.version);
        if package.is_own() {
            // Only what it contains from others, such as fonts.
            for license in license_texts(package) {
                texts
                    .entry(license)
                    .or_default()
                    .push("Included files".into());
            }
            continue;
        }
        let license = package.license.as_deref().unwrap_or("see below");
        let _ = write!(text, "{name}: {license}");
        if let Some(repository) = &package.repository {
            let _ = write!(text, ", {repository}");
        }
        text.push('\n');
        let found = license_texts(package);
        if found.is_empty() {
            unclear.push(package.name.clone());
            if !package.authors.is_empty() {
                let _ = writeln!(text, "    by {}", package.authors.join(", "));
            }
        }
        for license in found {
            texts.entry(license).or_default().push(name.clone());
        }
    }
    for (license, names) in texts {
        let line = "-".repeat(80);
        let _ = write!(
            text,
            "\n{line}\n{}\n{line}\n\n{license}\n",
            names.join(", ")
        );
    }
    (text, unclear)
}

fn license_texts(package: &Package) -> Vec<String> {
    const NAMES: [&str; 5] = ["LICEN", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE"];
    let mut paths = Vec::new();
    // Those of fonts are often in another directory.
    let mut directories = vec![(package.directory().to_owned(), 0)];
    while let Some((directory, depth)) = directories.pop() {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_uppercase();
            let is_license = NAMES.iter().any(|known| name.starts_with(known))
                || name.starts_with("OFL")
                || name.ends_with("LICENSE.TXT");
            if path.is_dir() {
                if depth < 3 {
                    directories.push((path, depth + 1));
                }
            } else if is_license {
                paths.push(path);
            }
        }
    }
    paths.sort();
    let texts = paths
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok());
    let texts = texts.map(|text| text.replace("\r\n", "\n").trim().to_owned());
    texts.filter(|text| !text.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_without_a_license_text_are_reported() {
        let package = Package {
            source: Some("registry".into()),
            name: "math".into(),
            version: "1.2.3".into(),
            license: Some("MIT".into()),
            authors: vec!["Someone".into()],
            ..Default::default()
        };
        // Its directory is the current one, in which there is only this package.
        let (text, unclear) = collect(&[&package]);
        assert!(text.contains("math 1.2.3: MIT\n    by Someone\n"), "{text}");
        assert_eq!(unclear, ["math"]);
    }
}
