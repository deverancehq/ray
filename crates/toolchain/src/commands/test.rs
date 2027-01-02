use super::selection::{select, Selection};
use ray_compiler::{compile, open, Entry, Profile};
use ray_project::test_cache::{self, TestInfo};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

struct Options {
    json: bool,
    all: bool,
    no_cache: bool,
    coverage: bool,
    only: Vec<String>,
    file: Option<PathBuf>,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut options =
        Options { json: false, all: false, no_cache: false, coverage: false, only: Vec::new(), file: None };
    let mut files = Vec::new();
    let mut at = 0;
    while at < args.len() {
        match args[at].as_str() {
            "--json" => options.json = true,
            "--all" | "--all-reaching" => options.all = true,
            "--no-cache" => options.no_cache = true,
            // Every test has to run to say which lines it reaches.
            "--coverage" => {
                options.coverage = true;
                options.all = true;
                options.no_cache = true;
            }
            // Other generated values; the test binary reads it, and a verdict
            // of one seed says nothing about another.
            "--seed" => {
                let seed = args.get(at + 1).filter(|s| s.parse::<u64>().is_ok());
                let Some(seed) = seed else { return Err("`--seed` needs a number".into()) };
                std::env::set_var("RAY_TEST_SEED", seed);
                options.no_cache = true;
                at += 1;
            }
            // Read by the test binary; 0 is no limit.
            "--timeout" => {
                let seconds = args.get(at + 1).filter(|s| s.parse::<u32>().is_ok());
                let Some(seconds) = seconds else { return Err("`--timeout` needs a number of seconds".into()) };
                std::env::set_var("RAY_TEST_TIMEOUT", seconds);
                at += 1;
            }
            "--only" => {
                let Some(name) = args.get(at + 1) else {
                    return Err("`--only` needs the name of a test; usage: `rayline test --only <name>`".into());
                };
                options.only.push(name.clone());
                at += 1;
            }
            other => files.push(other.to_string()),
        }
        at += 1;
    }
    match files.as_slice() {
        [] => {}
        [file] if !file.starts_with('-') => options.file = Some(PathBuf::from(file)),
        _ => return Err(format!("unknown arguments: {}", files.join(" "))),
    }
    Ok(options)
}

#[derive(Default)]
struct Scratch {
    filter: Option<PathBuf>,
    results: Option<PathBuf>,
    report: Option<PathBuf>,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for path in [&self.filter, &self.results, &self.report].into_iter().flatten() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) fn scratch_path(binary: &Path, suffix: &str) -> PathBuf {
    let name = binary.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "tests".into());
    binary.with_file_name(format!("{name}.{suffix}.{}", std::process::id()))
}

pub(super) fn write_filter(path: &Path, names: &[&str]) -> Result<(), String> {
    let count = u32::try_from(names.len()).map_err(|_| "too many tests for the filter".to_string())?;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&count.to_le_bytes());
    for name in names {
        let text = name.as_bytes();
        let len = u32::try_from(text.len()).map_err(|_| format!("test name is too long for the filter: {name}"))?;
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(text);
    }
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_results(path: &Path) -> Vec<(String, String, String)> {
    let mut results = Vec::new();
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            if let Ok(value) = serde_json::from_str::<Value>(line) {
                results.push((
                    value["name"].as_str().unwrap_or("").to_string(),
                    value["status"].as_str().unwrap_or("failed").to_string(),
                    value["message"].as_str().unwrap_or("").to_string(),
                ));
            }
        }
    }
    results
}

fn test_statuses(
    considered: &[&TestInfo],
    cached: &[bool],
    results: &[(String, String, String)],
) -> Vec<(String, String, String)> {
    let mut statuses = Vec::with_capacity(considered.len());
    let mut results = results.iter();
    for (info, &is_cached) in considered.iter().zip(cached) {
        if is_cached {
            statuses.push((info.name.clone(), "cached".into(), String::new()));
        } else if let Some((_, status, message)) = results.next() {
            statuses.push((info.name.clone(), status.clone(), message.clone()));
        } else {
            statuses.push((info.name.clone(), "failed".into(), "test did not report a result".into()));
        }
    }
    statuses
}

