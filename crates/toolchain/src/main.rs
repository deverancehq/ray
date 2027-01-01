//! Command line entry point.
mod commands;

use ray_compiler::profile;
use std::process::ExitCode;

const HELP: &str = "rayline: toolchain for Ray

  new <name>                creates a project
  check [--json] [--fix] [--strict] [--full]
                            types, errors and permissions of what changed
  audit [--json] [file]     permissions, dynamic targets and differences
  run [file] [--json] [--cost] [-- args]
                            builds without optimising and runs
  build [file] [--json] [-o path] [--explain-cost]
                            builds the optimised binary
  test [file] [--json] [--all | --all-reaching] [--no-cache]
       [--only name]... [--seed n]
                            runs affected tests; pure unchanged ones use cache
  format [--check]          formats the code
  doc [name]                signatures and documentation
  guide [topic]             the language, one short card at a time
  show name [--callers]     a declaration with its body and who uses it
  explain <code>            why a kind of error exists, with an example
  lsp                       language server for editors, over standard input
  add repo@version [--allow permission]
  hooks install             installs the Git hooks of the manifest
  version

Global flag: --self-profile-json (or RAYLINE_SELF_PROFILE=1) writes phase timings
as one JSON line to standard error.";

/// The passes recurse over the tree; the parser bounds its depth and this
/// leaves room for it.
const STACK: usize = 256 << 20;

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let profiling = raw.iter().any(|arg| arg == "--self-profile-json" || arg == "--self-profile")
        || std::env::var_os("RAYLINE_SELF_PROFILE").is_some();
    if profiling {
        profile::enable();
    }
    let args: Vec<String> =
        raw.into_iter().filter(|arg| arg != "--self-profile-json" && arg != "--self-profile").collect();
    let worker = std::thread::Builder::new().stack_size(STACK).spawn(move || command_line(args));
    let code = worker.ok().and_then(|w| w.join().ok()).unwrap_or(ExitCode::FAILURE);
    if profile::is_enabled() {
        eprintln!("{}", profile::report());
    }
    code
}

fn command_line(args: Vec<String>) -> ExitCode {
    let Some((command, rest)) = args.split_first() else {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    };
    let result = match command.as_str() {
        "new" => commands::new::run(rest),
        "check" => commands::check::run(rest),
        "audit" => commands::audit::run(rest),
        "run" => commands::run::run(rest),
        "build" => commands::build::run(rest),
        "test" => commands::test::run(rest),
        "format" => commands::format::run(rest),
        "doc" => commands::doc::run(rest),
        "guide" => commands::guide::run(rest),
        "show" => commands::show::run(rest),
        "explain" => commands::explain::run(rest),
        "lsp" => ray_lsp::run().map(|()| ExitCode::SUCCESS),
        "add" => commands::add::run(rest),
        "hooks" => commands::hooks::run(rest),
        "version" | "--version" => {
            println!("rayline {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
        "help" | "--help" => {
            println!("{HELP}");
            Ok(ExitCode::SUCCESS)
        }
        other => Err(format!("unknown command `{other}`; try `rayline help`")),
    };
    result.unwrap_or_else(|message| {
        eprintln!("error: {message}");
        ExitCode::FAILURE
    })
}
