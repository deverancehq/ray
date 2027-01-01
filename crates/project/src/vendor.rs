//! Copies of the downloaded packages kept with the project, so that it builds
//! even if a repository is gone.
use crate::lock::Lock;
use crate::{cache, resolve, workspace_root, Result};
use std::path::Path;

/// Beside `rayline.lock`.
pub const DIRECTORY: &str = "vendor";

/// Makes `vendor/` hold exactly the packages of the lockfile; how many.
pub fn vendor(directory: &Path) -> Result<usize> {
    let directory = directory.canonicalize().map_err(|e| e.to_string())?;
    let root = workspace_root(&directory)?;
    // Resolving from the root leaves in the lockfile only what is used.
    resolve(&root)?;
    let lock = Lock::read(&root)?;
    let target = root.join(DIRECTORY);
    let store = cache::root()?.join("packages");
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    let mut kept: Vec<&str> = Vec::new();
    for hash in lock.0.values() {
        kept.push(hash);
        let copy = target.join(hash);
        if !copy.is_dir() {
            let partial = target.join(format!(".{hash}"));
            let _ = std::fs::remove_dir_all(&partial);
            cache::copy(&store.join(hash), &partial)?;
            std::fs::rename(&partial, &copy).map_err(|e| e.to_string())?;
        }
        let pointer = copy.with_extension("package");
        if !pointer.is_file() {
            let relative = crate::read(&store.join(hash).with_extension("package"))?;
            crate::write(&pointer, &relative)?;
        }
    }
    // Only what this command made is ever removed.
    for entry in std::fs::read_dir(&target).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let hash = name.strip_suffix(".package").unwrap_or(&name);
        let ours = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit());
        if ours && !kept.contains(&hash) {
            let path = entry.path();
            let removed =
                if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            removed.map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    let mut distinct = kept;
    distinct.sort_unstable();
    distinct.dedup();
    Ok(distinct.len())
}
