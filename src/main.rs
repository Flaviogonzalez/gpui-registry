mod catalog;
mod lock;
mod output;
mod project;
mod registry;
mod source;

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

use lock::Change;
use output::{Report, Stage, success};
use project::{Project, Written};
use registry::{Found, Registry};
use source::Location;

const DEFAULT_CATALOG: &str = "github:Flaviogonzalez/gpui-catalog";
const DEFAULT_ITEMS: [&str; 2] = ["styles/root", "components/button"];
const READING: &str = "Reading catalogs";

/// Copies GPUI components from catalogs into your project.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Creates gpui-registry.toml.
    ///
    /// Without a catalog, it declares gpui-catalog and installs its base. If src/main.rs is still
    /// the one `cargo new` writes, it is replaced with one that opens a window.
    Init {
        /// `github:owner/repo`, a git URL or a folder relative to the project.
        catalog: Option<String>,
        /// Does not run `cargo check`.
        #[arg(long)]
        no_check: bool,
    },
    /// Lists the available items.
    List,
    /// Copies items and their requirements, and updates the installed ones.
    ///
    /// Files changed in the project are kept. It ends with `cargo check`, which runs the build
    /// scripts and macros of the project's dependencies.
    Add {
        /// `item`, `@catalog/item` or `owner/repo/item`. Without items, all the installed ones.
        items: Vec<String>,
        /// Replaces the files changed in the project.
        #[arg(long)]
        overwrite: bool,
        /// Does not run `cargo check`.
        #[arg(long)]
        no_check: bool,
    },
    /// Compares what is installed with the catalogs.
    Diff { items: Vec<String> },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let project = Project::find(&std::env::current_dir()?)?;
    match cli.command {
        Command::Init { catalog, no_check } => init(&project, catalog, !no_check),
        Command::List => {
            let stage = Stage::new(READING);
            let registry = Registry::load(&project, &[])?;
            drop(stage);
            list(&registry);
            Ok(())
        }
        Command::Add {
            items,
            overwrite,
            no_check,
        } => {
            let stage = Stage::new(READING);
            let registry = Registry::load(&project, &items)?;
            let options = Options {
                overwrite,
                starter: false,
                check: !no_check,
            };
            add(stage, &registry, &project, &items, options)
        }
        Command::Diff { items } => {
            let stage = Stage::new(READING);
            let registry = Registry::load(&project, &items)?;
            diff(stage, &registry, &project, &items)
        }
    }
}

fn init(project: &Project, catalog: Option<String>, check: bool) -> Result<()> {
    if project.is_configured() {
        bail!("gpui-registry.toml already exists; `gpui-registry add` installs from its catalogs");
    }
    let default = catalog.is_none();
    let location = Location::Address(catalog.unwrap_or_else(|| DEFAULT_CATALOG.into()));
    let stage = Stage::new(READING);
    let registry = Registry::single(project, "base", location)?;
    if !default {
        stage.done();
        project.add_catalogs(registry.undeclared())?;
        success("Created gpui-registry.toml");
        return Ok(());
    }
    let options = Options {
        overwrite: false,
        starter: true,
        check,
    };
    let items = DEFAULT_ITEMS.map(String::from);
    add(stage, &registry, project, &items, options)
}

fn list(registry: &Registry) {
    for (catalog, items) in registry.catalogs() {
        println!("{catalog}");
        for (id, item) in items.items() {
            println!("  {id:<30} {}", item.description);
        }
    }
}

struct Options {
    overwrite: bool,
    /// Replace the `src/main.rs` of a new project.
    starter: bool,
    check: bool,
}

