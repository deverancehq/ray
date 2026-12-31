use ray_compiler as compiler;
use ray_source::{render_json, Diagnostic};
use rayline_project::Incremental;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;

/// Fixes can reveal further fixes; this bounds the rounds.
const ROUNDS: usize = 200;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|a| a == "--json");
    let fix = args.iter().any(|a| a == "--fix");
    let full = args.iter().any(|a| a == "--full");
    let flags = ["--json", "--fix", "--full"];
    let rest: Vec<String> = args.iter().filter(|a| !flags.contains(&a.as_str())).cloned().collect();
    let file = super::file_argument(&rest)?;
    for round in 0.. {
        let mut target = compiler::open(file.as_deref())?;
        // Only projects keep a cache; a lone file is always checked whole.
        let cache = (file.is_none() && !full).then(|| Incremental::plan(&target.root, &mut target.loaded));
        let (_, diagnostics) = compiler::check(&target.loaded);
        if let Some(cache) = &cache {
            cache.save(&failed_modules(&target, &diagnostics));
        }
        let input = &target.loaded.input;
        let skipped =
            input.unchanged.iter().filter(|&&m| Some(input.modules[m].package) != input.library_package).count();
        if fix && round < ROUNDS && apply(&target, &diagnostics)? {
            continue;
        }
        if json {
            println!("{}", render_json(&target.loaded.map, &diagnostics));
        } else if diagnostics.is_empty() {
            if skipped > 0 {
                let input = &target.loaded.input;
                let total = input.modules.iter().filter(|m| Some(m.package) != input.library_package).count();
                println!("no errors ({skipped} of {total} modules unchanged)");
            } else {
                println!("no errors");
            }
        } else {
            compiler::report(&target.loaded.map, &diagnostics);
        }
        return Ok(if diagnostics.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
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
