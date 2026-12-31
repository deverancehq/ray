use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

fn collect(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    println!("cargo:rerun-if-changed={}", root.join("crates").display());
    println!("cargo:rerun-if-changed={}", root.join("Cargo.toml").display());
    let mut files = Vec::new();
    for crate_dir in std::fs::read_dir(root.join("crates")).into_iter().flatten().flatten() {
        let path = crate_dir.path();
        collect(&path.join("src"), &mut files);
        let manifest = path.join("Cargo.toml");
        if manifest.is_file() {
            files.push(manifest);
        }
        let runtime_c = path.join("c");
        if runtime_c.is_dir() {
            collect(&runtime_c, &mut files);
        }
        let library = path.join("ray");
        if library.is_dir() {
            collect(&library, &mut files);
        }
    }
    files.sort();
    let mut hasher = DefaultHasher::new();
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        if let Ok(bytes) = std::fs::read(path) {
            path.to_string_lossy().hash(&mut hasher);
            bytes.hash(&mut hasher);
        }
    }
    let id = format!("{:016x}", hasher.finish());
    println!("cargo:rustc-env=RAYLINE_BUILD_ID={id}");
}
