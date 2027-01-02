//! From a directory or file to a checked program.
use ray_hir::Program;
use ray_project::{load, load_file, resolve, Graph, Loaded};
use ray_source::{render_human, Diagnostic, Diagnostics, SourceMap};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

pub struct Target {
    /// Where build outputs go.
    pub root: PathBuf,
    pub name: String,
    /// Content identity of the project before parsing; artifact keys use it.
    pub fingerprint: String,
    pub loaded: Loaded,
}

/// A project whose sources were fingerprinted without parsing them.
pub struct Prepared {
    pub root: PathBuf,
    pub name: String,
    pub fingerprint: String,
    graph: Graph,
}

impl Prepared {
    pub fn output_path(&self, kind: &str) -> PathBuf {
        self.root.join("build").join(kind).join(&self.name)
    }

    pub fn open(self) -> Result<Target, String> {
        let loaded = load(&self.graph)?;
        Ok(Target { root: self.root, name: self.name, fingerprint: self.fingerprint, loaded })
    }

    /// Loads through the check-only AST cache.
    pub fn open_check(self) -> Result<Target, String> {
        let loaded = ray_project::load_check(&self.graph)?;
        Ok(Target { root: self.root, name: self.name, fingerprint: self.fingerprint, loaded })
    }
}

/// Resolves and fingerprints a project without reading or parsing its sources.
pub fn prepare_project() -> Result<Prepared, String> {
    prepare_at(project()?)
}

/// `prepare_project` for the project rooted at `directory`.
pub fn prepare_at(directory: PathBuf) -> Result<Prepared, String> {
    let graph = resolve(&directory)?;
    let name = graph.packages.iter().find(|p| p.directory == directory).map_or("main".into(), |p| p.name.clone());
    let fingerprint = ray_project::fingerprint::project(&graph)?;
    Ok(Prepared { root: directory, name, fingerprint, graph })
}

/// `file` is a lone `.ray` program; otherwise the project containing `.`.
pub fn open(file: Option<&Path>) -> Result<Target, String> {
    crate::profile::time("load", || open_inner(file))
}

fn open_inner(file: Option<&Path>) -> Result<Target, String> {
    if let Some(file) = file {
        let parent = file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let project = ray_project::find_root(parent);
        // The entry of a project is the project: it imports its modules. A test
        // file is only itself inside one.
        if let Some(root) = &project {
            let entry = ["source/main.ray", "source/index.ray"].map(|p| root.join(p));
            let tests = root.join(ray_project::TESTS);
            if file.canonicalize().is_ok_and(|f| entry.contains(&f) || f.starts_with(&tests)) {
                return prepare_at(root.clone())?.open();
            }
        }
        // What is built from a file of a project still goes in its `build/`.
        let root = project.unwrap_or_else(|| parent.to_path_buf());
        let name = file.file_stem().map_or("main".into(), |s| s.to_string_lossy().into_owned());
        let loaded = load_file(file)?;
        let fingerprint = ray_project::fingerprint::loaded(&loaded);
        return Ok(Target { root, name, fingerprint, loaded });
    }
    prepare_project()?.open()
}

pub fn project() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    ray_project::find_root(&cwd).ok_or_else(|| "there is no `rayline.toml` here; create one with `rayline new`".into())
}

/// Diagnostics on standard error, in colour on a terminal unless `NO_COLOR`.
pub fn report(map: &SourceMap, diagnostics: &[Diagnostic]) {
    let colour = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    eprint!("{}", render_human(map, diagnostics, colour));
    let errors = diagnostics.iter().filter(|d| d.severity == ray_source::Severity::Error).count();
    let warnings = diagnostics.iter().filter(|d| d.severity == ray_source::Severity::Warning).count();
    let mut parts = Vec::new();
    if errors > 0 || warnings == 0 {
        parts.push(format!("{errors} error{}", if errors == 1 { "" } else { "s" }));
    }
    if warnings > 0 {
        parts.push(format!("{warnings} warning{}", if warnings == 1 { "" } else { "s" }));
    }
    let fixable = diagnostics.iter().filter(|d| d.fix.as_ref().is_some_and(|f| f.safe)).count();
    let mut summary = parts.join(", ");
    if fixable > 0 {
        summary.push_str(&format!("; `rayline check --fix` solves {fixable}"));
    }
    if let Some(first) = diagnostics.iter().find(|d| d.severity == ray_source::Severity::Error) {
        summary.push_str(&format!("\nfor more about an error: `rayline explain {}`", first.code));
    }
    eprintln!("{summary}");
}

pub fn check(loaded: &Loaded) -> (Option<Program>, Diagnostics) {
    check_with(loaded, false)
}

/// What is wrong with the project, when the program itself is not needed.
pub fn diagnose(loaded: &Loaded, strict: bool) -> Diagnostics {
    crate::profile::time("check", || {
        if !loaded.diagnostics.is_empty() {
            return loaded.diagnostics.clone();
        }
        ray_check::diagnose(&loaded.input, strict, None)
    })
}

/// With `strict`, unused parameters and `_` locals are warnings.
pub fn check_with(loaded: &Loaded, strict: bool) -> (Option<Program>, Diagnostics) {
    crate::profile::time("check", || {
        if !loaded.diagnostics.is_empty() {
            return (None, loaded.diagnostics.clone());
        }
        ray_check::check_with(&loaded.input, strict)
    })
}
