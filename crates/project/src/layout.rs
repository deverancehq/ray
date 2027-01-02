//! Where tests live: `tests/` mirrors `source/`, and `tests/<path>.test.ray`
//! tests the module `source/<path>.ray`. Neither name can be changed.
use crate::load::{sources, Overlay};
use crate::{Graph, Loaded, Result};
use ray_check::{BENCHMARK, EXAMPLE};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::ItemKind;
use std::path::{Path, PathBuf};

pub const SOURCE: &str = "source";
pub const TESTS: &str = "tests";
const TEST_END: &str = ".test.ray";

/// The test file of a module, from its path below `source/`. A benchmark file
/// is part of the module, and shares its test file.
pub fn test_of(module: &Path) -> PathBuf {
    let name = module.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(".bench.ray").or_else(|| name.strip_suffix(".ray")).unwrap_or(&name);
    Path::new(TESTS).join(module.with_file_name(format!("{stem}{TEST_END}")))
}

/// The module a test file is for, from its path below `tests/`.
pub fn source_of(test: &Path) -> Option<PathBuf> {
    let stem = test.file_name()?.to_str()?.strip_suffix(TEST_END)?;
    // Only a module has tests, not the companion of one.
    let module = !stem.ends_with(".test") && !stem.ends_with(".bench");
    module.then(|| Path::new(SOURCE).join(test.with_file_name(format!("{stem}.ray"))))
}

/// A file in the wrong place, and what to do about it.
pub(crate) struct Misplaced {
    pub file: PathBuf,
    pub message: String,
}

/// The `.ray` files of a package with the directory each path is relative to.
/// Dependencies give only their code.
pub(crate) fn files(
    package: &Path,
    developed: bool,
    overlay: &Overlay,
    misplaced: &mut Vec<Misplaced>,
) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut found = Vec::new();
    for directory in [SOURCE, TESTS] {
        if directory == TESTS && !developed {
            continue;
        }
        let root = package.join(directory);
        let mut files = Vec::new();
        sources(&root, &mut files)?;
        files.extend(overlay.keys().filter(|f| f.starts_with(&root) && !f.exists()).cloned());
        files.sort();
        for file in files {
            let relative = file.strip_prefix(&root).map_err(|e| e.to_string())?.to_path_buf();
            let name = relative.to_string_lossy().replace('\\', "/");
            let wrong = if directory == SOURCE {
                if !name.ends_with(TEST_END) {
                    None
                } else if developed {
                    let right = shown(&package.join(TESTS).join(&relative));
                    Some(format!("tests do not go in `source/`: move this file to `{right}`"))
                } else {
                    // Not ours to compile.
                    continue;
                }
            } else if !name.ends_with(TEST_END) {
                let right = shown(&file.with_extension("test.ray"));
                Some(format!("every file of `tests/` is `<path>.test.ray`: rename this one to `{right}`"))
            } else {
                match source_of(&relative).map(|source| package.join(source)) {
                    Some(source) if source.is_file() || overlay.contains_key(&source) => None,
                    Some(source) => Some(format!(
                        "this file tests `{}`, which does not exist: create it, or move or delete this file",
                        shown(&source)
                    )),
                    None => Some("this file does not mirror a module of `source/`".to_string()),
                }
            };
            match wrong {
                Some(message) => misplaced.push(Misplaced { file, message }),
                None => found.push((root.clone(), file)),
            }
        }
    }
    Ok(found)
}

/// Paths as messages write them: from where the command runs.
pub(crate) fn shown(path: &Path) -> String {
    let relative = std::env::current_dir().ok().and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_path_buf));
    relative.as_deref().unwrap_or(path).display().to_string()
}

/// Puts what breaks the layout in the checker's input: misplaced files, and
/// tests written outside a test file.
pub(crate) fn report(graph: &Graph, loaded: &mut Loaded, misplaced: Vec<Misplaced>) -> Result<()> {
    for module in &loaded.input.modules {
        let developed = loaded.input.packages[module.package].tests;
        if !developed || module.path.last().is_some_and(|name| name.ends_with(".test")) {
            continue;
        }
        let task = graph.entry.is_some() && module.package == 0 && module.path == ["main"];
        let relative = PathBuf::from(format!("{}.ray", module.path.join("/")));
        let right = shown(&graph.packages[module.package].directory.join(test_of(&relative)));
        let message = if task {
            "a task cannot have tests: test the module of `source/` that it uses".to_string()
        } else {
            format!("tests do not go in `source/`: move this one to `{right}`")
        };
        for item in &module.ast.items {
            let ItemKind::Test(test) = &item.kind else { continue };
            if !test.name.starts_with([EXAMPLE, BENCHMARK]) {
                loaded.input.layout.push(Diagnostic::error("layout", test.name_span, message.clone()));
            }
        }
    }
    for wrong in misplaced {
        let text = std::fs::read_to_string(&wrong.file).unwrap_or_default();
        let id = loaded.map.add(shown(&wrong.file).into(), text);
        loaded.input.layout.push(Diagnostic::error("layout", Span::new(id, 0, 0), wrong.message));
    }
    Ok(())
}
