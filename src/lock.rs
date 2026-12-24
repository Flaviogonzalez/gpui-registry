use std::{collections::BTreeMap, fmt::Write as _};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// De qué catálogo salió cada ítem.
pub type Origins = BTreeMap<String, String>;

/// Lo instalado en el proyecto.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub items: Origins,
    /// El SHA-256 de cada archivo, como vino del catálogo.
    #[serde(default)]
    files: BTreeMap<String, String>,
}

/// Por qué un archivo es distinto al del catálogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    Catalog,
    Project,
    Both,
    /// No se sabe con qué versión se instaló.
    Unknown,
}

impl Lock {
    pub fn parse(text: &str) -> Result<Self> {
        let table: toml::Table = text.parse()?;
        // Los primeros archivos eran solo la tabla de ítems.
        if table.values().all(toml::Value::is_str) {
            return Ok(Self {
                items: table.try_into()?,
                files: BTreeMap::new(),
            });
        }
        Ok(table.try_into()?)
    }

    /// Anota que el proyecto tiene esta versión del archivo.
    pub fn record(&mut self, file: &str, source: &str) {
        self.files.insert(file.to_owned(), hash(source));
    }

    /// Quién cambió el archivo desde que se instaló, si es distinto al del catálogo.
    pub fn change(&self, file: &str, local: &str, latest: &str) -> Option<Change> {
        if local == latest {
            return None;
        }
        Some(match self.files.get(file) {
            None => Change::Unknown,
            Some(installed) if *installed == hash(local) => Change::Catalog,
            Some(installed) if *installed == hash(latest) => Change::Project,
            Some(_) => Change::Both,
        })
    }
}

fn hash(text: &str) -> String {
    Sha256::digest(text)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_who_changed_a_file() {
        let mut lock = Lock::default();
        assert_eq!(lock.change("a.rs", "1", "2"), Some(Change::Unknown));
        lock.record("a.rs", "1");
        assert_eq!(lock.change("a.rs", "1", "1"), None);
        assert_eq!(lock.change("a.rs", "1", "2"), Some(Change::Catalog));
        assert_eq!(lock.change("a.rs", "2", "1"), Some(Change::Project));
        assert_eq!(lock.change("a.rs", "2", "3"), Some(Change::Both));
        assert_eq!(lock.change("a.rs", "2", "2"), None);
    }

    #[test]
    fn reads_what_it_writes_and_the_first_format() {
        let mut lock = Lock::parse("\"ui/button\" = \"base\"\n").unwrap();
        assert_eq!(lock.items["ui/button"], "base");
        assert_eq!(Lock::parse("").unwrap(), Lock::default());
        lock.record("ui/button.rs", "1");
        let text = toml::to_string(&lock).unwrap();
        assert_eq!(Lock::parse(&text).unwrap(), lock);
        assert!(Lock::parse("otra = 1").is_err());
    }

    #[test]
    fn the_hash_is_sha256() {
        assert_eq!(
            hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
