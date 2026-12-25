use std::{
    fs,
    io::ErrorKind,
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;

use crate::{
    catalog::Dependency,
    lock::Lock,
    source::{Location, normalize},
};

const CONFIG: &str = "gpui-registry.toml";
const LOCK: &str = "gpui-registry.lock";

pub struct Project {
    root: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    // `Table` conserva el orden del archivo, que es la prioridad.
    catalogs: toml::Table,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Written {
    Created,
    Replaced,
    Same,
    Kept,
}

impl Project {
    /// El paquete de Cargo que contiene `from`.
    pub fn find(from: &Path) -> Result<Self> {
        for root in from.ancestors() {
            let Some(manifest) = read_optional(&root.join("Cargo.toml"))? else {
                continue;
            };
            let manifest: toml::Table = manifest.parse().context("Cargo.toml no es válido")?;
            if !manifest.contains_key("package") {
                bail!("{} es un workspace, no un paquete", root.display());
            }
            return Ok(Self {
                root: root.to_path_buf(),
            });
        }
        bail!("no se encontró Cargo.toml")
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Los catálogos declarados y de dónde salen, en el orden en que están escritos.
    pub fn catalogs(&self) -> Result<Vec<(String, Location)>> {
        let config = read_optional(&self.root.join(CONFIG))?;
        config.map_or(Ok(Vec::new()), |config| parse_catalogs(&config))
    }

    /// Declara catálogos al final de `gpui-registry.toml`, y lo crea si falta.
    pub fn add_catalogs(&self, catalogs: &[(String, Location)]) -> Result<()> {
        if catalogs.is_empty() {
            return Ok(());
        }
        let path = self.root.join(CONFIG);
        let mut config = read_optional(&path)?.unwrap_or_else(|| "[catalogs]\n".into());
        let mut expected = parse_catalogs(&config)?;
        expected.extend_from_slice(catalogs);
        if !config.ends_with('\n') {
            config.push('\n');
        }
        let lines: String = catalogs
            .iter()
            .map(|(name, location)| {
                Ok(format!("{name:?} = {}\n", toml::Value::try_from(location)?))
            })
            .collect::<Result<_>>()?;
        config.push_str(&lines);
        // El archivo puede estar escrito de una forma que no admita agregar al final.
        if !parse_catalogs(&config).is_ok_and(|catalogs| catalogs == expected) {
            bail!("no se pudo agregar a `catalogs` en {CONFIG}:\n{lines}");
        }
        write(&path, &config)?;
        print!("{CONFIG}: se agregó {lines}");
        Ok(())
    }

    pub fn lock(&self) -> Result<Lock> {
        let lock = read_optional(&self.root.join(LOCK))?.unwrap_or_default();
        Lock::parse(&lock).with_context(|| format!("{LOCK} no es válido"))
    }

    pub fn set_lock(&self, lock: &Lock) -> Result<()> {
        let lock = toml::to_string(lock)?;
        write(
            &self.root.join(LOCK),
            &format!("# Generado por gpui-registry.\n{lock}"),
        )
    }

    fn ui(&self) -> PathBuf {
        self.root.join("src/ui")
    }

    pub fn read(&self, file: &str) -> Result<Option<String>> {
        read_optional(&self.ui().join(file))
    }

    pub fn write(&self, file: &str, latest: &str, overwrite: bool) -> Result<Written> {
        let written = match self.read(file)? {
            None => Written::Created,
            Some(local) if local == latest => Written::Same,
            Some(_) if overwrite => Written::Replaced,
            Some(_) => Written::Kept,
        };
        if matches!(written, Written::Created | Written::Replaced) {
            write(&self.ui().join(file), latest)?;
        }
        Ok(written)
    }

    /// Declara los módulos de un ítem: `a/b.rs` en `a/mod.rs`, y `a` en el `mod.rs` de `ui`.
    pub fn declare_modules(&self, files: &[String]) -> Result<()> {
        for file in files {
            self.declare_module(module_path(file, files))?;
        }
        Ok(())
    }

    fn declare_module(&self, module: &str) -> Result<()> {
        let mut folder = self.ui();
        for part in module.split('/') {
            let module = part.trim_end_matches(".rs");
            let path = folder.join("mod.rs");
            let source = read_optional(&path)?.unwrap_or_else(|| {
                if folder == self.ui() {
                    // Es normal no usar todo lo que trae un ítem.
                    "#![allow(dead_code, unused_imports)]\n".into()
                } else {
                    String::new()
                }
            });
            if !declares(&source, module) {
                write(&path, &add_module(&source, module))?;
            }
            folder.push(module);
        }
        Ok(())
    }

    /// Agrega llamadas a la función `init` de `ui`, y la crea si falta. Devuelve si la creó.
    pub fn add_inits(&self, lines: &[&str]) -> Result<bool> {
        if lines.is_empty() {
            return Ok(false);
        }
        let path = self.ui().join("mod.rs");
        let source = read_optional(&path)?.unwrap_or_default();
        let calls: String = lines.iter().map(|line| format!("    {line}\n")).collect();
        let Some(body) = init_body(&source) else {
            if source.contains("fn init(") {
                bail!("no se pudo agregar a `init` en src/ui/mod.rs:\n{calls}");
            }
            let docs = "/// Inicializa los componentes. Se llama antes de abrir ventanas.";
            let function = format!("{docs}\npub fn init(cx: &mut gpui::App) {{\n{calls}}}\n");
            write(&path, &format!("{source}\n{function}"))?;
            return Ok(true);
        };
        let (before, after) = source.split_at(body.end);
        write(&path, &format!("{before}{calls}{after}"))?;
        Ok(false)
    }

    /// Si `init` ya tiene la llamada, aunque esté comentada.
    pub fn has_init(&self, line: &str) -> Result<bool> {
        let source = self.read("mod.rs")?.unwrap_or_default();
        Ok(init_body(&source).is_some_and(|body| source[body].contains(line)))
    }

    /// Declara `ui` en la raíz del crate.
    pub fn link_ui(&self) -> Result<()> {
        for (file, declaration) in [("src/lib.rs", "pub mod ui;"), ("src/main.rs", "mod ui;")] {
            let path = self.root.join(file);
            let Some(source) = read_optional(&path)? else {
                continue;
            };
            if !declares(&source, "ui") {
                write(&path, &insert_module(&source, declaration))?;
                println!("{file}: se agregó `{declaration}`");
            }
            return Ok(());
        }
        println!("No se encontró src/lib.rs ni src/main.rs; `mod ui;` quedó sin declarar.");
        Ok(())
    }

    /// Agrega la dependencia con `cargo add`. Si ya está, respeta la que tiene el proyecto.
    pub fn add_crate(&self, name: &str, dependency: &Dependency) -> Result<()> {
        let manifest: toml::Table = fs::read_to_string(self.root.join("Cargo.toml"))?.parse()?;
        let present = manifest
            .get("dependencies")
            .and_then(|dependencies| dependencies.get(name))
            .is_some();
        let present = present
            || dependency.target.as_ref().is_some_and(|target| {
                manifest
                    .get("target")
                    .and_then(|targets| targets.get(target)?.get("dependencies")?.get(name))
                    .is_some()
            });
        if present {
            return Ok(());
        }
        let mut command = self.cargo("add");
        command.arg(format!("{name}@{}", dependency.version));
        if !dependency.features.is_empty() {
            command.args(["--features", &dependency.features.join(",")]);
        }
        if let Some(target) = &dependency.target {
            command.args(["--target", target]);
        }
        command.arg("--quiet");
        if !command
            .status()
            .context("no se pudo ejecutar cargo")?
            .success()
        {
            bail!("`cargo add {name}` falló");
        }
        println!("Cargo.toml: se agregó {name} {}", dependency.version);
        Ok(())
    }

    pub fn check(&self) -> Result<()> {
        println!("Corriendo cargo check…");
        let status = self
            .cargo("check")
            .arg("--quiet")
            .status()
            .context("no se pudo ejecutar cargo")?;
        if !status.success() {
            bail!("el proyecto no compila");
        }
        println!("Listo.");
        Ok(())
    }

    fn cargo(&self, subcommand: &str) -> Command {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut command = Command::new(cargo);
        command.arg(subcommand).current_dir(&self.root);
        command
    }
}

/// El módulo que hay que declarar para un archivo. Los de un módulo que el ítem trae entero, con su
/// `a/mod.rs` o su `a.rs`, ya están declarados ahí.
fn module_path<'a>(file: &'a str, files: &[String]) -> &'a str {
    file.match_indices('/')
        .map(|(end, _)| &file[..end])
        .find(|folder| {
            [format!("{folder}/mod.rs"), format!("{folder}.rs")]
                .iter()
                .any(|module| files.contains(module))
        })
        .unwrap_or(file)
}

fn parse_catalogs(config: &str) -> Result<Vec<(String, Location)>> {
    let config: Config =
        toml::from_str(config).with_context(|| format!("{CONFIG} no es válido"))?;
    config
        .catalogs
        .into_iter()
        .map(|(name, location)| match location.try_into() {
            Ok(location) => Ok((name, location)),
            Err(_) => bail!(
                "{CONFIG}: `{name}` no es un texto ni {{ url = \"…\", token = \"VARIABLE\" }}"
            ),
        })
        .collect()
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(normalize(text))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("no se pudo leer {}", path.display())),
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, text).with_context(|| format!("no se pudo escribir {}", path.display()))
}

