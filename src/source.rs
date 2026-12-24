use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context as _, Result, bail};
use tempfile::TempDir;

/// La carpeta de un catálogo. Si se bajó con git, se borra al terminar.
pub struct Source {
    path: PathBuf,
    _clone: Option<TempDir>,
}

impl Source {
    /// Abre `github:dueño/repo`, una dirección de git o una carpeta relativa a `base`.
    /// Las dos primeras admiten `#rama` o `#etiqueta` al final.
    pub fn open(source: &str, base: &Path) -> Result<Self> {
        let (address, reference) = match source.split_once('#') {
            Some((address, reference)) => (address, Some(reference)),
            None => (source, None),
        };
        let url = if let Some(repository) = address.strip_prefix("github:") {
            Some(format!("https://github.com/{repository}.git"))
        } else if ["https://", "ssh://", "file://", "git@"]
            .iter()
            .any(|prefix| address.starts_with(prefix))
        {
            Some(address.to_owned())
        } else {
            None
        };
        match url {
            Some(url) => clone(&url, reference),
            None => {
                let path = base.join(source);
                if !path.is_dir() {
                    bail!("no existe la carpeta {}", path.display());
                }
                Ok(Self { path, _clone: None })
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn clone(url: &str, reference: Option<&str>) -> Result<Source> {
    let folder = tempfile::tempdir()?;
    let mut command = Command::new("git");
    command
        // Sin acceso, falla en lugar de quedarse esperando una contraseña.
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["clone", "--quiet", "--depth", "1"]);
    if let Some(reference) = reference {
        command.arg(format!("--branch={reference}"));
    }
    let status = command
        .arg("--")
        .arg(url)
        .arg(folder.path())
        .status()
        .context("no se pudo ejecutar git")?;
    if !status.success() {
        bail!("no se pudo bajar {url}");
    }
    Ok(Source {
        path: folder.path().to_path_buf(),
        _clone: Some(folder),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(folder: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(folder)
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn clones_a_branch_or_tag() {
        let repository = tempfile::tempdir().unwrap();
        let file = repository.path().join("a");
        git(repository.path(), &["init", "--quiet"]);
        for version in ["1", "2"] {
            std::fs::write(&file, version).unwrap();
            git(repository.path(), &["add", "."]);
            git(repository.path(), &["commit", "--quiet", "-m", version]);
            git(repository.path(), &["tag", &format!("v{version}")]);
        }
        let path = repository.path().to_string_lossy().replace('\\', "/");
        let url = format!("file:///{}", path.trim_start_matches('/'));
        let read = |source: &str| {
            let source = Source::open(source, Path::new("."))?;
            anyhow::Ok(std::fs::read_to_string(source.path().join("a"))?)
        };
        assert_eq!(read(&url).unwrap(), "2");
        assert_eq!(read(&format!("{url}#v1")).unwrap(), "1");
        assert!(read(&format!("{url}#v3")).is_err());
    }
}
