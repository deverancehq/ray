//! The line coverage of `rayline test --coverage`.
use ray_compiler::Target;
use ray_syntax::ast::ItemKind;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The lines of one file, and whether each ran.
type Files = BTreeMap<String, BTreeMap<u32, bool>>;

/// Reads the `ran line path` records the test binary writes, keeping the files
/// in `only` when a single file was asked for.
pub fn read(target: &Target, path: &Path, only: Option<&[PathBuf]>) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut files = Files::new();
    let wanted = |file: &Path| only.is_none_or(|only| file.canonicalize().is_ok_and(|file| only.contains(&file)));
    for record in text.lines() {
        let mut parts = record.splitn(3, ' ');
        let (Some(ran), Some(line), Some(file)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Ok(line) = line.parse() else { continue };
        if !wanted(Path::new(file)) {
            continue;
        }
        *files.entry(file.to_string()).or_default().entry(line).or_default() |= ran == "1";
    }
    uncalled_generics(target, &wanted, &mut files);
    Some(summary(&files))
}

/// Only the instances of a generic function are compiled, so one that no test
/// calls has no line at all: it counts as its declaration, not run.
fn uncalled_generics(target: &Target, wanted: &dyn Fn(&Path) -> bool, files: &mut Files) {
    let (input, map) = (&target.loaded.input, &target.loaded.map);
    for module in input.modules.iter().filter(|m| input.packages[m.package].tests) {
        let path = &map.file(module.file).path;
        let companion = module.path.last().is_some_and(|n| n.ends_with(".test") || n.ends_with(".bench"));
        if companion || !wanted(path) {
            continue;
        }
        for item in &module.ast.items {
            let ItemKind::Function(function) = &item.kind else { continue };
            if function.type_params.is_empty() || function.native {
                continue;
            }
            let first = map.position(item.span).0 as u32;
            let last = map.position(ray_source::Span { start: item.span.end, ..item.span }).0 as u32;
            let lines = files.entry(path.display().to_string()).or_default();
            if lines.range(first..=last).next().is_none() {
                lines.insert(map.position(function.name_span).0 as u32, false);
            }
        }
    }
}

fn percent(covered: usize, lines: usize) -> f64 {
    if lines == 0 {
        return 100.0;
    }
    (covered as f64 * 1000.0 / lines as f64).floor() / 10.0
}

fn summary(files: &Files) -> Value {
    let (mut total, mut hit) = (0, 0);
    let files: Vec<Value> = files
        .iter()
        .map(|(path, lines)| {
            let uncovered: Vec<u32> = lines.iter().filter(|(_, &ran)| !ran).map(|(&line, _)| line).collect();
            let covered = lines.len() - uncovered.len();
            total += lines.len();
            hit += covered;
            json!({
                "path": path,
                "lines": lines.len(),
                "covered": covered,
                "percent": percent(covered, lines.len()),
                "uncovered": uncovered,
            })
        })
        .collect();
    json!({ "lines": total, "covered": hit, "percent": percent(hit, total), "files": files })
}

/// `3, 7-9`: neighbouring lines of the list together.
fn ranges(lines: &[u64]) -> String {
    let mut found: Vec<(u64, u64)> = Vec::new();
    for &line in lines {
        match found.last_mut() {
            Some((_, last)) if *last + 1 == line => *last = line,
            _ => found.push((line, line)),
        }
    }
    let shown = found.iter().map(|&(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") });
    shown.collect::<Vec<_>>().join(", ")
}

pub fn print(coverage: &Value) {
    println!("\ncoverage: {}% ({} of {} lines)", coverage["percent"], coverage["covered"], coverage["lines"]);
    for file in coverage["files"].as_array().into_iter().flatten() {
        let missing: Vec<u64> = file["uncovered"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
        let path = file["path"].as_str().unwrap_or_default();
        let not_run = if missing.is_empty() { String::new() } else { format!("  not run: {}", ranges(&missing)) };
        println!("  {:>5}%  {path}{not_run}", file["percent"]);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_neighbouring_lines() {
        assert_eq!(super::ranges(&[3, 7, 8, 9, 11]), "3, 7-9, 11");
        assert_eq!(super::percent(2, 3), 66.6);
    }
}
