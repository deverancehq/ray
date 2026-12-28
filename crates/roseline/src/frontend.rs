//! From a directory or file to a checked program.
use rose_hir::Program;
use rose_project::{load, load_file, resolve, Loaded};
use rose_source::{render_human, Diagnostic, Diagnostics, SourceMap};
use std::io::IsTerminal;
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
    rose_project::find_root(&cwd)
        .ok_or_else(|| "there is no `roseline.toml` here; create one with `roseline new`".into())
}

/// Diagnostics on standard error, in colour on a terminal unless `NO_COLOR`.
pub fn report(map: &SourceMap, diagnostics: &[Diagnostic]) {
    let colour = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    eprint!("{}", render_human(map, diagnostics, colour));
    let count = diagnostics.len();
    let fixable = diagnostics.iter().filter(|d| d.fix.as_ref().is_some_and(|f| f.safe)).count();
    let mut summary = format!("{count} error{}", if count == 1 { "" } else { "s" });
    if fixable > 0 {
        summary.push_str(&format!("; `roseline check --fix` solves {fixable}"));
    }
    if let Some(first) = diagnostics.first() {
        summary.push_str(&format!("\nfor more about an error: `roseline explain {}`", first.code));
    }
    eprintln!("{summary}");
}

pub fn check(loaded: &Loaded) -> (Option<Program>, Diagnostics) {
    if !loaded.diagnostics.is_empty() {
        return (None, loaded.diagnostics.clone());
    }
    rose_check::check(&loaded.input)
}
