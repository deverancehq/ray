//! What a path given to `test` or `bench` stands for in a project.
use ray_project::{source_of, test_of, SOURCE, TESTS};
use std::path::{Path, PathBuf};

pub struct Selection {
    pub root: PathBuf,
    /// The test file or folder whose tests run.
    pub tests: PathBuf,
    /// The module or folder of modules they are for.
    pub source: PathBuf,
}

/// `None` for a file that belongs to no project, which is a program by itself.
pub fn select(path: &Path) -> Result<Option<Selection>, String> {
    let given = path.display();
    let full = path.canonicalize().map_err(|_| format!("`{given}` does not exist"))?;
    let folder = full.is_dir();
    if !folder && full.extension().is_none_or(|e| e != "ray") {
        return Err(format!("`{given}` is not a `.ray` file"));
    }
    let start = if folder { Some(full.as_path()) } else { full.parent() };
    let Some(root) = start.and_then(ray_project::find_root) else {
        return match folder {
            true => Err(format!("`{given}` is not in a project: there is no `rayline.toml` above it")),
            false => Ok(None),
        };
    };
    let relative = full.strip_prefix(&root).map_err(|e| e.to_string())?.to_path_buf();
    let (tests, source) = if relative.as_os_str().is_empty() {
        (root.clone(), root.clone())
    } else if let Ok(module) = relative.strip_prefix(SOURCE) {
        let tests = if folder { Path::new(TESTS).join(module) } else { test_of(module) };
        (root.join(tests), full.clone())
    } else if let Ok(test) = relative.strip_prefix(TESTS) {
        let source = if folder { Some(Path::new(SOURCE).join(test)) } else { source_of(test) };
        // A file that mirrors nothing is reported when the project is read.
        (full.clone(), source.map_or_else(|| full.clone(), |s| root.join(s)))
    } else if folder {
        return Err(format!("`{given}` is not part of `{SOURCE}/` or `{TESTS}/`"));
    } else {
        return Ok(None);
    };
    Ok(Some(Selection { root, tests, source }))
}
