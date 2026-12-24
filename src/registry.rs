use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail};

use crate::{
    catalog::{Catalog, Item},
    project::Project,
    source::Source,
};

/// Los catálogos del proyecto, por prioridad.
pub struct Registry {
    catalogs: Vec<(String, Catalog)>,
    /// El nombre y el origen de cada uno.
    sources: Vec<(String, String)>,
    /// Cuántos de esos estaban declarados en el proyecto.
    known: usize,
}

/// Un ítem y el catálogo del que sale.
#[derive(Clone, Copy)]
pub struct Found<'a> {
    pub id: &'a str,
    pub item: &'a Item,
    pub catalog: &'a str,
    pub source: &'a Catalog,
}

/// De qué catálogo sale cada ítem, cuando no decide el orden.
type Origins = BTreeMap<String, String>;

/// Un ítem como se escribe en la terminal.
#[derive(Debug, PartialEq)]
enum Reference<'a> {
    /// `button` o `components/button`.
    Any(&'a str),
    /// `@acme/button`: de un catálogo declarado.
    Named(&'a str, &'a str),
    /// `dueño/repo/button`: de un repo de GitHub, declarado o no.
    GitHub(&'a str, &'a str),
}

impl<'a> Reference<'a> {
    fn parse(text: &'a str) -> Result<Self> {
        if let Some(rest) = text.strip_prefix('@') {
            return match rest.split_once('/') {
                Some((catalog, item)) if !catalog.is_empty() && !item.is_empty() => {
                    Ok(Self::Named(catalog, item))
                }
                _ => bail!("`{text}` no es válido; se escribe `@catalogo/item`"),
            };
        }
        // Los nombres dentro de un catálogo tienen a lo sumo una barra.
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
            bail!("`{text}` no es válido; se escribe `dueño/repo/item`");
        }
        Ok(Self::GitHub(repository, item))
    }
}

/// El nombre con el que está declarado un repo de GitHub.
fn declared<'a>(sources: &'a [(String, String)], repository: &str) -> Option<&'a str> {
    sources
        .iter()
        .find(|(_, source)| {
            source.strip_prefix("github:").is_some_and(|address| {
                let address = address.split('#').next().unwrap_or_default();
                address.eq_ignore_ascii_case(repository)
            })
        })
        .map(|(name, _)| name.as_str())
}

impl Registry {
    /// Abre los catálogos del proyecto y los repos de GitHub que se nombren en `names`.
    pub fn load(project: &Project, names: &[String]) -> Result<Self> {
        let mut sources = project.catalogs()?;
        let known = sources.len();
        for name in names {
            if let Reference::GitHub(repository, _) = Reference::parse(name)?
                && declared(&sources, repository).is_none()
            {
                sources.push((repository.to_owned(), format!("github:{repository}")));
            }
        }
        if sources.is_empty() {
            bail!(
                "el proyecto no tiene catálogos. Se puede instalar directo de GitHub con \
                 `gpui-registry add dueño/repo/item`, o declararlos en gpui-registry.toml:\n\n\
                 [catalogs]\nbase = \"github:dueño/repo\""
            );
        }
        let mut catalogs = Vec::new();
        for (name, source) in &sources {
            let catalog = Source::open(source, project.root())
                .and_then(Catalog::load)
                .with_context(|| format!("catálogo `{name}`"))?;
            catalogs.push((name.clone(), catalog));
        }
        Ok(Self {
            catalogs,
            sources,
            known,
        })
    }

    /// Los catálogos que se nombraron sin estar declarados, y de dónde salen.
    pub fn undeclared(&self) -> &[(String, String)] {
        &self.sources[self.known..]
    }

    pub fn catalogs(&self) -> impl Iterator<Item = (&str, &Catalog)> {
        self.catalogs
            .iter()
            .map(|(name, catalog)| (name.as_str(), catalog))
    }

