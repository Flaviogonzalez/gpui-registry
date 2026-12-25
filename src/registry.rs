use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, bail};

use crate::{
    catalog::{Catalog, Item},
    lock::Origins,
    project::Project,
    source::{Location, Source},
};

/// The catalogs of the project, by priority.
pub struct Registry {
    catalogs: Vec<(String, Catalog)>,
    sources: Vec<(String, Location)>,
    /// How many of those were declared in the project.
    known: usize,
}

#[derive(Clone, Copy)]
pub struct Found<'a> {
    pub id: &'a str,
    pub item: &'a Item,
    pub catalog: &'a str,
    pub source: &'a Catalog,
}

/// An item as written in the terminal.
#[derive(Debug, PartialEq)]
enum Reference<'a> {
    /// `button` or `components/button`.
    Any(&'a str),
    /// `@acme/button`: from a declared catalog.
    Named(&'a str, &'a str),
    /// `owner/repo/button`: from a GitHub repository, declared or not.
    GitHub(&'a str, &'a str),
}

impl<'a> Reference<'a> {
    fn parse(text: &'a str) -> Result<Self> {
        if let Some(rest) = text.strip_prefix('@') {
            return match rest.split_once('/') {
                Some((catalog, item)) if !catalog.is_empty() && !item.is_empty() => {
                    Ok(Self::Named(catalog, item))
                }
                _ => bail!("invalid item `{text}`; expected `@catalog/item`"),
            };
        }
        // Names within a catalog have at most one slash.
        let Some((end, _)) = text.match_indices('/').nth(1) else {
            return Ok(Self::Any(text));
        };
        let (repository, item) = (&text[..end], &text[end + 1..]);
        let valid = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        if item.is_empty() || !repository.split('/').all(valid) {
            bail!("invalid item `{text}`; expected `owner/repo/item`");
        }
        Ok(Self::GitHub(repository, item))
    }
}

/// The name a GitHub repository is declared under.
fn declared<'a>(sources: &'a [(String, Location)], repository: &str) -> Option<&'a str> {
    sources
        .iter()
        .find(|(_, source)| {
            let Location::Address(address) = source else {
                return false;
            };
            address.strip_prefix("github:").is_some_and(|address| {
                let address = address.split('#').next().unwrap_or_default();
                address.eq_ignore_ascii_case(repository)
            })
        })
        .map(|(name, _)| name.as_str())
}

impl Registry {
    /// Opens the catalogs of the project and the GitHub repositories named in `names`.
    pub fn load(project: &Project, names: &[String]) -> Result<Self> {
        let mut sources = project.catalogs()?;
        let known = sources.len();
        for name in names {
            if let Reference::GitHub(repository, _) = Reference::parse(name)?
                && declared(&sources, repository).is_none()
            {
                let address = Location::Address(format!("github:{repository}"));
                sources.push((repository.to_owned(), address));
            }
        }
        if sources.is_empty() {
            bail!("no catalogs in gpui-registry.toml; `gpui-registry init` declares one");
        }
        Self::open(project, sources, known)
    }

    /// Opens a catalog the project does not declare yet.
    pub fn single(project: &Project, name: &str, location: Location) -> Result<Self> {
        Self::open(project, vec![(name.to_owned(), location)], 0)
    }

    fn open(project: &Project, sources: Vec<(String, Location)>, known: usize) -> Result<Self> {
        let mut catalogs = Vec::new();
        for (name, source) in &sources {
            let catalog = Source::open(source, project.root())
                .and_then(Catalog::load)
                .with_context(|| format!("catalog `{name}`"))?;
            catalogs.push((name.clone(), catalog));
        }
        Ok(Self {
            catalogs,
            sources,
            known,
        })
    }

    pub fn undeclared(&self) -> &[(String, Location)] {
        &self.sources[self.known..]
    }

    pub fn catalogs(&self) -> impl Iterator<Item = (&str, &Catalog)> {
        self.catalogs
            .iter()
            .map(|(name, catalog)| (name.as_str(), catalog))
    }

