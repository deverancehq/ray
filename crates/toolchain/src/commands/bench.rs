//! `rayline bench`: the `benchmark` blocks, built optimised and timed.
use super::selection::select;
use super::test::{selects, write_filter};
use ray_compiler::{compile, open, Entry, Profile, BENCHMARK};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, ExitCode};

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    let mut only = Vec::new();
    let mut files = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--only" => only.push(args.next().ok_or("`--only` needs the name of a benchmark")?),
            "--timeout" => {
                let seconds = args.next().filter(|s| s.parse::<u32>().is_ok());
                std::env::set_var("RAY_TEST_TIMEOUT", seconds.ok_or("`--timeout` needs a number of seconds")?);
            }
            _ => files.push(arg),
        }
    }
    let file: Option<PathBuf> = super::file_argument(&files)?;
    let inside = file.as_deref().map(select).transpose()?.flatten();
    let target = match &inside {
        Some(selection) => ray_compiler::prepare_at(selection.root.clone())?.open()?,
        None => open(file.as_deref())?,
    };

    let mut found = ray_project::test_cache::benchmarks(&target.loaded);
    if let Some(selection) = &inside {
        // The module's own benchmarks, its benchmark file and its test file.
        let [module_file, bench_file] = ray_project::companions(&selection.source);
        let files = [module_file, bench_file, selection.tests.clone()];
        found.retain(|(module, _)| {
            let file = target.loaded.input.modules[*module].file;
            target.loaded.map.file(file).path.canonicalize().is_ok_and(|path| files.contains(&path))
        });
    }
    let shown = |name: &str| name.trim_start_matches(BENCHMARK).to_string();
    for wanted in &only {
        if !found.iter().any(|(_, name)| selects(wanted, &shown(name))) {
            return Err(format!("there is no benchmark \"{wanted}\""));
        }
    }
    let names: Vec<&str> = found
        .iter()
        .filter(|(_, name)| only.is_empty() || only.iter().any(|wanted| selects(wanted, &shown(name))))
        .map(|(_, name)| name.as_str())
        .collect();

    let binary = super::output_path(&target, "bench");
    let refused = |diagnostics: &[ray_source::Diagnostic]| {
        if json {
            super::emit_json(json!({
                "ok": false,
                "diagnostics": super::diagnostics_json(&target.loaded.map, diagnostics),
                "benchmarks": [],
                "output": "",
            }));
        } else {
            ray_compiler::report(&target.loaded.map, diagnostics);
        }
        Ok(ExitCode::FAILURE)
    };
    if names.is_empty()
        || !ray_compiler::restore_artifact(&target, Entry::Tests, Profile::Release, &binary, None, false)?
    {
        let (program, diagnostics) = ray_compiler::check_with(&target.loaded, false);
        if program.is_none() || super::has_errors(&diagnostics) {
            return refused(&diagnostics);
        }
    }
    if names.is_empty() {
        if json {
            super::emit_data("benchmarks", json!([]));
        } else {
            println!("no benchmarks: write `benchmark \"name\" {{ ... }}`, by convention in a `.bench.ray` file");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !compile(&target, Entry::Tests, Profile::Release, &binary, None)? {
        return Ok(ExitCode::FAILURE);
    }

    let report = super::test::scratch_path(&binary, "report.jsonl");
    let filter = super::test::scratch_path(&binary, "filter.bin");
    let _ = std::fs::remove_file(&report);
    write_filter(&filter, &names)?;
    let mut command = Command::new(&binary);
    command.env("RAY_BENCH", "1").env("RAY_TEST_REPORT", &report).env("RAY_TEST_FILTER_FILE", &filter);
    let run = if json {
        command.output().map(|out| (out.status, [out.stdout, out.stderr].concat()))
    } else {
        command.status().map(|status| (status, Vec::new()))
    };
    let lines = std::fs::read_to_string(&report).unwrap_or_default();
    let _ = std::fs::remove_file(&report);
    let _ = std::fs::remove_file(&filter);
    let (status, output) = run.map_err(|e| format!("{}: {e}", binary.display()))?;

    let mut results = lines.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
    let benchmarks: Vec<Value> = names
        .iter()
        .map(|name| {
            let missing = json!({"status": "failed", "message": "the benchmark did not report a result"});
            let mut result = results.next().unwrap_or(missing);
            result["name"] = json!(shown(name));
            result
        })
        .collect();
    let ok = status.success() && benchmarks.iter().all(|b| b["status"] == "passed");
    if json {
        super::emit_json(json!({
            "ok": ok,
            "diagnostics": [],
            "benchmarks": benchmarks,
            "output": String::from_utf8_lossy(&output),
        }));
    } else {
        print_table(&benchmarks);
    }
    Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

fn duration(nanoseconds: f64) -> String {
    match nanoseconds {
        n if n < 1e3 => format!("{n:.1} ns"),
        n if n < 1e6 => format!("{:.2} us", n / 1e3),
        n if n < 1e9 => format!("{:.2} ms", n / 1e6),
        n => format!("{:.2} s", n / 1e9),
    }
}

fn print_table(benchmarks: &[Value]) {
    let name = |b: &Value| b["name"].as_str().unwrap_or_default().to_string();
    let width = benchmarks.iter().map(|b| name(b).chars().count()).max().unwrap_or(0).max(9);
    println!("{:width$}  {:>11}  {:>11}  {:>11}  {:>12}", "benchmark", "median", "min", "mean", "runs");
    for b in benchmarks {
        if b["status"] != "passed" {
            println!("{:width$}  FAIL", name(b));
            for line in b["message"].as_str().unwrap_or_default().lines() {
                println!("       {line}");
            }
            continue;
        }
        let time = |key: &str| duration(b[key].as_f64().unwrap_or_default());
        let runs = b["iterations"].as_u64().unwrap_or(0) * b["samples"].as_u64().unwrap_or(0);
        println!(
            "{:width$}  {:>11}  {:>11}  {:>11}  {runs:>12}",
            name(b),
            time("median_ns"),
            time("min_ns"),
            time("mean_ns")
        );
    }
}