    /// Los ítems pedidos y los que necesitan, cada uno después de sus requisitos.
    /// El catálogo de cada uno es el que se haya pedido, si no el ya instalado, si no el primero
    /// que lo tenga.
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
                    bail!("`{id}` se pidió de `{other}` y de `{catalog}`");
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
                    bail!(
                        "`{other}` y `{}` escriben el mismo archivo: {file}",
                        found.id
                    );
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

    /// Completa el tipo de un nombre corto: `button` es `components/button`. Si un catálogo tiene
    /// varios tipos con ese nombre, prefiere el que ya incluye a los demás.
    fn id(&self, only: Option<&str>, name: &str, installed: &Origins) -> Result<&str> {
        if let Some(only) = only
            && !self.catalogs().any(|(catalog, _)| catalog == only)
        {
            bail!("no hay un catálogo `{only}` en gpui-registry.toml");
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
                bail!("`{name}` es ambiguo; opciones: {}", matches.join(", "));
            }
        }
        bail!("no existe `{name}`; `gpui-registry list` muestra lo disponible")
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
            bail!("dependencia circular: {} -> {id}", path.join(" -> "));
        }
        let Some(found) = self.find(id, origins) else {
            match path.last() {
                Some(parent) => bail!("`{parent}` necesita `{id}`, que no está en ningún catálogo"),
                None => bail!("`{id}` no está en ningún catálogo"),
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

    /// Un nombre y sus ítems: `(id, requisitos)`.
    type Fixture<'a> = (&'a str, &'a [(&'a str, &'a [&'a str])]);

    fn registry(catalogs: &[Fixture]) -> Registry {
        let sources: Vec<_> = catalogs
            .iter()
            .map(|(name, _)| (name.to_string(), format!("github:{name}/ui#v1")))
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
                let source = Source::open(".", folder.path()).unwrap();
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
            ("ui/button", &["lib/button", "lib/tokens"]),
            ("lib/button", &[]),
            ("lib/tokens", &[]),
        ],
    );

    #[test]
    fn resolves_requirements_first_and_once() {
        let registry = registry(&[BASE]);
        let expected = "base:lib/button base:lib/tokens base:ui/button";
        assert_eq!(
            resolve(&registry, &["button", "tokens"], &[]).unwrap(),
            expected
        );
        assert_eq!(
            resolve(&registry, &["lib/button"], &[]).unwrap(),
            "base:lib/button"
        );
        assert!(resolve(&registry, &["nada"], &[]).is_err());
        assert!(resolve(&registry, &["@nada/button"], &[]).is_err());
    }

    #[test]
    fn a_catalog_can_require_items_from_another() {
        let registry = registry(&[BASE, ("acme", &[("themes/acme", &["lib/tokens"])])]);
        assert_eq!(
            resolve(&registry, &["acme"], &[]).unwrap(),
            "base:lib/tokens acme:themes/acme"
        );
    }

    #[test]
    fn picks_the_requested_then_the_installed_then_the_first_catalog() {
        let registry = registry(&[BASE, ("acme", &[("lib/tokens", &[])])]);
        let tokens = |names: &[&str], installed: &[(&str, &str)]| {
            resolve(&registry, names, installed).unwrap()
        };
        assert_eq!(tokens(&["tokens"], &[]), "base:lib/tokens");
        assert_eq!(tokens(&["@acme/tokens"], &[]), "acme:lib/tokens");
        assert_eq!(
            tokens(&["tokens"], &[("lib/tokens", "acme")]),
            "acme:lib/tokens"
        );
        assert_eq!(
            tokens(&["@base/tokens"], &[("lib/tokens", "acme")]),
            "base:lib/tokens"
        );
        // Lo pedido vale también para lo que lo necesita, en cualquier orden.
        assert_eq!(
            tokens(&["button", "@acme/tokens"], &[]),
            "base:lib/button acme:lib/tokens base:ui/button"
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
        let registry = registry(&[BASE, ("acme", &[("lib/tokens", &[])])]);
        assert_eq!(
            resolve(&registry, &["Acme/ui/tokens"], &[]).unwrap(),
            "acme:lib/tokens"
        );
        assert!(resolve(&registry, &["acme/otro/tokens"], &[]).is_err());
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
}