fn update_verdicts(
    root: &Path,
    considered: &[&TestInfo],
    cached: &[bool],
    statuses: &[(String, String, String)],
    verdicts: &mut BTreeSet<String>,
) {
    for ((info, &is_cached), (_, status, _)) in considered.iter().zip(cached).zip(statuses) {
        if is_cached {
            continue;
        }
        if status == "passed" {
            if info.pure {
                verdicts.insert(info.key.clone());
            }
        } else {
            verdicts.remove(&info.key);
        }
    }
    let _ = test_cache::save_verdicts(root, verdicts);
}

fn cached_names(considered: &[&TestInfo], cached: &[bool]) -> Vec<String> {
    considered.iter().zip(cached).filter(|(_, &is_cached)| is_cached).map(|(info, _)| info.name.clone()).collect()
}

/// Adds cached lines before the runtime summary without changing anything else.
fn cached_line(name: &str) -> String {
    let ok = if std::env::var_os("RAY_TEST_COLOR").is_some() { "\x1b[32mok\x1b[0m" } else { "ok" };
    format!("{ok}     {name} (cached)\n")
}

fn merge_human(output: &str, cached: &[String]) -> String {
    if cached.is_empty() {
        return output.to_string();
    }
    let trimmed = output.strip_suffix('\n').unwrap_or(output);
    let Some(at) = trimmed.rfind('\n') else {
        let mut merged = String::new();
        for name in cached {
            merged.push_str(&cached_line(name));
        }
        merged.push('\n');
        merged.push_str(&format!("{trimmed}, {} cached\n", cached.len()));
        return merged;
    };
    let before = &trimmed[..at];
    let summary = &trimmed[at + 1..];
    let summary = match summary.strip_suffix(" failed") {
        Some(rest) => format!("{rest} failed, {} cached", cached.len()),
        None => format!("{summary}, {} cached", cached.len()),
    };
    let mut merged = String::new();
    merged.push_str(before);
    for name in cached {
        merged.push_str(&cached_line(name));
    }
    merged.push('\n');
    merged.push_str(&summary);
    merged.push('\n');
    merged
}

