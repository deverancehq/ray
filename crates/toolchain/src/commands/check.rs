use ray_compiler as compiler;
use ray_project::Incremental;
use ray_source::{render_json, Diagnostic};
use std::collections::{BTreeMap, HashSet};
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
        let (_, diagnostics) = compiler::check_with(&target.loaded, strict);
        if let Some(cache) = &cache {
            cache.save(&failed_modules(&target, &diagnostics));
        }
        let input = &target.loaded.input;
        let skipped =
            input.unchanged.iter().filter(|&&m| Some(input.modules[m].package) != input.library_package).count();
        let total = input.modules.iter().filter(|m| Some(m.package) != input.library_package).count();
        if diagnostics.is_empty() && file.is_none() && !fix && !no_cache {
            save_state(&target.root, &target.fingerprint, strict, total);
        }
        if fix && round < ROUNDS && apply(&target, &diagnostics)? {
            continue;
        }
        let errors = diagnostics.iter().filter(|d| d.severity == ray_source::Severity::Error).count();
        if json {
            let items: serde_json::Value = serde_json::from_str(&render_json(&target.loaded.map, &diagnostics))
                .unwrap_or_else(|_| serde_json::json!([]));
            super::emit_json(serde_json::json!({
                "ok": errors == 0,
                "diagnostics": items,
            }));
        } else if diagnostics.is_empty() {
            if skipped > 0 {
                println!("no errors ({skipped} of {total} modules unchanged)");
            } else {
                println!("no errors");
            }
        } else {
            compiler::report(&target.loaded.map, &diagnostics);
        }
        return Ok(if errors == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    Ok(ExitCode::FAILURE)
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
fn apply(target: &compiler::Target, diagnostics: &[Diagnostic]) -> Result<bool, String> {
    let mut files: BTreeMap<u32, Vec<(u32, u32, &str)>> = BTreeMap::new();
    for fix in diagnostics.iter().filter_map(|d| d.fix.as_ref()).filter(|f| f.safe) {
        files.entry(fix.span.file).or_default().push((fix.span.start, fix.span.end, &fix.replacement));
    }
    let mut changed = false;
    for (id, mut fixes) in files {
        let source = target.loaded.map.file(id);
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
    root.join("target/ray/check-state")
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
