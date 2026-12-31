pub mod add;
pub mod build;
pub mod check;
pub mod doc;
pub mod explain;
pub mod format;
pub mod hooks;
pub mod new;
pub mod run;
pub mod test;

use std::path::{Path, PathBuf};

/// The optional `.ray` file argument.
fn file_argument(args: &[String]) -> Result<Option<PathBuf>, String> {
    match args {
        [] => Ok(None),
        [file] if file.ends_with(".ray") => Ok(Some(file.into())),
        _ => Err(format!("unknown arguments: {}", args.join(" "))),
    }
}

/// Where build outputs go.
fn output_path(target: &ray_compiler::Target, kind: &str) -> PathBuf {
    target.root.join("target/ray").join(kind).join(&target.name)
}

/// Runs a built binary and forwards its exit status.
fn execute(binary: &Path, args: &[String]) -> Result<std::process::ExitCode, String> {
    let binary = binary.canonicalize().map_err(|e| format!("{}: {e}", binary.display()))?;
    let status =
        std::process::Command::new(&binary).args(args).status().map_err(|e| format!("{}: {e}", binary.display()))?;
    let code = status.code().unwrap_or(134);
    Ok(std::process::ExitCode::from(code as u8))
}
