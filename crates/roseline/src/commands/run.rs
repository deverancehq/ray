use crate::driver::{self, Profile};
use crate::frontend;
use rose_codegen::Entry;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let split = args.iter().position(|a| a == "--");
    let (own, program) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[..0]),
    };
    let target = frontend::open(super::file_argument(own)?.as_deref())?;
    let binary = driver::output_path(&target, "debug");
    if !driver::compile(&target, Entry::Main, Profile::Debug, &binary, None)? {
        return Ok(ExitCode::FAILURE);
    }
    driver::execute(&binary, program)
}