fn add(
    stage: Stage,
    registry: &Registry,
    project: &Project,
    names: &[String],
    options: Options,
) -> Result<()> {
    let mut lock = project.lock()?;
    if names.is_empty() && lock.items.is_empty() {
        bail!("nothing is installed; `gpui-registry add <name>` installs an item");
    }
    let found = registry.resolve(&or_installed(names, &lock), &lock.items)?;
    // Everything is read before writing: if a file is not accessible, the project stays as it was.
    let mut sources = Vec::new();
    for found in &found {
        for file in &found.item.files {
            sources.push(found.source.read(file)?);
        }
    }
    stage.done();

    let mut report = Report::default();
    let stage = Stage::animated("Updating the project");
    let result = project
        .add_catalogs(registry.undeclared())
        .and_then(|()| {
            let several = registry.catalogs().count() > 1;
            install(
                project,
                &found,
                &sources,
                &mut lock,
                options.overwrite,
                several,
                &mut report,
            )
        })
        .and_then(|created| {
            if options.starter {
                project.write_starter()?;
            }
            Ok(created && !project.calls_init()?)
        });
    drop(stage);
    // Also after an error, because some files may be written already.
    let (created, edited) = project.changes();
    report.created.extend(created);
    report.created.sort();
    report.edited = edited;
    if result.is_ok() || !report.is_empty() {
        report.print();
    }
    let pending_init = result?;

    if options.check {
        let stage = Stage::animated("Checking the project");
        let warnings = project.check()?;
        stage.done();
        eprint!("{warnings}");
    }
    if pending_init {
        println!("\nCall `registry::init(cx)` when the application starts.");
    }
    Ok(())
}

/// Returns whether it created `registry::init`.
fn install(
    project: &Project,
    found: &[Found],
    sources: &[String],
    lock: &mut lock::Lock,
    overwrite: bool,
    several: bool,
    report: &mut Report,
) -> Result<bool> {
    let mut sources = sources.iter();
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    for found in found {
        for (file, source) in found.item.files.iter().zip(&mut sources) {
            let files = match project.write(file, source, lock, overwrite)? {
                Written::Created => &mut report.created,
                Written::Updated => &mut report.updated,
                Written::Replaced => &mut report.replaced,
                Written::Same => continue,
                Written::Kept(change) => report.kept.entry(change).or_default(),
            };
            files.push(if several {
                format!("src/{file} ({})", found.catalog)
            } else {
                format!("src/{file}")
            });
        }
        project.declare_modules(&found.item.files)?;
        let new = lock
            .items
            .insert(found.id.to_owned(), found.catalog.to_owned())
            .is_none();
        if let Some(line) = found.item.init.as_deref()
            && !project.has_init(line)?
        {
            // If the item was already installed, someone removed the line: it is reported, not restored.
            if new { &mut added } else { &mut removed }.push(line);
        }
    }
    for line in &removed {
        report
            .notes
            .push(format!("`registry::init` does not have `{line}`"));
    }
    let created = project.add_inits(&added)?;
    project.set_lock(lock)?;
    for found in found {
        for (name, dependency) in &found.item.crates {
            project.add_crate(name, dependency)?;
        }
    }
    if !project.has_root() {
        let note = "No src/lib.rs or src/main.rs found; the modules were not declared";
        report.notes.push(note.into());
    }
    Ok(created)
}

fn or_installed(names: &[String], lock: &lock::Lock) -> Vec<String> {
    if names.is_empty() {
        lock.items.keys().cloned().collect()
    } else {
        names.to_vec()
    }
}

fn diff(stage: Stage, registry: &Registry, project: &Project, names: &[String]) -> Result<()> {
    let lock = project.lock()?;
    let found = registry.resolve(&or_installed(names, &lock), &lock.items)?;
    let mut changes = BTreeMap::<Change, String>::new();
    for found in found {
        for file in &found.item.files {
            // What is not installed is not a difference.
            let Some(local) = project.read(file)? else {
                continue;
            };
            let latest = found.source.read(file)?;
            if let Some(change) = lock.change(file, &local, &latest) {
                let diff = similar::TextDiff::from_lines(&local, &latest)
                    .unified_diff()
                    .header(&format!("src/{file}"), &format!("{}:{file}", found.catalog))
                    .to_string();
                changes.entry(change).or_default().push_str(&diff);
            }
        }
    }
    drop(stage);
    if changes.is_empty() {
        println!("No differences.");
    }
    for (index, (change, diffs)) in changes.iter().enumerate() {
        if index > 0 {
            println!();
        }
        let title = match change {
            Change::Catalog => "Changed in the catalog",
            Change::Project => "Changed in the project",
            Change::Both => "Changed in both",
            Change::Unknown => "Installed version unknown",
        };
        print!("# {title}\n\n{diffs}");
    }
    Ok(())
}
