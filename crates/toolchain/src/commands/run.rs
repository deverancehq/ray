use ray_compiler::{compile_with, open, Entry, Profile};
use serde_json::json;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let split = args.iter().position(|a| a == "--");
    let (own, program) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[..0]),
    };
    let cost = own.iter().any(|a| a == "--cost");
    let json = own.iter().any(|a| a == "--json");
    let rest: Vec<String> = own.iter().filter(|a| *a != "--cost" && *a != "--json").cloned().collect();
    let file = super::file_argument(&rest)?;
    let mut prepared = None;
    let (target, binary) = if file.is_none() {
        let project = ray_compiler::profile::time("load", ray_compiler::prepare_project)?;
        let binary = project.output_path("debug");
        if ray_compiler::restore_prepared(&project, Entry::Main, Profile::Debug, &binary, None, cost)? {
            return execute_cached(&binary, program, json);
        }
        prepared = Some(project);
        (None, binary)
    } else {
        let target = open(file.as_deref())?;
        let binary = super::output_path(&target, "debug");
        (Some(target), binary)
    };
    let target = match prepared {
        Some(project) => ray_compiler::profile::time("load", || project.open())?,
        None => target.expect("a target or a prepared project"),
    };
    if json {
        let cached = ray_compiler::restore_artifact(&target, Entry::Main, Profile::Debug, &binary, None, cost)?;
        if !cached {
            let (program_checked, diagnostics) = ray_compiler::check_with(&target.loaded, false);
            if program_checked.is_none() || super::has_errors(&diagnostics) {
                super::emit_json(json!({
                    "ok": false,
                    "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
                    "exitCode": null,
                    "stdout": "",
                    "stderr": "",
                }));
                return Ok(ExitCode::FAILURE);
            }
            match compile_with(&target, Entry::Main, Profile::Debug, &binary, None, cost) {
                Ok(true) => {}
                Ok(false) => {
                    super::emit_json(json!({
                        "ok": false, "diagnostics": [], "exitCode": null, "stdout": "", "stderr": "",
                    }));
                    return Ok(ExitCode::FAILURE);
                }
                Err(message) => {
                    super::emit_json(json!({
                        "ok": false, "diagnostics": [], "error": message,
                        "exitCode": null, "stdout": "", "stderr": "",
                    }));
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        let output = std::process::Command::new(&binary)
            .args(program)
            .output()
            .map_err(|e| format!("{}: {e}", binary.display()))?;
        let code = output.status.code();
        super::emit_json(json!({
            "ok": output.status.success(),
            "diagnostics": [],
            "exitCode": code,
            "stdout": String::from_utf8_lossy(&output.stdout),
            "stderr": String::from_utf8_lossy(&output.stderr),
        }));
        return Ok(if output.status.success() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    if !compile_with(&target, Entry::Main, Profile::Debug, &binary, None, cost)? {
        return Ok(ExitCode::FAILURE);
    }
    super::execute(&binary, program)
}

fn execute_cached(binary: &std::path::Path, program: &[String], json: bool) -> Result<ExitCode, String> {
    if json {
        let output = std::process::Command::new(binary)
            .args(program)
            .output()
            .map_err(|e| format!("{}: {e}", binary.display()))?;
        let code = output.status.code();
        super::emit_json(json!({
            "ok": output.status.success(),
            "diagnostics": [],
            "exitCode": code,
            "stdout": String::from_utf8_lossy(&output.stdout),
            "stderr": String::from_utf8_lossy(&output.stderr),
        }));
        return Ok(if output.status.success() { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    super::execute(binary, program)
}
