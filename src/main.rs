mod catalog;
mod project;
mod registry;
mod source;

use anyhow::Result;
use clap::{Parser, Subcommand};

use project::{Project, Written};
use registry::Registry;

/// Copia código de catálogos de GPUI al proyecto. El código copiado es del proyecto.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Lista lo disponible en los catálogos del proyecto.
    List,
    /// Copia ítems y lo que necesitan. No pisa archivos modificados.
    Add {
        /// `button`, `components/button`, `@catalogo/button` o `dueño/repo/button`.
        #[arg(required = true)]
        items: Vec<String>,
        /// Reemplaza también los archivos modificados.
        #[arg(long)]
        overwrite: bool,
    },
    /// Muestra qué cambiaría `add --overwrite`. Sin nombres, revisa todo lo instalado.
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
    let mut installed = project.installed()?;
    let found = registry.resolve(names, &installed)?;
    project.add_catalogs(registry.undeclared())?;
    let mut kept = false;
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    for found in &found {
        for file in &found.item.files {
            let label = match project.write(file, &found.source.read(file)?, overwrite)? {
                Written::Created => "nuevo",
                Written::Replaced => "reemplazado",
                Written::Same => "sin cambios",
                Written::Kept => {
                    kept = true;
                    "modificado, no se toca"
                }
            };
            println!("src/ui/{file} ({}): {label}", found.catalog);
        }
        let new = installed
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
    project.set_installed(&installed)?;
    if found.iter().any(|found| !found.item.files.is_empty()) {
        project.link_ui()?;
    }
    for found in &found {
        for (name, dependency) in &found.item.crates {
            project.add_crate(name, dependency)?;
        }
    }
    if kept {
        println!("\n`gpui-registry diff` muestra las diferencias de los archivos modificados.");
    }

    if created {
        println!("\nAl arrancar la app, antes de abrir ventanas:\n    ui::init(cx);");
    }
    for line in &removed {
        println!("\n`ui::init` no tiene `{line}`. Si no se necesita, puede dejarse comentada.");
    }
    println!();
    project.check()
}

fn diff(registry: &Registry, project: &Project, names: &[String]) -> Result<()> {
    let installed = project.installed()?;
    let found = if names.is_empty() {
        registry.resolve(&installed.keys().cloned().collect::<Vec<_>>(), &installed)?
    } else {
        registry.resolve(names, &installed)?
    };
    let mut changed = false;
    for found in found {
        for file in &found.item.files {
            // Lo que no está instalado no es una diferencia.
            let Some(local) = project.read(file)? else {
                continue;
            };
            let latest = found.source.read(file)?;
            if local != latest {
                changed = true;
                print!(
                    "{}",
                    similar::TextDiff::from_lines(&local, &latest)
                        .unified_diff()
                        .header(
                            &format!("src/ui/{file}"),
                            &format!("{}:{file}", found.catalog)
                        )
                );
            }
        }
    }
    if !changed {
        println!("Sin diferencias.");
    }
    Ok(())
}
