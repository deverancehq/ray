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

use std::path::PathBuf;

/// The optional `.ray` file argument.
fn file_argument(args: &[String]) -> Result<Option<PathBuf>, String> {
    match args {
        [] => Ok(None),
        [file] if file.ends_with(".ray") => Ok(Some(file.into())),
        _ => Err(format!("unknown arguments: {}", args.join(" "))),
    }
}