/// Agrega el módulo después de los que ya están.
fn add_module(source: &str, module: &str) -> String {
    let mut end = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        offset += line.len();
        if line.starts_with("pub mod ") && line.trim_end().ends_with(';') {
            end = Some(offset);
        }
    }
    let (before, after) = source.split_at(end.unwrap_or(source.len()));
    let separator = if before.is_empty() || before.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{before}{separator}pub mod {module};\n{after}")
}

/// Lo que hay entre las llaves de `pub fn init`, que cierra en la primera columna.
fn init_body(source: &str) -> Option<Range<usize>> {
    let mut start = None;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        if let Some(start) = start
            && line.trim_end() == "}"
        {
            return Some(start..offset);
        }
        offset += line.len();
        if line.starts_with("pub fn init(") && line.trim_end().ends_with('{') {
            start = Some(offset);
        }
    }
    None
}

fn declares(source: &str, module: &str) -> bool {
    source.lines().any(|line| {
        let line = line.split("//").next().unwrap_or_default();
        let mut words = line.split_whitespace().skip_while(|word| *word != "mod");
        words.next().is_some()
            && words
                .next()
                .is_some_and(|name| name.trim_end_matches([';', '{']) == module)
    })
}

/// Inserta la declaración antes del primer ítem, después de atributos y documentación del crate.
fn insert_module(source: &str, declaration: &str) -> String {
    const ITEMS: [&str; 14] = [
        "#[", "///", "use ", "mod ", "pub ", "pub(", "fn ", "struct ", "enum ", "const ",
        "static ", "type ", "impl", "async ",
    ];
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        if ITEMS.iter().any(|item| line.starts_with(item)) {
            let (before, after) = source.split_at(offset);
            let gap = if line.starts_with("mod ") || line.starts_with("pub mod ") {
                ""
            } else {
                "\n"
            };
            return format!("{before}{declaration}\n{gap}{after}");
        }
        offset += line.len();
    }
    format!("{source}{declaration}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (tempfile::TempDir, Project) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"a\"\n").unwrap();
        fs::write(dir.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        let project = Project::find(&dir.path().join("src")).unwrap();
        (dir, project)
    }

    #[test]
    fn keeps_edited_files_unless_told_to_overwrite() {
        let (_dir, project) = project();
        assert_eq!(
            project.write("base/a.rs", "1\n", false).unwrap(),
            Written::Created
        );
        assert_eq!(
            project.write("base/a.rs", "1\n", false).unwrap(),
            Written::Same
        );
        assert_eq!(
            project.write("base/a.rs", "2\n", false).unwrap(),
            Written::Kept
        );
        assert_eq!(project.read("base/a.rs").unwrap().unwrap(), "1\n");
        assert_eq!(
            project.write("base/a.rs", "2\n", true).unwrap(),
            Written::Replaced
        );
        assert_eq!(project.read("base/a.rs").unwrap().unwrap(), "2\n");
    }

    #[test]
    fn reads_catalogs_in_file_order() {
        let (dir, project) = project();
        assert!(project.catalogs().unwrap().is_empty());
        fs::write(
            dir.path().join(CONFIG),
            "[catalogs]\nz = \"../z\"\na = { url = \"https://a.com\", token = \"A\" }\n",
        )
        .unwrap();
        let catalogs = project.catalogs().unwrap();
        assert_eq!(catalogs[0], ("z".into(), Location::Address("../z".into())));
        assert_eq!(catalogs[1].0, "a");
        assert!(matches!(catalogs[1].1, Location::Web(_)));

        for wrong in ["1", "{ url = \"https://a.com\", tokn = \"A\" }"] {
            fs::write(
                dir.path().join(CONFIG),
                format!("[catalogs]\na = {wrong}\n"),
            )
            .unwrap();
            assert!(project.catalogs().is_err(), "{wrong}");
        }
    }

    #[test]
    fn adds_catalogs_without_touching_the_rest() {
        let (dir, project) = project();
        let path = dir.path().join(CONFIG);
        let new = [("a/ui".to_owned(), Location::Address("github:a/ui".into()))];
        project.add_catalogs(&new).unwrap();
        assert_eq!(project.catalogs().unwrap(), new);

        fs::write(&path, "# Nota\n[catalogs]\nz = \"../z\" # local").unwrap();
        project.add_catalogs(&new).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# Nota\n[catalogs]\nz = \"../z\" # local\n\"a/ui\" = \"github:a/ui\"\n"
        );

        let inline = "catalogs = { z = \"../z\" }\n";
        fs::write(&path, inline).unwrap();
        assert!(project.add_catalogs(&new).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), inline);
    }

    #[test]
    fn remembers_what_is_installed() {
        let (_dir, project) = project();
        assert_eq!(project.lock().unwrap(), Lock::default());
        let mut lock = Lock::default();
        lock.items.insert("ui/a".into(), "acme".into());
        lock.record("ui/a.rs", "1");
        project.set_lock(&lock).unwrap();
        assert_eq!(project.lock().unwrap(), lock);
    }

    #[test]
    fn declares_each_module_once() {
        let (_dir, project) = project();
        for file in ["base/a.rs", "base/b.rs", "a.rs", "a.rs"] {
            project.declare_modules(&[file.into()]).unwrap();
        }
        assert_eq!(
            project.read("mod.rs").unwrap().unwrap(),
            "#![allow(dead_code, unused_imports)]\npub mod base;\npub mod a;\n"
        );
        assert_eq!(
            project.read("base/mod.rs").unwrap().unwrap(),
            "pub mod a;\npub mod b;\n"
        );
    }

    #[test]
    fn a_module_declares_its_own_files() {
        let (_dir, project) = project();
        let files = [
            "base/dock/mod.rs",
            "base/dock/state.rs",
            "base/dock/tabs/bar.rs",
            "base/motion.rs",
            "base/motion/curve.rs",
            "base/a.rs",
        ]
        .map(String::from);
        for file in &files {
            project.write(file, "// catálogo\n", false).unwrap();
        }
        project.declare_modules(&files).unwrap();
        assert_eq!(
            project.read("base/mod.rs").unwrap().unwrap(),
            "pub mod dock;\npub mod motion;\npub mod a;\n"
        );
        for file in ["base/dock/mod.rs", "base/motion.rs"] {
            assert_eq!(project.read(file).unwrap().unwrap(), "// catálogo\n");
        }
        assert_eq!(project.read("base/motion/mod.rs").unwrap(), None);
    }

    #[test]
    fn respects_a_crate_declared_for_its_target() {
        let (dir, project) = project();
        let manifest = "[package]\nname = \"a\"\n[target.'cfg(windows)'.dependencies]\nw = \"1\"\n";
        fs::write(dir.path().join("Cargo.toml"), manifest).unwrap();
        let dependency = Dependency {
            version: "2".into(),
            features: Vec::new(),
            target: Some("cfg(windows)".into()),
        };
        project.add_crate("w", &dependency).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("Cargo.toml")).unwrap(),
            manifest
        );
    }

    #[test]
    fn builds_init_and_keeps_edits() {
        let (dir, project) = project();
        project.declare_modules(&["a.rs".into()]).unwrap();
        assert!(!project.add_inits(&[]).unwrap());
        assert!(project.add_inits(&["a::init(cx);"]).unwrap());
        let path = dir.path().join("src/ui/mod.rs");
        let edited = fs::read_to_string(&path).unwrap().replace(
            "    a::init(cx);",
            "    // a::init(cx);\n    if true {\n    }",
        );
        fs::write(&path, edited).unwrap();

        project.declare_modules(&["b.rs".into()]).unwrap();
        assert!(!project.add_inits(&["b::init(cx);"]).unwrap());
        assert_eq!(
            project.read("mod.rs").unwrap().unwrap(),
            "#![allow(dead_code, unused_imports)]\npub mod a;\npub mod b;\n\n\
             /// Inicializa los componentes. Se llama antes de abrir ventanas.\n\
             pub fn init(cx: &mut gpui::App) {\n    // a::init(cx);\n    if true {\n    }\n    \
             b::init(cx);\n}\n"
        );
        assert!(project.has_init("a::init(cx);").unwrap());
        assert!(!project.has_init("c::init(cx);").unwrap());
    }

    #[test]
    fn does_not_guess_an_unusual_init() {
        let (_dir, project) = project();
        write(&project.ui().join("mod.rs"), "pub(crate) fn init() {}\n").unwrap();
        assert!(project.add_inits(&["a::init(cx);"]).is_err());
    }

    #[test]
    fn treats_crlf_as_unchanged() {
        let (dir, project) = project();
        project.write("a.rs", "1\n2\n", false).unwrap();
        fs::write(dir.path().join("src/ui/a.rs"), "1\r\n2\r\n").unwrap();
        assert_eq!(
            project.write("a.rs", "1\n2\n", false).unwrap(),
            Written::Same
        );
    }

    #[test]
    fn links_ui_once_after_crate_attributes() {
        let (dir, project) = project();
        let main = dir.path().join("src/main.rs");
        fs::write(
            &main,
            "//! Doc\n#![allow(\n    unused\n)]\n\nuse std::fmt;\n",
        )
        .unwrap();
        project.link_ui().unwrap();
        project.link_ui().unwrap();
        assert_eq!(
            fs::read_to_string(main).unwrap(),
            "//! Doc\n#![allow(\n    unused\n)]\n\nmod ui;\n\nuse std::fmt;\n"
        );
    }

    #[test]
    fn recognizes_module_declarations() {
        assert!(declares("pub mod ui;", "ui"));
        assert!(declares("pub(crate) mod ui {", "ui"));
        assert!(!declares("// mod ui;", "ui"));
        assert!(!declares("mod ui_kit;", "ui"));
    }
}
