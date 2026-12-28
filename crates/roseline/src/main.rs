//! Command line entry point.
mod commands;
mod driver;
mod frontend;

use std::process::ExitCode;

const HELP: &str = "roseline: compiler and tools for Rose

  new <name>                creates a project
  check [--json] [--fix]    types, errors and permissions of what changed (--full: all)
  run [file] [-- args]      builds without optimising and runs
  build [file] [-o path]    builds the optimised binary
  test [file] [--only name] runs the `test` blocks, or one of them
  format [--check]          formats the code
  doc [name]                signatures and documentation
  explain <code>            why a kind of error exists, with an example
  lsp                       language server for editors, over standard input
  add repo@version [--allow permission]
  hooks install             installs the Git hooks of the manifest
  version";

/// The passes recurse over the tree; the parser bounds its depth and this
/// leaves room for it.
const STACK: usize = 256 << 20;

fn main() -> ExitCode {
    let worker = std::thread::Builder::new().stack_size(STACK).spawn(command_line);
    worker.ok().and_then(|w| w.join().ok()).unwrap_or(ExitCode::FAILURE)
}

fn command_line() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    };
    let result = match command.as_str() {
        "new" => commands::new::run(rest),
        "check" => commands::check::run(rest),
        "run" => commands::run::run(rest),
        "build" => commands::build::run(rest),
        "test" => commands::test::run(rest),
        "format" => commands::format::run(rest),
        "doc" => commands::doc::run(rest),
        "explain" => commands::explain::run(rest),
        "lsp" => rose_lsp::run().map(|()| ExitCode::SUCCESS),
        "add" => commands::add::run(rest),
        "hooks" => commands::hooks::run(rest),
        "version" | "--version" => {
            println!("roseline {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        "help" | "--help" => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command `{other}`; try `roseline help`")),
    };
    result.unwrap_or_else(|message| {
        eprintln!("error: {message}");
        ExitCode::FAILURE
    })
}
