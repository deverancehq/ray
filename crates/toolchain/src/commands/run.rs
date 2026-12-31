use ray_compiler::{compile, open, Entry, Profile};
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let split = args.iter().position(|a| a == "--");
    let (own, program) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[..0]),
    };
    let target = open(super::file_argument(own)?.as_deref())?;
    let binary = super::output_path(&target, "debug");
    if !compile(&target, Entry::Main, Profile::Debug, &binary, None)? {
        return Ok(ExitCode::FAILURE);
    }
    super::execute(&binary, program)
}
