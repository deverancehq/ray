use ray_compiler as compiler;
use ray_project::Incremental;
use ray_source::{Diagnostic, SourceMap};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::ExitCode;

/// Fixes can reveal further fixes; this bounds the rounds.
const ROUNDS: usize = 200;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|a| a == "--json");
    let fix = args.iter().any(|a| a == "--fix");
    let full = args.iter().any(|a| a == "--full");
    let strict = args.iter().any(|a| a == "--strict");
    let flags = ["--json", "--fix", "--full", "--strict"];
    let rest: Vec<String> = args.iter().filter(|a| !flags.contains(&a.as_str())).cloned().collect();
    let file = super::file_argument(&rest)?;
    let no_cache = std::env::var_os("RAYLINE_NO_CACHE").is_some();
    let mut prepared = (file.is_none() && !fix && !no_cache)
        .then(|| compiler::profile::time("load", compiler::prepare_project))
        .transpose()?;
    // Tasks are outside what the project's fingerprint covers.
    if let Some(project) = &mut prepared {
        project.fingerprint += &tasks_stamp(&project.root);
    }
    if let Some(project) = &prepared {
        if !full {
            if let Some(count) = load_state(&project.root, &project.fingerprint, strict) {
                if json {
                    super::emit_json(serde_json::json!({"ok": true, "diagnostics": []}));
                } else {
                    println!("no errors ({count} of {count} modules unchanged)");
                }
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
    for round in 0.. {
        let mut target = match prepared.take() {
            Some(project) if file.is_none() && !full && !strict => {
                compiler::profile::time("load", || project.open_check())?
            }
            Some(project) => compiler::profile::time("load", || project.open())?,
            None => compiler::open(file.as_deref())?,
        };
        // Only projects keep a cache; a lone file is always checked whole.
        let mut cache = (file.is_none() && !full && !strict)
            .then(|| compiler::profile::time("incremental", || Incremental::plan(&target.root, &mut target.loaded)));
        if cache.is_some()
            && target.loaded.slim.iter().enumerate().any(|(index, slim)| {
                *slim && index < target.loaded.input.modules.len() && !target.loaded.input.unchanged.contains(&index)
            })
        {
            target = compiler::open(None)?;
            cache =
                Some(compiler::profile::time("incremental", || Incremental::plan(&target.root, &mut target.loaded)));
        }
        let diagnostics = compiler::diagnose(&target.loaded, strict);
        let tasks = match file {
            Some(_) => Vec::new(),
            None => check_tasks(&target, &diagnostics, strict)?,
        };
        // Syntax errors stop the checker before any module has passed.
        if let Some(cache) = cache.as_ref().filter(|_| target.loaded.diagnostics.is_empty()) {
            cache.save(&failed_modules(&target, &diagnostics));
        }
        let input = &target.loaded.input;
        let skipped =
            input.unchanged.iter().filter(|&&m| Some(input.modules[m].package) != input.library_package).count();
        let total = input.modules.iter().filter(|m| Some(m.package) != input.library_package).count();
        let clean = diagnostics.is_empty() && tasks.iter().all(|(_, found)| found.is_empty());
        if clean && file.is_none() && !fix && !no_cache {
            // A prepared target already carries the stamp.
            let stamp = tasks_stamp(&target.root);
            let mut fingerprint = target.fingerprint.clone();
            if !fingerprint.ends_with(&stamp) {
                fingerprint += &stamp;
            }
            save_state(&target.root, &fingerprint, strict, total);
        }
        if fix && round < ROUNDS {
            let mut changed = apply(&target.loaded.map, &diagnostics)?;
            for (map, diagnostics) in &tasks {
                changed |= apply(map, diagnostics)?;
            }
            if changed {
                continue;
            }
        }
        let all = || {
            std::iter::once((&target.loaded.map, &diagnostics))
                .chain(tasks.iter().map(|(map, diagnostics)| (map, diagnostics)))
                .filter(|(_, diagnostics)| !diagnostics.is_empty())
        };
        let errors = all().flat_map(|(_, d)| d).filter(|d| d.severity == ray_source::Severity::Error).count();
        if json {
            let items: Vec<serde_json::Value> = all()
                .flat_map(|(map, diagnostics)| match super::diagnostics_json(map, diagnostics) {
                    serde_json::Value::Array(items) => items,
                    _ => Vec::new(),
                })
                .collect();
            super::emit_json(serde_json::json!({
                "ok": errors == 0,
                "diagnostics": items,
            }));
        } else if clean {
            if skipped > 0 {
                println!("no errors ({skipped} of {total} modules unchanged)");
            } else {
                println!("no errors");
            }
        } else {
            for (map, diagnostics) in all() {
                compiler::report(map, diagnostics);
            }
        }
        return Ok(if errors == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    Ok(ExitCode::FAILURE)
}

/// Changes with any task file, and is empty without tasks.
fn tasks_stamp(root: &std::path::Path) -> String {
    let files = super::task::all_files(root);
    if files.is_empty() {
        return String::new();
    }
    let mut hasher = DefaultHasher::new();
    for file in files {
        (&file, std::fs::read(&file).ok()).hash(&mut hasher);
    }
    format!("+tasks:{:016x}", hasher.finish())
}

/// What each task adds to what the project already reports. A task is its own
/// program: it is checked with the project's modules and in place of `main`.
fn check_tasks(
    target: &compiler::Target,
    known: &[Diagnostic],
    strict: bool,
) -> Result<Vec<(SourceMap, Vec<Diagnostic>)>, String> {
    let files = super::task::all_files(&target.root);
    let place = |map: &SourceMap, d: &Diagnostic| (map.file(d.span.file).path.clone(), d.span.start, d.message.clone());
    let mut seen: HashSet<_> = known.iter().map(|d| place(&target.loaded.map, d)).collect();
    let mut found = Vec::new();
    for file in files {
        // The package that has the task, which need not be the one checked.
        let package = file.parent().and_then(std::path::Path::parent).unwrap_or(&target.root);
        let mut graph = ray_project::resolve(package)?;
        graph.entry = Some(file.clone());
        let loaded = ray_project::load(&graph)?;
        let mut diagnostics = compiler::diagnose(&loaded, strict);
        // Outside the task only new errors count: what `main` alone uses looks
        // unused from here.
        diagnostics.retain(|d| {
            let own = loaded.map.file(d.span.file).path == file;
            (own || d.severity == ray_source::Severity::Error) && seen.insert(place(&loaded.map, d))
        });
        found.push((loaded.map, diagnostics));
    }
    Ok(found)
}

/// Modules with diagnostics. One outside any module file spoils them all.
fn failed_modules(target: &compiler::Target, diagnostics: &[Diagnostic]) -> HashSet<usize> {
    let modules = &target.loaded.input.modules;
    let mut failed = HashSet::new();
    for diagnostic in diagnostics {
        match modules.iter().position(|m| m.file == diagnostic.span.file) {
            Some(index) => {
                failed.insert(index);
            }
            None => return (0..modules.len()).collect(),
        }
    }
    failed
}

/// Applies the non-overlapping fixes of files that exist on disk.
fn apply(map: &SourceMap, diagnostics: &[Diagnostic]) -> Result<bool, String> {
    let mut files: BTreeMap<u32, Vec<(u32, u32, &str)>> = BTreeMap::new();
    for fix in diagnostics.iter().filter_map(|d| d.fix.as_ref()).filter(|f| f.safe) {
        files.entry(fix.span.file).or_default().push((fix.span.start, fix.span.end, &fix.replacement));
    }
    let mut changed = false;
    for (id, mut fixes) in files {
        let source = map.file(id);
        let path: PathBuf = source.path.clone();
        if !path.is_file() {
            continue;
        }
        fixes.sort();
        fixes.dedup();
        let mut text = source.text.clone();
        let mut limit = u32::MAX;
        for (start, end, replacement) in fixes.into_iter().rev() {
            if end > limit {
                continue;
            }
            text.replace_range(start as usize..end as usize, replacement);
            limit = start;
            changed = true;
        }
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(changed)
}

const STATE_VERSION: &str = "# rayline-check-state-v1";

fn state_path(root: &std::path::Path) -> PathBuf {
    root.join("build/check-state")
}

fn load_state(root: &std::path::Path, fingerprint: &str, strict: bool) -> Option<usize> {
    let text = std::fs::read_to_string(state_path(root)).ok()?;
    let mut lines = text.lines();
    if lines.next()? != STATE_VERSION || lines.next()? != fingerprint {
        return None;
    }
    let strict_line = lines.next()?;
    if strict_line != format!("strict={}", strict as u8) {
        return None;
    }
    lines.next()?.strip_prefix("count=")?.parse().ok()
}

fn save_state(root: &std::path::Path, fingerprint: &str, strict: bool, count: usize) {
    let path = state_path(root);
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let text = format!("{STATE_VERSION}\n{fingerprint}\nstrict={}\ncount={count}\n", strict as u8);
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&temporary, text).is_ok() && std::fs::rename(&temporary, &path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}
