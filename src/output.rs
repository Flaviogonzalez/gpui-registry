use std::{collections::BTreeMap, time::Duration};

use console::style;
use indicatif::ProgressBar;

use crate::lock::Change;

/// A step in progress, shown until it is dropped. Nothing is shown if stderr is not a terminal.
pub struct Stage {
    bar: ProgressBar,
    text: &'static str,
}

impl Stage {
    /// Still, because a program that asks for a password may write below it.
    pub fn new(text: &'static str) -> Self {
        let bar = ProgressBar::new_spinner().with_message(text);
        bar.tick();
        Self { bar, text }
    }

    pub fn animated(text: &'static str) -> Self {
        let stage = Self::new(text);
        stage.bar.enable_steady_tick(Duration::from_millis(100));
        stage
    }

    pub fn done(self) {
        let text = self.text;
        drop(self);
        success(text);
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.bar.finish_and_clear();
    }
}

pub fn success(text: &str) {
    println!("{} {text}", style("✔").green());
}

pub fn info(text: &str) {
    println!("{} {text}", style("ℹ").blue());
}

/// What `add` did with the files of the project.
#[derive(Default)]
pub struct Report {
    pub created: Vec<String>,
    pub updated: Vec<String>,
    pub replaced: Vec<String>,
    pub kept: BTreeMap<Change, Vec<String>>,
    /// Files that already existed and got a few lines.
    pub edited: Vec<String>,
    pub notes: Vec<String>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
            && [&self.created, &self.updated, &self.replaced, &self.edited]
                .iter()
                .all(|files| files.is_empty())
    }

    pub fn print(&self) {
        let written = [
            ("Created", &self.created),
            ("Updated", &self.updated),
            ("Replaced", &self.replaced),
        ];
        for (label, files) in written {
            if !files.is_empty() {
                success(&format!("{label} {}:", count(files)));
                print_files(files);
            }
        }
        if !self.edited.is_empty() {
            success(&format!("Updated {}", join(&self.edited)));
        }
        for (change, files) in &self.kept {
            let reason = match change {
                Change::Both => "changed in the project and in the catalog",
                Change::Unknown => "different from the catalog",
                Change::Project | Change::Catalog => "changed in the project",
            };
            info(&format!("Kept {}, {reason}:", count(files)));
            print_files(files);
        }
        if self.is_empty() {
            info("No changes");
        }
        for note in &self.notes {
            info(note);
        }
    }
}

fn print_files(files: &[String]) {
    for file in files {
        println!("  - {file}");
    }
}

fn count(files: &[String]) -> String {
    match files.len() {
        1 => "1 file".into(),
        count => format!("{count} files"),
    }
}

fn join(files: &[String]) -> String {
    match files {
        [] => String::new(),
        [file] => file.clone(),
        [files @ .., last] => format!("{} and {last}", files.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_names() {
        let names = ["a", "b", "c"].map(String::from);
        assert_eq!(join(&names[..1]), "a");
        assert_eq!(join(&names[..2]), "a and b");
        assert_eq!(join(&names), "a, b and c");
    }
}
