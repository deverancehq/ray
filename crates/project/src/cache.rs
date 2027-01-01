//! Content-addressed store of downloaded packages.
use crate::Result;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Where downloads and built pieces are kept.
pub fn root() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("RAYLINE_CACHE") {
        return Ok(dir.into());
    }
    let home = std::env::var_os("HOME").ok_or("HOME is not set; set RAYLINE_CACHE")?;
    Ok(PathBuf::from(home).join(".cache/rayline"))
}

/// Files below `directory`, sorted. Links are refused: they could point anywhere.
pub fn files(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries = std::fs::read_dir(&current).map_err(|e| format!("{}: {e}", current.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            // `build/` only at the top: a module may carry that name.
            let output = current == directory && entry.file_name() == "build";
            if output || matches!(entry.file_name().to_str(), Some(".git" | "target")) {
                continue;
            }
            if kind.is_symlink() {
                return Err(format!("{}: packages cannot contain symbolic links", path.display()));
            }
            if kind.is_dir() {
                pending.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

pub fn hash(directory: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    for path in files(directory)? {
        let relative = path.strip_prefix(directory).map_err(|e| e.to_string())?;
        let content = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = relative.to_string_lossy();
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((content.len() as u64).to_le_bytes());
        hasher.update(&content);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Copies the files of `from` into `to`, preserving relative paths, read-only.
pub fn copy(from: &Path, to: &Path) -> Result<()> {
    for path in files(from)? {
        let target = to.join(path.strip_prefix(from).map_err(|e| e.to_string())?);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&path, &target).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut permissions = std::fs::metadata(&target).map_err(|e| e.to_string())?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&target, permissions).map_err(|e| e.to_string())?;
    }
    Ok(())
}
