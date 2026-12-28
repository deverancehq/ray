use crate::driver::{self, Profile};
use crate::frontend;
use rose_codegen::Entry;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let target = frontend::open(super::file_argument(args)?.as_deref())?;
    let binary = driver::output_path(&target, "test");
    if !driver::compile(&target, Entry::Tests, Profile::Debug, &binary)? {
        return Ok(ExitCode::FAILURE);
    }
    driver::execute(&binary, &[])
}
