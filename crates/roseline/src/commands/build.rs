use crate::driver::{self, Profile};
use crate::frontend;
use rose_codegen::Entry;
use std::path::PathBuf;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let mut output = None;
    if let Some(at) = args.iter().position(|a| a == "-o") {
        if at + 1 >= args.len() {
            return Err("`-o` needs a path".into());
        }
        output = Some(PathBuf::from(args.remove(at + 1)));
        args.remove(at);
    }
    let target = frontend::open(super::file_argument(&args)?.as_deref())?;
    let binary = output.unwrap_or_else(|| driver::output_path(&target, "release"));
    if !driver::compile(&target, Entry::Main, Profile::Release, &binary, None)? {
        return Ok(ExitCode::FAILURE);
    }
    println!("{}", binary.display());
    Ok(ExitCode::SUCCESS)
}
