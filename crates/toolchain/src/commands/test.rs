use ray_compiler::{compile, open, Entry, Profile};
use serde_json::{json, Value};
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let json = args.iter().any(|a| a == "--json");
    args.retain(|a| a != "--json");
    let only = match args.iter().position(|a| a == "--only") {
        Some(at) if at + 1 < args.len() => args.drain(at..=at + 1).nth(1),
        Some(_) => return Err("`--only` needs the name of a test".into()),
        None => None,
    };
    let target = open(super::file_argument(&args)?.as_deref())?;
    let binary = super::output_path(&target, "test");
    if json {
        let cached =
            ray_compiler::restore_artifact(&target, Entry::Tests, Profile::Debug, &binary, only.as_deref(), false)?;
        if !cached {
            let (program, diagnostics) = ray_compiler::check_with(&target.loaded, false);
            if program.is_none() || super::has_errors(&diagnostics) {
                super::emit_json(json!({
                    "ok": false,
                    "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
                    "tests": [],
                }));
                return Ok(ExitCode::FAILURE);
            }
            if let Err(message) = compile(&target, Entry::Tests, Profile::Debug, &binary, only.as_deref()) {
                super::emit_json(json!({
                    "ok": false,
                    "diagnostics": [],
                    "tests": [],
                    "error": message,
                }));
                return Ok(ExitCode::FAILURE);
            }
        }
        let report = binary.with_extension("report.jsonl");
        let _ = std::fs::remove_file(&report);
        let output = std::process::Command::new(&binary)
            .env("RAY_TEST_REPORT", &report)
            .output()
            .map_err(|e| format!("{}: {e}", binary.display()))?;
        let mut tests = Vec::new();
        if let Ok(text) = std::fs::read_to_string(&report) {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                if let Ok(value) = serde_json::from_str::<Value>(line) {
                    tests.push(value);
                }
            }
        }
        let _ = std::fs::remove_file(&report);
        let ok = output.status.success();
        super::emit_json(json!({
            "ok": ok,
            "diagnostics": [],
            "tests": tests,
            "output": format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ),
        }));
        return Ok(if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    if !compile(&target, Entry::Tests, Profile::Debug, &binary, only.as_deref())? {
        return Ok(ExitCode::FAILURE);
    }
    super::execute(&binary, &[])
}
