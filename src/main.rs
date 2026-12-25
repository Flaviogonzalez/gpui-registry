mod catalog;
mod lock;
mod project;
mod registry;
mod source;

use std::collections::BTreeMap;

use anyhow::Result;
use clap::{Parser, Subcommand};

use lock::Change;
use project::{Project, Written};
use registry::Registry;

/// Copia código de catálogos de GPUI al proyecto.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Lista los ítems disponibles.
    List,
    /// Copia ítems con sus requisitos.
    Add {
        /// `item`, `@catalogo/item` o `dueño/repo/item`.
        #[arg(required = true)]
        items: Vec<String>,
        /// Reemplaza los archivos modificados.
        #[arg(long)]
        overwrite: bool,
    },
    /// Compara lo instalado con los catálogos.
    Diff { items: Vec<String> },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let project = Project::find(&std::env::current_dir()?)?;
    let names = match &cli.command {
        Command::List => &[],
        Command::Add { items, .. } | Command::Diff { items } => items.as_slice(),
    };
    let registry = Registry::load(&project, names)?;
    match cli.command {
        Command::List => list(&registry),
        Command::Add { items, overwrite } => add(&registry, &project, &items, overwrite)?,
        Command::Diff { items } => diff(&registry, &project, &items)?,
    }
    Ok(())
}

fn list(registry: &Registry) {
    for (catalog, items) in registry.catalogs() {
        println!("{catalog}");
        for (id, item) in items.items() {
            println!("  {id:<30} {}", item.description);
        }
    }
}

fn add(registry: &Registry, project: &Project, names: &[String], overwrite: bool) -> Result<()> {
    let mut lock = project.lock()?;
    let found = registry.resolve(names, &lock.items)?;
    // Se lee todo antes de escribir: si falta permiso para un archivo, el proyecto queda como estaba.
    let mut sources = Vec::new();
    for found in &found {
        for file in &found.item.files {
            sources.push(found.source.read(file)?);
        }
    }
    let mut sources = sources.iter();
    project.add_catalogs(registry.undeclared())?;
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    for found in &found {
        for (file, source) in found.item.files.iter().zip(&mut sources) {
            let written = project.write(file, source, overwrite)?;
            if written != Written::Kept {
                lock.record(file, source);
            }
            let label = match written {
                Written::Created => "nuevo",
                Written::Replaced => "reemplazado",
                Written::Same => "sin cambios",
                Written::Kept => {
                    let local = project.read(file)?.unwrap_or_default();
                    match lock.change(file, &local, source) {
                        Some(Change::Catalog) => "desactualizado",
                        _ => "modificado",
                    }
                }
            };
            println!("src/ui/{file} ({}): {label}", found.catalog);
        }
        project.declare_modules(&found.item.files)?;
        let new = lock
            .items
            .insert(found.id.to_owned(), found.catalog.to_owned())
            .is_none();
        if let Some(line) = found.item.init.as_deref()
            && !project.has_init(line)?
        {
            // Si el ítem ya estaba, alguien sacó la línea: se avisa, pero no se repone.
            if new { &mut added } else { &mut removed }.push(line);
        }
    }
    let created = project.add_inits(&added)?;
    project.set_lock(&lock)?;
    if found.iter().any(|found| !found.item.files.is_empty()) {
        project.link_ui()?;
    }
    for found in &found {
        for (name, dependency) in &found.item.crates {
            project.add_crate(name, dependency)?;
        }
    }
    if created {
        println!("src/ui/mod.rs: se creó `ui::init`");
    }
    for line in &removed {
        println!("src/ui/mod.rs: `ui::init` no tiene `{line}`");
    }
    println!();
    project.check()
}

fn diff(registry: &Registry, project: &Project, names: &[String]) -> Result<()> {
    let lock = project.lock()?;
    let found = if names.is_empty() {
        registry.resolve(&lock.items.keys().cloned().collect::<Vec<_>>(), &lock.items)?
    } else {
        registry.resolve(names, &lock.items)?
    };
    let mut changes = BTreeMap::<Change, String>::new();
    for found in found {
        for file in &found.item.files {
            // Lo que no está instalado no es una diferencia.
            let Some(local) = project.read(file)? else {
                continue;
            };
            let latest = found.source.read(file)?;
            if let Some(change) = lock.change(file, &local, &latest) {
                let diff = similar::TextDiff::from_lines(&local, &latest)
                    .unified_diff()
                    .header(
                        &format!("src/ui/{file}"),
                        &format!("{}:{file}", found.catalog),
                    )
                    .to_string();
                changes.entry(change).or_default().push_str(&diff);
            }
        }
    }
    if changes.is_empty() {
        println!("Sin diferencias.");
    }
    for (index, (change, diffs)) in changes.iter().enumerate() {
        if index > 0 {
            println!();
        }
        let title = match change {
            Change::Catalog => "Cambios del catálogo",
            Change::Project => "Cambios del proyecto",
            Change::Both => "Cambios de ambos",
            Change::Unknown => "Versión instalada desconocida",
        };
        print!("# {title}\n\n{diffs}");
    }
    Ok(())
}