    /// The requested items and the ones they need, each one after its requirements.
    /// Each one comes from the requested catalog, else the one it was installed from, else the
    /// first one that has it.
    pub fn resolve(&self, names: &[String], installed: &Origins) -> Result<Vec<Found<'_>>> {
        let mut origins = installed.clone();
        let mut chosen = Origins::new();
        let mut ids = Vec::new();
        for name in names {
            let (catalog, name) = match Reference::parse(name)? {
                Reference::Any(name) => (None, name),
                Reference::Named(catalog, name) => (Some(catalog), name),
                Reference::GitHub(repository, name) => {
                    let catalog = declared(&self.sources, repository);
                    (Some(catalog.unwrap_or(repository)), name)
                }
            };
            let id = self.id(catalog, name, installed)?;
            if let Some(catalog) = catalog {
                if let Some(other) = chosen.insert(id.to_owned(), catalog.to_owned())
                    && other != catalog
                {
                    bail!("`{id}` was requested from both `{other}` and `{catalog}`");
                }
                origins.insert(id.to_owned(), catalog.to_owned());
            }
            ids.push(id);
        }

        let mut resolved = Vec::new();
        for id in ids {
            self.visit(id, &origins, &mut Vec::new(), &mut resolved)?;
        }
        let mut owners = BTreeMap::new();
        for found in &resolved {
            for file in &found.item.files {
                if let Some(other) = owners.insert(file, found.id) {
                    bail!("`{other}` and `{}` write the same file: {file}", found.id);
                }
            }
        }
        Ok(resolved)
    }

    fn find(&self, id: &str, origins: &Origins) -> Option<Found<'_>> {
        let origin = origins.get(id);
        self.catalogs()
            .filter(|(name, _)| origin.is_some_and(|origin| origin == name))
            .chain(self.catalogs())
            .find_map(|(catalog, source)| {
                let (id, item) = source.get(id)?;
                Some(Found {
                    id,
                    item,
                    catalog,
                    source,
                })
            })
    }

    /// Completes the kind of a short name. If a catalog has several kinds with that name, it is
    /// the one in `components`, or else the one that requires the others.
    fn id(&self, only: Option<&str>, name: &str, installed: &Origins) -> Result<&str> {
        if let Some(only) = only
            && !self.catalogs().any(|(catalog, _)| catalog == only)
        {
            let names: Vec<_> = self.catalogs().map(|(name, _)| name).collect();
            bail!(
                "no catalog `{only}` in gpui-registry.toml; it has {}",
                names.join(", ")
            );
        }
        for (_, catalog) in self
            .catalogs()
            .filter(|(catalog, _)| only.is_none_or(|only| only == *catalog))
        {
            if let Some((id, _)) = catalog.get(name) {
                return Ok(id);
            }
            let matches: Vec<&str> = catalog
                .items()
                .map(|(id, _)| id)
                .filter(|id| id.rsplit('/').next() == Some(name))
                .collect();
            if let [id] = matches[..] {
                return Ok(id);
            }
            let component = format!("components/{name}");
            if let Some(id) = matches.iter().find(|id| **id == component) {
                return Ok(id);
            }
            for id in &matches {
                let mut resolved = Vec::new();
                self.visit(id, installed, &mut Vec::new(), &mut resolved)?;
                if matches
                    .iter()
                    .all(|other| resolved.iter().any(|found| found.id == *other))
                {
                    return Ok(id);
                }
            }
            if !matches.is_empty() {
                bail!("`{name}` is ambiguous: {}", matches.join(", "));
            }
        }
        let similar = self.similar(only, name);
        if similar.is_empty() {
            bail!("no item `{name}`; `gpui-registry list` shows the available ones");
        }
        bail!("no item `{name}`; similar: {}", similar.join(", "))
    }

    /// The items with a name close to `name`, written with their kind if it has one.
    fn similar(&self, only: Option<&str>, name: &str) -> Vec<&str> {
        let short = |id: &'_ str| id.rfind('/').map_or(0, |slash| slash + 1);
        let ids: BTreeSet<&str> = self
            .catalogs()
            .filter(|(catalog, _)| only.is_none_or(|only| only == *catalog))
            .flat_map(|(_, catalog)| catalog.items().map(|(id, _)| id))
            .collect();
        let names: BTreeSet<&str> = ids.iter().map(|id| &id[short(id)..]).collect();
        let names: Vec<&str> = names.into_iter().collect();
        let close = similar::get_close_matches(&name[short(name)..], &names, 3, 0.7);
        if name.contains('/') {
            ids.into_iter()
                .filter(|id| close.contains(&&id[short(id)..]))
                .collect()
        } else {
            close
        }
    }

    fn visit<'a>(
        &'a self,
        id: &str,
        origins: &Origins,
        path: &mut Vec<String>,
        resolved: &mut Vec<Found<'a>>,
    ) -> Result<()> {
        if resolved.iter().any(|done| done.id == id) {
            return Ok(());
        }
        if path.iter().any(|parent| parent == id) {
            bail!("circular requirement: {} -> {id}", path.join(" -> "));
        }
        let Some(found) = self.find(id, origins) else {
            match path.last() {
                Some(parent) => bail!("`{parent}` requires `{id}`, which is not in any catalog"),
                None => bail!("`{id}` is not in any catalog"),
            }
        };
        path.push(id.to_owned());
        for required in &found.item.requires {
            self.visit(required, origins, path, resolved)?;
        }
        path.pop();
        resolved.push(found);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name and its items: `(id, requirements)`.
    type Fixture<'a> = (&'a str, &'a [(&'a str, &'a [&'a str])]);

    fn registry(catalogs: &[Fixture]) -> Registry {
        let sources: Vec<_> = catalogs
            .iter()
            .map(|(name, _)| {
                (
                    name.to_string(),
                    Location::Address(format!("github:{name}/ui#v1")),
                )
            })
            .collect();
        let catalogs = catalogs
            .iter()
            .map(|(name, items)| {
                let folder = tempfile::tempdir().unwrap();
                let index: String = items
                    .iter()
                    .map(|(id, requires)| {
                        format!("['{id}']\ndescription = ''\nfiles = ['{id}.rs']\nrequires = {requires:?}\n")
                    })
                    .collect();
                std::fs::write(folder.path().join("catalog.toml"), index).unwrap();
                let source = Source::open(&Location::Address(".".into()), folder.path()).unwrap();
                (name.to_string(), Catalog::load(source).unwrap())
            })
            .collect();
        Registry {
            catalogs,
            known: sources.len(),
            sources,
        }
    }

    fn resolve(registry: &Registry, names: &[&str], installed: &[(&str, &str)]) -> Result<String> {
        let names: Vec<_> = names.iter().map(|name| name.to_string()).collect();
        let installed = installed
            .iter()
            .map(|(id, catalog)| (id.to_string(), catalog.to_string()))
            .collect();
        let found = registry.resolve(&names, &installed)?;
        let found: Vec<_> = found
            .iter()
            .map(|found| format!("{}:{}", found.catalog, found.id))
            .collect();
        Ok(found.join(" "))
    }

    const BASE: Fixture = (
        "base",
        &[
            ("ui/button", &["base/button", "base/tokens"]),
            ("base/button", &[]),
            ("base/tokens", &[]),
        ],
    );

    #[test]
    fn resolves_requirements_first_and_once() {
        let registry = registry(&[BASE]);
        let expected = "base:base/button base:base/tokens base:ui/button";
        assert_eq!(
            resolve(&registry, &["button", "tokens"], &[]).unwrap(),
            expected
        );
        assert_eq!(
            resolve(&registry, &["base/button"], &[]).unwrap(),
            "base:base/button"
        );
        assert!(resolve(&registry, &["missing"], &[]).is_err());
        assert!(resolve(&registry, &["@missing/button"], &[]).is_err());
    }

    #[test]
    fn a_short_name_prefers_components() {
        let registry = registry(&[("a", &[("base/b", &[]), ("components/b", &[])])]);
        assert_eq!(resolve(&registry, &["b"], &[]).unwrap(), "a:components/b");
    }

    #[test]
    fn a_catalog_can_require_items_from_another() {
        let registry = registry(&[BASE, ("acme", &[("themes/acme", &["base/tokens"])])]);
        assert_eq!(
            resolve(&registry, &["acme"], &[]).unwrap(),
            "base:base/tokens acme:themes/acme"
        );
    }

    #[test]
    fn picks_the_requested_then_the_installed_then_the_first_catalog() {
        let registry = registry(&[BASE, ("acme", &[("base/tokens", &[])])]);
        let tokens = |names: &[&str], installed: &[(&str, &str)]| {
            resolve(&registry, names, installed).unwrap()
        };
        assert_eq!(tokens(&["tokens"], &[]), "base:base/tokens");
        assert_eq!(tokens(&["@acme/tokens"], &[]), "acme:base/tokens");
        assert_eq!(
            tokens(&["tokens"], &[("base/tokens", "acme")]),
            "acme:base/tokens"
        );
        assert_eq!(
            tokens(&["@base/tokens"], &[("base/tokens", "acme")]),
            "base:base/tokens"
        );
        // The requested catalog also applies to items that require it, in any order.
        assert_eq!(
            tokens(&["button", "@acme/tokens"], &[]),
            "base:base/button acme:base/tokens base:ui/button"
        );
        assert!(resolve(&registry, &["@base/tokens", "@acme/tokens"], &[]).is_err());
    }

    #[test]
    fn reads_every_way_to_name_an_item() {
        use Reference::*;
        for (text, expected) in [
            ("button", Any("button")),
            ("ui/button", Any("ui/button")),
            ("@acme/button", Named("acme", "button")),
            ("@acme/ui/button", Named("acme", "ui/button")),
            ("acme/repo.rs/button", GitHub("acme/repo.rs", "button")),
            ("acme/repo/ui/button", GitHub("acme/repo", "ui/button")),
        ] {
            assert_eq!(Reference::parse(text).unwrap(), expected);
        }
        for text in [
            "@acme",
            "@/a",
            "@acme/",
            "a//b",
            "a/b/",
            "https://a/b",
            "a b/c/d",
        ] {
            assert!(Reference::parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_github_repository_uses_its_declared_name() {
        let registry = registry(&[BASE, ("acme", &[("base/tokens", &[])])]);
        assert_eq!(
            resolve(&registry, &["Acme/ui/tokens"], &[]).unwrap(),
            "acme:base/tokens"
        );
        assert!(resolve(&registry, &["acme/other/tokens"], &[]).is_err());
    }

    #[test]
    fn rejects_ambiguous_names_cycles_and_missing_requirements() {
        let registry = registry(&[(
            "a",
            &[
                ("x/c", &[]),
                ("y/c", &[]),
                ("x/d", &["x/e"]),
                ("x/e", &["x/d"]),
                ("x/f", &["x/g"]),
            ],
        )]);
        for name in ["c", "d", "f"] {
            assert!(resolve(&registry, &[name], &[]).is_err(), "{name}");
        }
    }

    #[test]
    fn suggests_similar_names() {
        let registry = registry(&[(
            "base",
            &[
                ("components/button", &[]),
                ("headless/button", &[]),
                ("components/dialog", &[]),
            ],
        )]);
        assert_eq!(registry.similar(None, "buton"), ["button"]);
        assert_eq!(
            registry.similar(None, "components/buton"),
            ["components/button", "headless/button"]
        );
        assert!(registry.similar(None, "table").is_empty());
        assert!(registry.similar(Some("other"), "buton").is_empty());
    }
}
