use ray_compiler as compiler;
use ray_format::{format, Error};
use ray_source::SourceMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let check = args.iter().any(|a| a == "--check");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--check").cloned().collect();
    let files = match super::file_argument(&rest)? {
        Some(file) => vec![file],
        None => project_files()?,
    };
    let mut pending = 0;
    let mut failed = false;
    for file in files {
        let io = |e: std::io::Error| std::format!("{}: {e}", file.display());
        let source = std::fs::read_to_string(&file).map_err(io)?;
        match format(&source) {
            Ok(out) if out == source => {}
            Ok(out) => {
                pending += 1;
                if check {
                    println!("not formatted: {}", file.display());
                } else {
                    std::fs::write(&file, out).map_err(io)?;
                    println!("formatted: {}", file.display());
                }
            }
            Err(Error::Syntax(diagnostics)) => {
                let mut map = SourceMap::default();
                map.add(file.clone(), source);
                compiler::report(&map, &diagnostics);
                failed = true;
            }
            Err(Error::Unsafe) => {
                eprintln!(
                    "error: {} was left untouched: the formatter would have changed the code (Rayline bug)",
                    file.display()
                );
                failed = true;
            }
        }
    }
    Ok(if failed || (check && pending > 0) { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

/// The sources of the package, or of every member at a workspace root.
fn project_files() -> Result<Vec<PathBuf>, String> {
    let root = compiler::project()?;
    let manifest = ray_project::manifest::Manifest::read(&root.join(ray_project::MANIFEST))?;
    let mut directories = vec![root.join("source")];
    let members = ray_project::workspace::members(&root.canonicalize().map_err(|e| e.to_string())?, &manifest)?;
    directories.extend(members.into_iter().map(|m| m.join("source")));
    let mut files = Vec::new();
    for directory in directories {
        walk(&directory, &mut files)?;
    }
    files.sort();
    Ok(files)
}

fn walk(directory: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(directory) else { return Ok(()) };
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            walk(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "ray") {
            out.push(path);
        }
    }
    Ok(())
}
