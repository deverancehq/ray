//! `--filter` and `-r`: one command, run in each of the members it names.
use ray_project::workspace;
use std::process::{Command, ExitCode};

/// Takes the selection out of the arguments; `None` when there is none. What
/// follows `--` belongs to the program being run.
pub fn take(args: &[String]) -> Result<(Vec<String>, Option<Vec<String>>), String> {
    let mut rest = Vec::new();
    let mut filters: Option<Vec<String>> = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-r" | "--recursive" => {
                filters.get_or_insert_with(Vec::new);
            }
            "--filter" => {
                let wanted = args.next().ok_or("`--filter` needs a member, such as `--filter billing...`")?;
                filters.get_or_insert_with(Vec::new).push(wanted.clone());
            }
            "--" => {
                rest.push(arg.clone());
                rest.extend(args.by_ref().cloned());
            }
            _ => rest.push(arg.clone()),
        }
    }
    Ok((rest, filters))
}

pub fn run(args: &[String], filters: &[String]) -> Result<ExitCode, String> {
    let directory = ray_compiler::project()?;
    let members = workspace::shared(&directory)?.select(filters)?;
    if members.is_empty() {
        return Err("no member is selected: this is not a workspace, or the filters leave nothing".into());
    }
    let rayline = std::env::current_exe().map_err(|e| e.to_string())?;
    let json = args.iter().any(|a| a == "--json");
    let mut failed = Vec::new();
    for (name, member) in &members {
        if !json {
            println!("== {name}");
        }
        let status = Command::new(&rayline).args(args).current_dir(member).status();
        if !status.map_err(|e| e.to_string())?.success() {
            failed.push(name.as_str());
        }
    }
    if failed.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("failed in: {}", failed.join(", "));
    Ok(ExitCode::FAILURE)
}
