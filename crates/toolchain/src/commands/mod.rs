pub mod add;
pub mod audit;
pub mod bench;
pub mod build;
pub mod check;
pub mod clean;
pub mod coverage;
pub mod deps;
pub mod doc;
pub mod explain;
pub mod filter;
pub mod format;
pub mod guide;
pub mod hooks;
pub mod new;
pub mod profile;
pub mod run;
pub mod search;
mod selection;
pub mod show;
pub mod task;
pub mod test;

use ray_source::{Diagnostic, Severity, SourceMap};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The optional `.ray` file argument.
fn file_argument(args: &[String]) -> Result<Option<PathBuf>, String> {
    match args {
        [] => Ok(None),
        [file] if file.ends_with(".ray") => Ok(Some(file.into())),
        _ => Err(format!("unknown arguments: {}", args.join(" "))),
    }
}

/// Text written by someone else, without what could drive the terminal.
fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// `--json`, and the other arguments.
fn take_json(args: &[String]) -> (bool, Vec<String>) {
    let rest: Vec<String> = args.iter().filter(|a| *a != "--json").cloned().collect();
    (rest.len() != args.len(), rest)
}

/// The answer of a command that only reports: `ok`, `diagnostics` and its data.
fn emit_data(key: &str, data: Value) {
    let mut answer = json!({ "ok": true, "diagnostics": [] });
    answer[key] = data;
    emit_json(answer);
}

/// A command that failed with `--json` still answers with one JSON object.
pub fn emit_failure(message: &str) {
    emit_json(json!({ "ok": false, "diagnostics": [], "error": message }));
}

/// Where build outputs go.
fn output_path(target: &ray_compiler::Target, kind: &str) -> PathBuf {
    target.root.join("build").join(kind).join(&target.name)
}

/// Diagnostics as JSON values, for the machine-readable commands.
fn diagnostics_json(map: &SourceMap, diagnostics: &[Diagnostic]) -> Value {
    serde_json::from_str(&ray_source::render_json(map, diagnostics)).unwrap_or_else(|_| json!([]))
}

fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(|d| d.severity == Severity::Error)
}

/// Prints one JSON document, pretty-printed for diffs and agents.
fn emit_json(value: Value) {
    println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
}

/// Runs a built binary and forwards its exit status.
fn execute(binary: &Path, args: &[String]) -> Result<std::process::ExitCode, String> {
    let binary = binary.canonicalize().map_err(|e| format!("{}: {e}", binary.display()))?;
    let mut command = std::process::Command::new(&binary);
    command.args(args);
    // The program takes this process over, so that signals such as Ctrl-C reach
    // it alone and the command ends when it does. A profile is reported after.
    if !ray_compiler::profile::is_enabled() {
        let error = std::os::unix::process::CommandExt::exec(&mut command);
        return Err(format!("{}: {error}", binary.display()));
    }
    let status = command.status().map_err(|e| format!("{}: {e}", binary.display()))?;
    let code = status.code().unwrap_or(134);
    Ok(std::process::ExitCode::from(code as u8))
}
