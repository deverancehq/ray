//! One run of the front end over a project, with what editors need to know.
use crate::text;
use lsp_types::{Location, Url};
use ray_check::index::Index;
use ray_project::{find_root, load_file_with, load_with, resolve, Loaded, Overlay};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::ItemKind;
use std::path::{Path, PathBuf};

pub struct Analysis {
    pub loaded: Loaded,
    pub diagnostics: Vec<Diagnostic>,
    pub index: Index,
    /// The file on disk behind each file of the source map; none for the
    /// pieces the compiler builds, such as documentation examples.
    pub paths: Vec<Option<PathBuf>>,
    /// Directory of the package the analysis was asked about.
    pub root: PathBuf,
}

/// Where the sources of the bundled libraries are written so that an editor
/// can open them.
/// Written once: it is asked for on every analysis.
pub fn library_directory() -> Option<PathBuf> {
    static WRITTEN: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    WRITTEN.get_or_init(write_libraries).clone()
}

fn write_libraries() -> Option<PathBuf> {
    let base = ray_project::cache_directory().ok()?;
    let directory = base.join("libraries").join(env!("CARGO_PKG_VERSION"));
    std::fs::create_dir_all(&directory).ok()?;
    for (name, source) in ray_library::LIBRARIES {
        let file = directory.join(format!("{name}.ray"));
        if std::fs::read_to_string(&file).ok().as_deref() != Some(source) {
            std::fs::write(&file, source).ok()?;
        }
    }
    Some(directory)
}

impl Analysis {
    /// Analyses the project that holds `file`, or the file alone.
    pub fn new(file: &Path, overlay: &Overlay) -> Result<Analysis, String> {
        Analysis::run(file, overlay, false)
    }

    /// Like `new`, but the bodies of other files are left unchecked, so their
    /// diagnostics and uses are missing.
    pub fn focused(file: &Path, overlay: &Overlay) -> Result<Analysis, String> {
        Analysis::run(file, overlay, true)
    }

    fn run(file: &Path, overlay: &Overlay, focus: bool) -> Result<Analysis, String> {
        let directory = file.parent().unwrap_or(Path::new("."));
        let libraries = library_directory();
        // A bundled library opened by itself is not a program: it is read as
        // part of an empty one, which may not change it.
        let bundled = libraries.as_ref().is_some_and(|d| file.starts_with(d));
        let task = |root: &Path| file.parent() == Some(root.join("tasks").as_path());
        let inside = |root: &Path| {
            [ray_project::SOURCE, ray_project::TESTS].iter().any(|d| file.starts_with(root.join(d))) || task(root)
        };
        let (mut loaded, root) = match find_root(directory).filter(|r| inside(r)) {
            _ if bundled => {
                let empty = directory.join("empty").join("main.ray");
                let overlay = Overlay::from([(empty.clone(), String::new())]);
                (load_file_with(&empty, &overlay)?, directory.join("empty"))
            }
            Some(root) => {
                let mut graph = resolve(&root)?;
                graph.entry = task(&root).then(|| file.to_path_buf());
                (load_with(&graph, overlay)?, root)
            }
            None => (load_file_with(file, overlay)?, directory.to_path_buf()),
        };
        let paths: Vec<Option<PathBuf>> = (0..loaded.map.len() as u32)
            .map(|id| {
                let shown = &loaded.map.file(id).path;
                if let Ok(name) = shown.strip_prefix("ray") {
                    return libraries.as_ref().map(|d| d.join(name));
                }
                let absolute = std::env::current_dir().map_or_else(|_| shown.clone(), |d| d.join(shown));
                (absolute.is_file() || overlay.contains_key(&absolute)).then_some(absolute)
            })
            .collect();
        if focus {
            // A module and its test file are checked together.
            let stem = |path: &Path| {
                path.to_string_lossy()
                    .trim_end_matches(".ray")
                    .trim_end_matches(".test")
                    .trim_end_matches(".bench")
                    .to_string()
            };
            let others = loaded.input.modules.iter().enumerate();
            let unchanged =
                others.filter(|(_, m)| paths[m.file as usize].as_deref().map(stem) != Some(stem(file))).map(|(i, _)| i);
            loaded.input.unchanged = unchanged.collect();
        }
        let (mut diagnostics, mut index) = ray_check::analyse(&loaded.input);
        show_conditions(&loaded, &mut index);
        // While something does not parse, its errors matter more.
        let broken: Vec<u32> = loaded.diagnostics.iter().map(|d| d.span.file).collect();
        diagnostics.retain(|d| !broken.contains(&d.span.file));
        diagnostics.extend(loaded.diagnostics.iter().cloned());
        diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
        diagnostics.dedup_by_key(|d| (d.span, d.code));
        Ok(Analysis { loaded, diagnostics, index, paths, root })
    }

    pub fn file(&self, path: &Path) -> Option<u32> {
        self.paths.iter().position(|p| p.as_deref() == Some(path)).map(|i| i as u32)
    }

    pub fn source(&self, file: u32) -> &str {
        &self.loaded.map.file(file).text
    }

    pub fn uri(&self, file: u32) -> Option<Url> {
        Url::from_file_path(self.paths.get(file as usize)?.as_ref()?).ok()
    }

    pub fn range(&self, span: Span) -> lsp_types::Range {
        text::range(self.source(span.file), span.start as usize, span.end as usize)
    }

    pub fn location(&self, span: Span) -> Option<Location> {
        Some(Location { uri: self.uri(span.file)?, range: self.range(span) })
    }

    /// Whether the file belongs to the package being worked on, so that it
    /// may be changed.
    pub fn editable(&self, file: u32) -> bool {
        self.paths.get(file as usize).and_then(|p| p.as_ref()).is_some_and(|p| p.starts_with(&self.root))
    }

    pub fn module_of(&self, file: u32) -> Option<&ray_check::ModuleInput> {
        self.loaded.input.modules.iter().find(|m| m.file == file)
    }
}

/// The checker has no source text: the `where` of a refined type is added here,
/// so that hovering it says what its values hold.
fn show_conditions(loaded: &Loaded, index: &mut Index) {
    for module in &loaded.input.modules {
        for item in &module.ast.items {
            let ItemKind::Type(decl) = &item.kind else { continue };
            let Some(condition) = &decl.condition else { continue };
            let written = loaded.map.snippet(condition.span);
            for symbol in &mut index.symbols {
                if symbol.definition == Some(decl.name_span) && symbol.detail.starts_with("type ") {
                    symbol.detail = format!("{} where {written}", symbol.detail);
                }
            }
        }
    }
}
