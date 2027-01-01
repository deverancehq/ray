//! `rayline clean`: removes what builds left in the project. Everything there
//! is rebuilt when needed; downloads and `~/.cache/rayline` are not touched.
use ray_compiler as compiler;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if !args.is_empty() {
        return Err("usage: rayline clean".into());
    }
    let root = compiler::project()?;
    let manifest = ray_project::manifest::Manifest::read(&root.join(ray_project::MANIFEST))?;
    let mut directories = vec![root.clone()];
    directories.extend(ray_project::workspace::members(&root.canonicalize().map_err(|e| e.to_string())?, &manifest)?);
    let mut outputs = Vec::new();
    for directory in &directories {
        find(directory, &mut outputs)?;
    }
    outputs.sort();
    outputs.dedup();
    for output in &outputs {
        for name in OURS {
            let path = output.join(name);
            let removed = match path.symlink_metadata() {
                Ok(found) if found.is_dir() => std::fs::remove_dir_all(&path),
                Ok(_) => std::fs::remove_file(&path),
                Err(_) => continue,
            };
            removed.map_err(|e| format!("could not remove {}: {e}", path.display()))?;
        }
        // `build/` may hold what other tools built: it goes only when empty.
        let _ = std::fs::remove_dir(output);
        println!("removed {}", output.strip_prefix(&root).unwrap_or(output).display());
    }
    if outputs.is_empty() {
        println!("nothing to clean");
    }
    Ok(ExitCode::SUCCESS)
}

/// What Rayline writes in `build/`.
const OURS: [&str; 16] = [
    "debug",
    "tasks",
    "release",
    "test",
    "bench",
    "coverage",
    "profile",
    "artifacts",
    "manifests",
    "source-stat",
    "interface-cache",
    "parse-cache",
    "check-cache",
    "check-state",
    "test-cache",
    "test-state",
];

/// Only Rayline writes these: a `build/` with none is another tool's.
const MARKS: [&str; 6] = ["artifacts", "parse-cache", "interface-cache", "source-stat", "check-state", "test-state"];

/// Every `build/` of ours under `directory`: the project's, and those a lone
/// file left beside itself. Links are not followed.
fn find(directory: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let io = |e: std::io::Error| format!("could not read {}: {e}", directory.display());
    for entry in std::fs::read_dir(directory).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !entry.file_type().map_err(io)?.is_dir() || name.starts_with('.') || name == "node_modules" {
            continue;
        }
        let path = entry.path();
        // A module may be called `build`: sources are never removed.
        if name == "build" && MARKS.iter().any(|mark| path.join(mark).exists()) && !holds_sources(&path) {
            out.push(path);
            continue;
        }
        find(&path, out)?;
    }
    Ok(())
}

fn holds_sources(directory: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(directory) else { return true };
    entries.into_iter().any(|entry| {
        let Ok(entry) = entry else { return true };
        let path = entry.path();
        path.extension().is_some_and(|e| e == "ray") && path.is_file()
            || entry.file_type().is_ok_and(|t| t.is_dir()) && holds_sources(&path)
    })
}
