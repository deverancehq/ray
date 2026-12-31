//! Content-addressed cache of final binaries, verified before every hit.
use crate::frontend::Target;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const VERSION: &[u8] = b"rayline-artifact-v2";

fn compiler_identity() -> &'static str {
    ray_source::BUILD_ID
}

fn hash_part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

/// Full content key: compiler, recipe, runtime/clang and every loaded source.
pub fn key(target: &Target, recipe: &str) -> String {
    let mut hash = Sha256::new();
    hash_part(&mut hash, VERSION);
    hash_part(&mut hash, compiler_identity().as_bytes());
    hash_part(&mut hash, recipe.as_bytes());
    hash_part(&mut hash, target.name.as_bytes());
    let input = &target.loaded.input;
    for (index, package) in input.packages.iter().enumerate() {
        hash_part(&mut hash, package.name.as_bytes());
        hash_part(&mut hash, &(index as u64).to_le_bytes());
        if let Some(allow) = &package.allow {
            hash_part(&mut hash, b"allow");
            for entry in allow {
                hash_part(&mut hash, entry.as_bytes());
            }
        }
        for (name, dependency) in &package.dependencies {
            hash_part(&mut hash, name.as_bytes());
            hash_part(&mut hash, &(*dependency as u64).to_le_bytes());
        }
    }
    for module in &input.modules {
        hash_part(&mut hash, &(module.package as u64).to_le_bytes());
        for part in &module.path {
            hash_part(&mut hash, part.as_bytes());
        }
        hash_part(&mut hash, &module.file.to_le_bytes());
    }
    for id in 0..target.loaded.map.len() as u32 {
        let file = target.loaded.map.file(id);
        hash_part(&mut hash, file.path.to_string_lossy().as_bytes());
        hash_part(&mut hash, file.text.as_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn directory(target: &Target) -> PathBuf {
    target.root.join("target/ray/artifacts")
}

fn digest(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let mut hash = Sha256::new();
    hash.update(bytes);
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn disabled() -> bool {
    std::env::var_os("RAYLINE_NO_CACHE").is_some()
}

/// Copies a verified cached binary to `output`; returns true on a hit.
pub fn restore(target: &Target, key: &str, output: &Path) -> bool {
    if disabled() {
        return false;
    }
    let directory = directory(target);
    let binary = directory.join(format!("{key}.bin"));
    let receipt = directory.join(format!("{key}.sha256"));
    let Ok(expected) = std::fs::read_to_string(&receipt) else { return false };
    let expected = expected.trim();
    let Ok(metadata) = std::fs::metadata(&binary) else { return false };
    if !metadata.is_file() || metadata.len() == 0 {
        return false;
    }
    if digest(&binary).as_deref() != Some(expected) {
        return false;
    }
    if let Some(parent) = output.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let partial = output.with_extension(format!("cache.{}", std::process::id()));
    if std::fs::copy(&binary, &partial).is_err() {
        let _ = std::fs::remove_file(&partial);
        return false;
    }
    if std::fs::rename(&partial, output).is_err() {
        let _ = std::fs::remove_file(&partial);
        return false;
    }
    true
}

/// Stores a successfully built binary and its digest receipt atomically.
pub fn store(target: &Target, key: &str, binary: &Path) {
    if disabled() {
        return;
    }
    let directory = directory(target);
    if std::fs::create_dir_all(&directory).is_err() {
        return;
    }
    let Some(checksum) = digest(binary) else { return };
    let destination = directory.join(format!("{key}.bin"));
    let receipt = directory.join(format!("{key}.sha256"));
    let partial = directory.join(format!("{key}.bin.tmp.{}", std::process::id()));
    if std::fs::copy(binary, &partial).is_err() {
        let _ = std::fs::remove_file(&partial);
        return;
    }
    if std::fs::rename(&partial, &destination).is_err() {
        let _ = std::fs::remove_file(&partial);
        return;
    }
    let partial = directory.join(format!("{key}.sha256.tmp.{}", std::process::id()));
    if std::fs::write(&partial, format!("{checksum}\n")).is_ok() {
        let _ = std::fs::rename(&partial, &receipt);
    }
}
