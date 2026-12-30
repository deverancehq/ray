use crate::frontend;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args != ["install"] {
        return Err("usage: rayline hooks install".into());
    }
    let directory = frontend::project()?;
    let rayline = std::env::current_exe().map_err(|e| e.to_string())?;
    let installed = rayline_project::hooks::install(&directory, &rayline)?;
    println!("installed: {}", installed.join(", "));
    Ok(ExitCode::SUCCESS)
}
