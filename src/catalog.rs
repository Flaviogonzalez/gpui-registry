use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

use crate::source::Source;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub description: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub crates: BTreeMap<String, Dependency>,
    pub init: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub version: String,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(rename = "default-features", default = "enabled")]
    pub default_features: bool,
    /// The platform that uses it, as in Cargo: `cfg(windows)`.
    pub target: Option<String>,
}

fn enabled() -> bool {
    true
}

/// A name that is safe to print and to pass to other programs.
fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// A path to a module inside a folder of `src`. It cannot reach outside, nor the files Cargo
/// treats as crate roots: `main.rs`, `lib.rs` and the ones in `bin`.
fn is_module_path(file: &str) -> bool {
    let Some((folder, _)) = file.split_once('/') else {
        return false;
    };
    let reserved = ["bin", "main", "lib"];
    let is_module = |part: &str| {
        !part.is_empty()
            && !part.starts_with(|c: char| c.is_ascii_digit())
            && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    !reserved
        .iter()
        .any(|name| folder.eq_ignore_ascii_case(name))
        && file
            .strip_suffix(".rs")
            .is_some_and(|path| path.split('/').all(is_module))
}

impl Dependency {
    /// A catalog can only ask `cargo add` for a crate from the registry, not pass it other options.
    fn validate(&self, name: &str) -> Result<()> {
        if !is_name(name) || name.contains('.') {
            bail!("invalid name");
        }
        let version = |c: char| c.is_ascii_alphanumeric() || " .,*<>=~^+-".contains(c);
        if self.version.is_empty() || !self.version.chars().all(version) {
            bail!("invalid version {:?}", self.version);
        }
        let feature = |c: char| c.is_ascii_alphanumeric() || "-_+./?:".contains(c);
        for name in &self.features {
            if name.is_empty() || !name.chars().all(feature) {
                bail!("invalid feature {name:?}");
            }
        }
        if let Some(target) = &self.target
            && (target.is_empty() || target.contains(char::is_control))
        {
            bail!("invalid target {target:?}");
        }
        Ok(())
    }

    pub fn arguments(&self, name: &str) -> Vec<String> {
        let mut arguments = vec![format!("{name}@{}", self.version)];
        if !self.default_features {
            arguments.push("--no-default-features".into());
        }
        if !self.features.is_empty() {
            arguments.push(format!("--features={}", self.features.join(",")));
        }
        if let Some(target) = &self.target {
            arguments.push(format!("--target={target}"));
        }
        arguments
    }
}

/// The contents of a `catalog.toml`, with each item under its `kind/name`.
pub struct Catalog {
    source: Source,
    items: BTreeMap<String, Item>,
}

impl Catalog {
    pub fn load(source: Source) -> Result<Self> {
        let index = source.read("catalog.toml")?;
        let items: BTreeMap<String, Item> =
            toml::from_str(&index).context("invalid catalog.toml")?;
        for (id, item) in &items {
            // With more slashes it would read as `owner/repo/item`.
            if id.matches('/').count() > 1 || !id.split('/').all(is_name) {
                bail!("invalid item name {id:?}; expected `kind/name`");
            }
            if item.description.contains(char::is_control) {
                bail!("{id}: control characters in the description");
            }
            for file in &item.files {
                if !is_module_path(file) {
                    bail!("{id}: path not allowed: {file:?}");
                }
            }
            for (name, dependency) in &item.crates {
                dependency
                    .validate(name)
                    .with_context(|| format!("{id}: crate {name:?}"))?;
            }
        }
        Ok(Self { source, items })
    }

    pub fn items(&self) -> impl Iterator<Item = (&str, &Item)> {
        self.items.iter().map(|(id, item)| (id.as_str(), item))
    }

    pub fn get(&self, id: &str) -> Option<(&str, &Item)> {
        self.items
            .get_key_value(id)
            .map(|(id, item)| (id.as_str(), item))
    }

    pub fn read(&self, file: &str) -> Result<String> {
        self.source.read(file)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::source::Location;

    #[test]
    fn rejects_invalid_names_and_paths_outside_a_module() {
        let folder = tempfile::tempdir().unwrap();
        let load = |file: &str| {
            fs::write(
                folder.path().join("catalog.toml"),
                format!("[a]\ndescription = ''\nfiles = ['{file}']\n"),
            )
            .unwrap();
            Catalog::load(Source::open(&Location::Address(".".into()), folder.path()).unwrap())
        };
        for file in ["a/b.rs", "a/mod.rs", "a_1/bin/b.rs"] {
            assert!(load(file).is_ok(), "{file}");
        }
        for id in ["@a/b", "a/b/c", "a/", "-a", "a b"] {
            let index = format!("['{id}']\ndescription = ''\n");
            fs::write(folder.path().join("catalog.toml"), index).unwrap();
            let source = Source::open(&Location::Address(".".into()), folder.path()).unwrap();
            assert!(Catalog::load(source).is_err(), "{id}");
        }
        for file in [
            "../main.rs",
            "/tmp/a.rs",
            "C:/a.rs",
            r"a\..\b.rs",
            "a/b.toml",
            "a.rs",
            "main.rs",
            "a/../b.rs",
            "a//b.rs",
            "a/.rs",
            "a-b/c.rs",
            "1/a.rs",
            "Bin/a.rs",
            "lib/a.rs",
            "main/a.rs",
        ] {
            assert!(load(file).is_err(), "{file}");
        }
    }

    #[test]
    fn rejects_crates_that_could_change_the_command() {
        let validate = |name: &str, text: &str| {
            let dependency: Dependency = toml::from_str(text).unwrap();
            dependency.validate(name)
        };
        for version in ["1", "=0.3.0", ">=1.2, <2", "1.0.0-beta.1+a"] {
            assert!(validate("a_b-c", &format!("version = '{version}'")).is_ok());
        }
        assert!(validate("a", "version = '1'\nfeatures = ['b/c', 'dep:d']").is_ok());
        for name in ["", "--git=https://a.com", "a b", "../a", "a@2"] {
            assert!(validate(name, "version = '1'").is_err(), "{name}");
        }
        for text in [
            "version = ''",
            "version = '1@2'",
            "version = '1'\nfeatures = ['a,b']",
            "version = '1'\nfeatures = ['']",
            "version = '1'\ntarget = ''",
        ] {
            assert!(validate("a", text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_crate_keeps_its_options_in_cargo_add() {
        let arguments = |text: &str| {
            let dependency: Dependency = toml::from_str(text).unwrap();
            dependency.arguments("a").join(" ")
        };
        assert_eq!(arguments("version = '1'"), "a@1");
        assert_eq!(
            arguments(
                "version = '1'\ndefault-features = false\nfeatures = ['x', 'y']\ntarget = 'cfg(unix)'"
            ),
            "a@1 --no-default-features --features=x,y --target=cfg(unix)"
        );
    }
}
