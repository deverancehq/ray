//! Manifests, workspaces, dependencies and source loading.
pub mod add;
mod cache;
pub mod catalog;
pub mod edit;
mod fetch;
pub mod fingerprint;
pub mod hooks;
mod incremental;
mod layout;
mod load;
mod lock;
pub mod manifest;
mod resolve;
pub mod test_cache;
pub mod vendor;
pub mod versions;
pub mod workspace;

pub use cache::root as cache_directory;
pub use incremental::{module_hashes, structure_hash, Incremental, ModuleHashes};
pub use layout::{source_of, test_of, SOURCE, TESTS};
pub use load::{companions, load, load_check, load_file, load_file_with, load_with, remember_parses, Loaded, Overlay};
pub use resolve::{resolve, Graph, Package};

use std::path::{Path, PathBuf};

pub const MANIFEST: &str = "rayline.toml";

pub type Result<T> = std::result::Result<T, String>;

pub(crate) fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|e| format!("could not read {}: {e}", path.display()))
}

pub(crate) fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).map_err(|e| format!("could not write {}: {e}", path.display()))
}

/// The closest directory at or above `from` with a manifest.
pub fn find_root(from: &Path) -> Option<PathBuf> {
    let from = from.canonicalize().ok()?;
    from.ancestors().find(|d| d.join(MANIFEST).is_file()).map(Path::to_path_buf)
}

/// The workspace that lists `package`, or `package` itself.
pub fn workspace_root(package: &Path) -> Result<PathBuf> {
    for directory in package.ancestors() {
        let file = directory.join(MANIFEST);
        if !file.is_file() {
            continue;
        }
        let manifest = manifest::Manifest::read(&file)?;
        let Some(workspace) = manifest.workspace else { continue };
        let root = manifest::Manifest { workspace: Some(workspace), ..manifest::Manifest::default() };
        let listed = directory == package || workspace::members(directory, &root)?.iter().any(|m| m == package);
        if listed {
            return Ok(directory.to_path_buf());
        }
    }
    Ok(package.to_path_buf())
}
