use ray_compiler::{compile, open, Entry, Profile};
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let only = match args.iter().position(|a| a == "--only") {
        Some(at) if at + 1 < args.len() => args.drain(at..=at + 1).nth(1),
        Some(_) => return Err("`--only` needs the name of a test".into()),
        None => None,
    };
    let target = open(super::file_argument(&args)?.as_deref())?;
    let binary = super::output_path(&target, "test");
    if !compile(&target, Entry::Tests, Profile::Debug, &binary, only.as_deref())? {
        return Ok(ExitCode::FAILURE);
    }
    super::execute(&binary, &[])
}
