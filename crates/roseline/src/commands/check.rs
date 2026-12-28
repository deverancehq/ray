use crate::frontend;
use rose_source::{render_human, render_json, Diagnostic};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

/// Fixes can reveal further fixes; this bounds the rounds.
const ROUNDS: usize = 200;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let json = args.iter().any(|a| a == "--json");
    let fix = args.iter().any(|a| a == "--fix");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--json" && *a != "--fix").cloned().collect();
    let file = super::file_argument(&rest)?;
    for round in 0.. {
        let target = frontend::open(file.as_deref())?;
        let (_, diagnostics) = frontend::check(&target.loaded);
        if fix && round < ROUNDS && apply(&target, &diagnostics)? {
            continue;
        }
        if json {
            println!("{}", render_json(&target.loaded.map, &diagnostics));
        } else if diagnostics.is_empty() {
            println!("sin errores");
        } else {
            eprint!("{}", render_human(&target.loaded.map, &diagnostics));
            eprintln!("{} errores", diagnostics.len());
        }
        return Ok(if diagnostics.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    Ok(ExitCode::FAILURE)
}

/// Applies the non-overlapping fixes of files that exist on disk.
fn apply(target: &frontend::Target, diagnostics: &[Diagnostic]) -> Result<bool, String> {
    let mut files: BTreeMap<u32, Vec<(u32, u32, &str)>> = BTreeMap::new();
    for fix in diagnostics.iter().filter_map(|d| d.fix.as_ref()) {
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
