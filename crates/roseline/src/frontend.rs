//! From a directory or file to a checked program.
use rose_hir::Program;
use rose_project::{load, load_file, resolve, Loaded};
use rose_source::Diagnostics;
use std::path::{Path, PathBuf};

pub struct Target {
    /// Where build outputs go.
    pub root: PathBuf,
    pub name: String,
    pub loaded: Loaded,
}

/// `file` is a lone `.rose` program; otherwise the project containing `.`.
pub fn open(file: Option<&Path>) -> Result<Target, String> {
    if let Some(file) = file {
        let root = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
        let name = file.file_stem().map_or("main".into(), |s| s.to_string_lossy().into_owned());
        return Ok(Target { root, name, loaded: load_file(file)? });
    }
    let directory = project()?;
    let graph = resolve(&directory)?;
    let name = graph.packages.iter().find(|p| p.directory == directory).map_or("main".into(), |p| p.name.clone());
    Ok(Target { root: directory, name, loaded: load(&graph)? })
}

pub fn project() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    rose_project::find_root(&cwd).ok_or_else(|| "there is no `roseline.toml` here; create one with `roseline new`".into())
}

pub fn check(loaded: &Loaded) -> (Option<Program>, Diagnostics) {
    if !loaded.diagnostics.is_empty() {
        return (None, loaded.diagnostics.clone());
    }
    rose_check::check(&loaded.input)
}
