use ray_compiler::{compile, open, Entry, Profile};
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let explain = args.iter().any(|a| a == "--explain-cost");
    let json = args.iter().any(|a| a == "--json");
    args.retain(|a| a != "--explain-cost" && a != "--json");
    let mut output = None;
    if let Some(at) = args.iter().position(|a| a == "-o") {
        if at + 1 >= args.len() {
            return Err("`-o` needs a path".into());
        }
        output = Some(PathBuf::from(args.remove(at + 1)));
        args.remove(at);
    }
    let file = super::file_argument(&args)?;
    let mut prepared = None;
    let (target, binary) = if file.is_none() && !explain {
        let project = ray_compiler::profile::time("load", ray_compiler::prepare_project)?;
        let binary = output.clone().unwrap_or_else(|| project.output_path("release"));
        if ray_compiler::restore_prepared(&project, Entry::Main, Profile::Release, &binary, None, false)? {
            if json {
                super::emit_json(json!({
                    "ok": true,
                    "diagnostics": [],
                    "output": binary.display().to_string(),
                    "copyPlan": null,
                }));
            } else {
                println!("{}", binary.display());
            }
            return Ok(ExitCode::SUCCESS);
        }
        prepared = Some(project);
        (None, binary)
    } else {
        let target = open(file.as_deref())?;
        let binary = output.unwrap_or_else(|| super::output_path(&target, "release"));
        (Some(target), binary)
    };
    let target = match prepared {
        Some(project) => ray_compiler::profile::time("load", || project.open())?,
        None => target.expect("a target or a prepared project"),
    };
    if json {
        let cached = ray_compiler::restore_artifact(&target, Entry::Main, Profile::Release, &binary, None, false)?;
        if !cached {
            let (program, diagnostics) = ray_compiler::check_with(&target.loaded, false);
            if program.is_none() || super::has_errors(&diagnostics) {
                super::emit_json(json!({
                    "ok": false,
                    "diagnostics": super::diagnostics_json(&target.loaded.map, &diagnostics),
                    "output": null,
                }));
                return Ok(ExitCode::FAILURE);
            }
            match compile(&target, Entry::Main, Profile::Release, &binary, None) {
                Ok(true) => {}
                Ok(false) => {
                    super::emit_json(json!({ "ok": false, "diagnostics": [], "output": null }));
                    return Ok(ExitCode::FAILURE);
                }
                Err(message) => {
                    super::emit_json(json!({ "ok": false, "diagnostics": [], "output": null, "error": message }));
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        let plan = if explain { ray_compiler::explain_cost(&target) } else { None };
        super::emit_json(json!({
            "ok": true,
            "diagnostics": [],
            "output": binary.display().to_string(),
            "copyPlan": plan,
        }));
        return Ok(ExitCode::SUCCESS);
    }
    if !compile(&target, Entry::Main, Profile::Release, &binary, None)? {
        return Ok(ExitCode::FAILURE);
    }
    if explain {
        let Some(plan) = ray_compiler::explain_cost(&target) else {
            return Ok(ExitCode::FAILURE);
        };
        print!("{plan}");
    }
    println!("{}", binary.display());
    Ok(ExitCode::SUCCESS)
}