/// `--only` names a test, or a suite for all of it.
pub(super) fn selects(wanted: &str, name: &str) -> bool {
    name.strip_prefix(wanted).is_some_and(|rest| rest.is_empty() || rest.starts_with(": "))
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let options = parse(args)?;
    let recipe = test_cache::recipe();
    // Read by the test binary, and by the lines added for cached tests.
    let colour = !options.json && std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    if colour {
        std::env::set_var("RAY_TEST_COLOR", "1");
    } else {
        std::env::remove_var("RAY_TEST_COLOR");
    }
    let no_cache = options.no_cache || std::env::var_os("RAYLINE_NO_CACHE").is_some();
    let mut prepared = None;
    if options.file.is_none() && options.only.is_empty() && !options.all && !no_cache {
        let project = ray_compiler::profile::time("load", ray_compiler::prepare_project)?;
        if let Some(names) = test_cache::load_snapshot(&project.root, &project.fingerprint, &recipe) {
            if options.json {
                let tests: Vec<Value> =
                    names.iter().map(|name| json!({"name": name, "status": "cached", "message": ""})).collect();
                super::emit_json(json!({
                    "ok": true,
                    "diagnostics": [],
                    "tests": tests,
                    "output": "",
                    "executed": 0,
                    "cached": names.len(),
                }));
            } else {
                let mut output = String::new();
                for name in &names {
                    output.push_str(&format!("ok     {name} (cached)\n"));
                }
                output.push('\n');
                output.push_str(&format!("0 passed, 0 failed, {} cached\n", names.len()));
                print!("{output}");
            }
            return Ok(ExitCode::SUCCESS);
        }
        prepared = Some(project);
    }
    // A path of a project is built with it, and only its tests run.
    let inside = match &options.file {
        Some(path) => select(path)?,
        None => None,
    };
    if let Some(selection) = &inside {
        prepared = Some(ray_compiler::prepare_at(selection.root.clone())?);
    }
    let target = match prepared {
        Some(project) => ray_compiler::profile::time("load", || project.open())?,
        None => open(options.file.as_deref())?,
    };
    // Cached verdicts must not hide a file or a test out of its place.
    if !target.loaded.input.layout.is_empty() {
        let (_, diagnostics) = ray_compiler::check_with(&target.loaded, false);
        if options.json {
            super::emit_json(json!({
                "ok": false,
                "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
                "tests": [],
                "output": "",
            }));
        } else {
            ray_compiler::report(&target.loaded.map, &diagnostics);
        }
        return Ok(ExitCode::FAILURE);
    }
    let binary = super::output_path(&target, "test");
    let infos = test_cache::test_infos(&target.loaded, &recipe);

    let only: Option<BTreeSet<String>> = if options.only.is_empty() {
        None
    } else {
        for name in &options.only {
            if !infos.iter().any(|info| selects(name, &info.name)) {
                let message = format!("there is no test \"{name}\"");
                if options.json {
                    super::emit_json(json!({
                        "ok": false,
                        "diagnostics": [],
                        "tests": [],
                        "output": "",
                        "error": message,
                    }));
                    return Ok(ExitCode::FAILURE);
                }
                return Err(message);
            }
        }
        Some(options.only.iter().cloned().collect())
    };

    let wanted = |info: &TestInfo| {
        let Some(selection) = &inside else { return true };
        let file = target.loaded.input.modules[info.module].file;
        target.loaded.map.file(file).path.canonicalize().is_ok_and(|path| path.starts_with(&selection.tests))
    };
    let considered: Vec<&TestInfo> = infos
        .iter()
        .filter(|info| wanted(info))
        .filter(|info| only.as_ref().is_none_or(|names| names.iter().any(|n| selects(n, &info.name))))
        .collect();
    let mut verdicts = if no_cache { BTreeSet::new() } else { test_cache::load_verdicts(&target.root) };
    let use_cache = !no_cache && !options.all && only.is_none();
    let cached: Vec<bool> =
        considered.iter().map(|info| use_cache && info.pure && verdicts.contains(&info.key)).collect();
    let cached_names = cached_names(&considered, &cached);
    let executed: Vec<&TestInfo> =
        considered.iter().zip(&cached).filter(|(_, &is_cached)| !is_cached).map(|(info, _)| *info).collect();
    let all_tests_executed = !infos.is_empty() && executed.len() == infos.len();

    if options.coverage {
        let only = inside.as_ref().map(|selection| selection.source.as_path());
        let names: Vec<&str> = executed.iter().map(|info| info.name.as_str()).collect();
        return covered(&target, &names, all_tests_executed, only, options.json);
    }

    if executed.is_empty() {
        if considered.is_empty() {
            let (program, diagnostics) = ray_compiler::check_with(&target.loaded, false);
            if program.is_none() || super::has_errors(&diagnostics) {
                if options.json {
                    super::emit_json(json!({
                        "ok": false,
                        "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
                        "tests": [],
                        "output": "",
                    }));
                } else {
                    ray_compiler::report(&target.loaded.map, &diagnostics);
                }
                return Ok(ExitCode::FAILURE);
            }
            // Asking for tests that are not there is a mistake, not a pass.
            if let Some(path) = &options.file {
                let mut message = format!("there are no tests for `{}`", path.display());
                if let Some(Selection { root, tests, .. }) = &inside {
                    let expected = tests.strip_prefix(root).unwrap_or(tests);
                    if !expected.as_os_str().is_empty() {
                        message.push_str(&format!(": they go in `{}`", expected.display()));
                    }
                }
                if options.json {
                    super::emit_json(json!({
                        "ok": false,
                        "diagnostics": [],
                        "tests": [],
                        "output": "",
                        "error": message,
                    }));
                    return Ok(ExitCode::FAILURE);
                }
                return Err(message);
            }
        }
        if !no_cache {
            let _ = test_cache::save_verdicts(&target.root, &verdicts);
            if options.file.is_none()
                && options.only.is_empty()
                && !considered.is_empty()
                && considered.iter().all(|info| info.pure)
            {
                let names: Vec<String> = considered.iter().map(|info| info.name.clone()).collect();
                test_cache::save_snapshot(&target.root, &target.fingerprint, &recipe, &names);
            }
        }
        if options.json {
            let tests: Vec<Value> =
                considered.iter().map(|info| json!({"name": info.name, "status": "cached", "message": ""})).collect();
            super::emit_json(json!({
                "ok": true,
                "diagnostics": [],
                "tests": tests,
                "output": "",
                "executed": 0,
                "cached": considered.len(),
            }));
        } else {
            print!("{}", merge_human("\n0 passed, 0 failed\n", &cached_names));
        }
        return Ok(ExitCode::SUCCESS);
    }

    if options.json {
        let cached_artifact =
            ray_compiler::restore_artifact(&target, Entry::Tests, Profile::Debug, &binary, None, false)?;
        if !cached_artifact {
            let (program, diagnostics) = ray_compiler::check_with(&target.loaded, false);
            if program.is_none() || super::has_errors(&diagnostics) {
                super::emit_json(json!({
                    "ok": false,
                    "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
                    "tests": [],
                    "output": "",
                }));
                return Ok(ExitCode::FAILURE);
            }
            match compile(&target, Entry::Tests, Profile::Debug, &binary, None) {
                Ok(true) => {}
                Ok(false) => {
                    super::emit_json(json!({
                        "ok": false,
                        "diagnostics": [],
                        "tests": [],
                        "output": "",
                    }));
                    return Ok(ExitCode::FAILURE);
                }
                Err(message) => {
                    super::emit_json(json!({
                        "ok": false,
                        "diagnostics": [],
                        "tests": [],
                        "output": "",
                        "error": message,
                    }));
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        let mut scratch = Scratch::default();
        let report = scratch_path(&binary, "report.jsonl");
        let _ = std::fs::remove_file(&report);
        scratch.report = Some(report.clone());
        let filter = if all_tests_executed {
            None
        } else {
            let path = scratch_path(&binary, "filter.bin");
            let names: Vec<&str> = executed.iter().map(|info| info.name.as_str()).collect();
            write_filter(&path, &names)?;
            scratch.filter = Some(path.clone());
            Some(path)
        };
        let mut command = Command::new(&binary);
        command.env("RAY_TEST_REPORT", &report);
        if let Some(path) = &filter {
            command.env("RAY_TEST_FILTER_FILE", path);
        }
        let output = command.output().map_err(|e| format!("{}: {e}", binary.display()))?;
        let results = read_results(&report);
        let statuses = test_statuses(&considered, &cached, &results);
        let normal = matches!(output.status.code(), Some(0) | Some(1));
        if !no_cache && normal {
            update_verdicts(&target.root, &considered, &cached, &statuses, &mut verdicts);
            remember_snapshot(&target, &options, &recipe, &considered, &statuses, no_cache);
        }
        let failed = statuses.iter().any(|(_, status, _)| status == "failed");
        let ok = output.status.success() && !failed;
        let tests: Vec<Value> = statuses
            .iter()
            .map(|(name, status, message)| json!({"name": name, "status": status, "message": message}))
            .collect();
        super::emit_json(json!({
            "ok": ok,
            "diagnostics": [],
            "tests": tests,
            "output": format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
            "executed": executed.len(),
            "cached": cached_names.len(),
        }));
        return Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }

    if !compile(&target, Entry::Tests, Profile::Debug, &binary, None)? {
        return Ok(ExitCode::FAILURE);
    }
    let mut scratch = Scratch::default();
    let filter = if all_tests_executed {
        None
    } else {
        let path = scratch_path(&binary, "filter.bin");
        let names: Vec<&str> = executed.iter().map(|info| info.name.as_str()).collect();
        write_filter(&path, &names)?;
        scratch.filter = Some(path.clone());
        Some(path)
    };
    let results_path = if no_cache {
        None
    } else {
        let path = scratch_path(&binary, "results.jsonl");
        let _ = std::fs::remove_file(&path);
        scratch.results = Some(path.clone());
        Some(path)
    };
    let has_cached = !cached_names.is_empty();
    let mut command = Command::new(&binary);
    if let Some(path) = &filter {
        command.env("RAY_TEST_FILTER_FILE", path);
    }
    if let Some(path) = &results_path {
        command.env("RAY_TEST_RESULTS", path);
    }
    let (status, stdout, stderr) = if has_cached {
        let output = command.output().map_err(|e| format!("{}: {e}", binary.display()))?;
        (output.status, output.stdout, output.stderr)
    } else {
        let status = command.status().map_err(|e| format!("{}: {e}", binary.display()))?;
        (status, Vec::new(), Vec::new())
    };
    if !no_cache && matches!(status.code(), Some(0) | Some(1)) {
        let results = results_path.as_deref().map(read_results).unwrap_or_default();
        let statuses = test_statuses(&considered, &cached, &results);
        update_verdicts(&target.root, &considered, &cached, &statuses, &mut verdicts);
        remember_snapshot(&target, &options, &recipe, &considered, &statuses, no_cache);
    }
    if has_cached {
        let merged = merge_human(&String::from_utf8_lossy(&stdout), &cached_names);
        print!("{merged}");
        eprint!("{}", String::from_utf8_lossy(&stderr));
    }
    let code = status.code().unwrap_or(134);
    Ok(ExitCode::from(code as u8))
}

/// Runs the tests in a build that counts lines, without the caches.
fn covered(
    target: &ray_compiler::Target,
    names: &[&str],
    all: bool,
    only: Option<&Path>,
    json: bool,
) -> Result<ExitCode, String> {
    let binary = super::output_path(target, "coverage");
    let (program, diagnostics) = ray_compiler::check_with(&target.loaded, false);
    if program.is_none() || super::has_errors(&diagnostics) {
        if json {
            super::emit_json(json!({
                "ok": false,
                "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
                "tests": [],
                "output": "",
            }));
        } else {
            ray_compiler::report(&target.loaded.map, &diagnostics);
        }
        return Ok(ExitCode::FAILURE);
    }
    if ray_compiler::compile_instrumented(target, ray_compiler::Instrument::Coverage, &binary)?.is_none() {
        return Ok(ExitCode::FAILURE);
    }
    let mut scratch = Scratch::default();
    let counts = scratch_path(&binary, "coverage.txt");
    let _ = std::fs::remove_file(&counts);
    scratch.results = Some(counts.clone());
    let mut command = Command::new(&binary);
    command.env("RAY_TEST_COVERAGE", &counts);
    if !all {
        let path = scratch_path(&binary, "filter.bin");
        write_filter(&path, names)?;
        command.env("RAY_TEST_FILTER_FILE", &path);
        scratch.filter = Some(path);
    }
    let io = |e: std::io::Error| format!("{}: {e}", binary.display());
    let lost = "no coverage was written: the test run did not reach its end";
    if !json {
        let status = command.status().map_err(io)?;
        match super::coverage::read(target, &counts, only) {
            Some(coverage) => super::coverage::print(&coverage),
            None => eprintln!("{lost}"),
        }
        return Ok(ExitCode::from(status.code().unwrap_or(134) as u8));
    }
    let report = scratch_path(&binary, "report.jsonl");
    let _ = std::fs::remove_file(&report);
    scratch.report = Some(report.clone());
    let output = command.env("RAY_TEST_REPORT", &report).output().map_err(io)?;
    let mut results = read_results(&report).into_iter();
    let mut failed = false;
    let tests: Vec<Value> = names
        .iter()
        .map(|name| {
            let (status, message) =
                results.next().map_or_else(|| ("failed".into(), "test did not report a result".into()), |r| (r.1, r.2));
            failed |= status == "failed";
            json!({"name": name, "status": status, "message": message})
        })
        .collect();
    let coverage = super::coverage::read(target, &counts, only);
    let ok = output.status.success() && !failed && coverage.is_some();
    let mut answer = json!({
        "ok": ok,
        "diagnostics": [],
        "tests": tests,
        "output": format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        "executed": names.len(),
        "cached": 0,
    });
    match coverage {
        Some(coverage) => answer["coverage"] = coverage,
        None => answer["error"] = json!(lost),
    }
    super::emit_json(answer);
    Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn remember_snapshot(
    target: &ray_compiler::Target,
    options: &Options,
    recipe: &str,
    considered: &[&TestInfo],
    statuses: &[(String, String, String)],
    no_cache: bool,
) {
    if no_cache {
        return;
    }
    if statuses.iter().any(|(_, status, _)| status == "failed") {
        test_cache::remove_snapshot(&target.root);
        return;
    }
    if options.file.is_some()
        || !options.only.is_empty()
        || considered.is_empty()
        || !considered.iter().all(|info| info.pure)
    {
        return;
    }
    if statuses.iter().all(|(_, status, _)| status == "passed" || status == "cached") {
        let names: Vec<String> = considered.iter().map(|info| info.name.clone()).collect();
        test_cache::save_snapshot(&target.root, &target.fingerprint, recipe, &names);
    }
}
