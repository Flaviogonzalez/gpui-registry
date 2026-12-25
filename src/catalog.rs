use std::{
    collections::BTreeMap,
    path::{Component, Path},
};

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
    /// El sistema que la usa, como en Cargo: `cfg(windows)`.
    pub target: Option<String>,
}

fn enabled() -> bool {
    true
}

impl Dependency {
    /// Los argumentos de `cargo add` para esta crate.
    pub fn arguments(&self, name: &str) -> Vec<String> {
        let mut arguments = vec![format!("{name}@{}", self.version)];
        if !self.default_features {
            arguments.push("--no-default-features".into());
        }
        if !self.features.is_empty() {
            arguments.extend(["--features".into(), self.features.join(",")]);
        }
        if let Some(target) = &self.target {
            arguments.extend(["--target".into(), target.clone()]);
        }
        arguments
    }
}

/// El contenido de un `catalog.toml`, con cada ítem por su `tipo/nombre`.
pub struct Catalog {
    source: Source,
    items: BTreeMap<String, Item>,
}

impl Catalog {
    pub fn load(source: Source) -> Result<Self> {
        let index = source.read("catalog.toml")?;
        let items: BTreeMap<String, Item> =
            toml::from_str(&index).context("catalog.toml no es válido")?;
        for (id, item) in &items {
            // Con más barras se confundiría con `dueño/repo/item`.
            if id.starts_with('@') || id.matches('/').count() > 1 {
                bail!("`{id}` no es un nombre válido; formato: `tipo/nombre`");
            }
            for file in &item.files {
                // Un catálogo ajeno no puede escribir fuera de `src/ui`.
                if !Path::new(file)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
                    || file.contains(['\\', ':'])
                    || !file.ends_with(".rs")
                {
                    bail!("{id}: ruta no permitida: {file}");
                }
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
    fn rejects_invalid_names_and_paths_outside_ui() {
        let folder = tempfile::tempdir().unwrap();
        let load = |file: &str| {
            fs::write(
                folder.path().join("catalog.toml"),
                format!("[a]\ndescription = ''\nfiles = ['{file}']\n"),
            )
            .unwrap();
            Catalog::load(Source::open(&Location::Address(".".into()), folder.path()).unwrap())
        };
        assert!(load("a/b.rs").is_ok());
        for id in ["@a/b", "a/b/c"] {
            let index = format!("['{id}']\ndescription = ''\n");
            fs::write(folder.path().join("catalog.toml"), index).unwrap();
            let source = Source::open(&Location::Address(".".into()), folder.path()).unwrap();
            assert!(Catalog::load(source).is_err(), "{id}");
        }
        for file in ["../main.rs", "/tmp/a.rs", "C:/a.rs", r"a\..\b.rs", "a.toml"] {
            assert!(load(file).is_err(), "{file}");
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
            "a@1 --no-default-features --features x,y --target cfg(unix)"
        );
    }
}
