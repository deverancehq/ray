use ray_compiler as compiler;
use ray_format::{format, Error};
use ray_source::SourceMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    let check = args.iter().any(|a| a == "--check");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--check").cloned().collect();
    let files = match super::file_argument(&rest)? {
        Some(file) => vec![file],
        None => project_files()?,
    };
    let mut failed = false;
    let mut changed = Vec::new();
    let mut diagnosed = Vec::new();
    let mut broken = Vec::new();
    for (file, result) in files.iter().zip(format_all(&files)?) {
        let (source, result) = result?;
        match result {
            Ok(out) if out == source => {}
            Ok(out) => {
                if !check {
                    std::fs::write(file, out).map_err(|e| std::format!("{}: {e}", file.display()))?;
                }
                if !json {
                    let state = if check { "not formatted" } else { "formatted" };
                    println!("{state}: {}", file.display());
                }
                changed.push(file.display().to_string());
            }
            Err(Error::Syntax(diagnostics)) => {
                let mut map = SourceMap::default();
                map.add(file.clone(), source);
                if !json {
                    compiler::report(&map, &diagnostics);
                } else if let serde_json::Value::Array(items) = super::diagnostics_json(&map, &diagnostics) {
                    diagnosed.extend(items);
                }
                failed = true;
            }
            Err(Error::Unsafe) => {
                let message = std::format!(
                    "{} was left untouched: the formatter would have changed the code (Rayline bug)",
                    file.display()
                );
                if !json {
                    eprintln!("error: {message}");
                }
                broken.push(message);
                failed = true;
            }
        }
    }
    let ok = !failed && !(check && !changed.is_empty());
    if json {
        let mut answer = serde_json::json!({ "ok": ok, "diagnostics": diagnosed });
        answer[if check { "unformatted" } else { "formatted" }] = serde_json::json!(changed);
        if !broken.is_empty() {
            answer["error"] = serde_json::json!(broken.join("\n"));
        }
        super::emit_json(answer);
    }
    Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

/// A file's source and what formatting it gave, or why it could not be read.
type Formatted = Result<(String, Result<String, Error>), String>;

/// Reads and formats the files on every core; results keep the files' order.
fn format_all(files: &[PathBuf]) -> Result<Vec<Formatted>, String> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(file) = files.get(index) else { return done };
            let result = std::fs::read_to_string(file)
                .map(|source| {
                    let out = format(&source);
                    (source, out)
                })
                .map_err(|e| std::format!("{}: {e}", file.display()));
            done.push((index, result));
        }
    };
    let mut done = std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for _ in 0..ray_runtime::jobs(files.len()) {
            // As deep as the main thread's: the formatter recurses with the code.
            let builder = std::thread::Builder::new().stack_size(crate::STACK);
            workers.push(builder.spawn_scoped(scope, work).map_err(|e| e.to_string())?);
        }
        let mut done = Vec::new();
        for worker in workers {
            done.extend(worker.join().map_err(|_| "the formatter crashed (Rayline bug)".to_string())?);
        }
        Ok::<_, String>(done)
    })?;
    done.sort_by_key(|(index, _)| *index);
    Ok(done.into_iter().map(|(_, result)| result).collect())
}

/// The sources of the package, or of every member at a workspace root.
fn project_files() -> Result<Vec<PathBuf>, String> {
    let root = compiler::project()?;
    let manifest = ray_project::manifest::Manifest::read(&root.join(ray_project::MANIFEST))?;
    let mut directories = vec![root.clone()];
    directories.extend(ray_project::workspace::members(&root.canonicalize().map_err(|e| e.to_string())?, &manifest)?);
    let mut files = Vec::new();
    for directory in directories {
        walk(&directory.join(ray_project::SOURCE), &mut files)?;
        walk(&directory.join(ray_project::TESTS), &mut files)?;
    }
    files.extend(super::task::all_files(&root));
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
