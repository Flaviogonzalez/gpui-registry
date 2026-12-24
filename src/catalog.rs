use std::{
    collections::BTreeMap,
    fs,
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
}

/// El contenido de un `catalog.toml`, con cada ítem por su `tipo/nombre`.
pub struct Catalog {
    source: Source,
    items: BTreeMap<String, Item>,
}

impl Catalog {
    pub fn load(source: Source) -> Result<Self> {
        let index = read(source.path(), "catalog.toml")?;
        let items: BTreeMap<String, Item> =
            toml::from_str(&index).context("catalog.toml no es válido")?;
        for (id, item) in &items {
            // Con más barras se confundiría con `dueño/repo/item`.
            if id.starts_with('@') || id.matches('/').count() > 1 {
                bail!("`{id}` no es un nombre válido; se escribe `tipo/nombre`");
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
        read(self.source.path(), file)
    }
}

fn read(root: &Path, file: &str) -> Result<String> {
    let path = root.join(file);
    let error = || format!("no se pudo leer {}", path.display());
    // Un enlace no puede traer archivos de fuera del catálogo.
    let real = path.canonicalize().with_context(error)?;
    if !real.starts_with(root.canonicalize()?) {
        bail!("{file} apunta fuera del catálogo");
    }
    Ok(normalize(fs::read_to_string(real).with_context(error)?))
}

/// Git puede dejar CRLF en Windows; no cuenta como diferencia.
pub fn normalize(text: String) -> String {
    text.replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_names_and_paths_outside_ui() {
        let folder = tempfile::tempdir().unwrap();
        let load = |file: &str| {
            fs::write(
                folder.path().join("catalog.toml"),
                format!("[a]\ndescription = ''\nfiles = ['{file}']\n"),
            )
            .unwrap();
            Catalog::load(Source::open(".", folder.path()).unwrap())
        };
        assert!(load("a/b.rs").is_ok());
        for id in ["@a/b", "a/b/c"] {
            let index = format!("['{id}']\ndescription = ''\n");
            fs::write(folder.path().join("catalog.toml"), index).unwrap();
            let source = Source::open(".", folder.path()).unwrap();
            assert!(Catalog::load(source).is_err(), "{id}");
        }
        for file in ["../main.rs", "/tmp/a.rs", "C:/a.rs", r"a\..\b.rs", "a.toml"] {
            assert!(load(file).is_err(), "{file}");
        }
    }
}
