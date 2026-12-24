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

impl Registry {
    pub fn load(project: &Project) -> Result<Self> {
        let mut catalogs = Vec::new();
        for (name, source) in project.catalogs()? {
            let catalog = Source::open(&source, project.root())
                .and_then(Catalog::load)
                .with_context(|| format!("catálogo `{name}`"))?;
            catalogs.push((name, catalog));
        }
        Ok(Self { catalogs })
    }

    pub fn catalogs(&self) -> impl Iterator<Item = (&str, &Catalog)> {
        self.catalogs
            .iter()
            .map(|(name, catalog)| (name.as_str(), catalog))
    }

    /// Los ítems pedidos y los que necesitan, cada uno después de sus requisitos.
    /// El catálogo de cada uno es el pedido con `catalogo:`, si no el ya instalado, si no el primero
    /// que lo tenga.
    pub fn resolve(&self, names: &[String], installed: &Origins) -> Result<Vec<Found<'_>>> {
        let mut origins = installed.clone();
        let mut chosen = Origins::new();
        let mut ids = Vec::new();
        for name in names {
            let (catalog, name) = match name.split_once(':') {
                Some((catalog, name)) => (Some(catalog), name),
                None => (None, name.as_str()),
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
        Registry { catalogs }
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
        assert!(resolve(&registry, &["nada:button"], &[]).is_err());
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
        assert_eq!(tokens(&["acme:tokens"], &[]), "acme:lib/tokens");
        assert_eq!(
            tokens(&["tokens"], &[("lib/tokens", "acme")]),
            "acme:lib/tokens"
        );
        assert_eq!(
            tokens(&["base:tokens"], &[("lib/tokens", "acme")]),
            "base:lib/tokens"
        );
        // Lo pedido vale también para lo que lo necesita, en cualquier orden.
        assert_eq!(
            tokens(&["button", "acme:tokens"], &[]),
            "base:lib/button acme:lib/tokens base:ui/button"
        );
        assert!(resolve(&registry, &["base:tokens", "acme:tokens"], &[]).is_err());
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
