//! Command line entry point.
mod commands;

use ray_compiler::profile;
use std::process::ExitCode;

const HELP: &str = "rayline: toolchain for Ray

  new project <name>        creates a program to run (`new <name>` does the same)
  new package <name>        creates a library to import
  check [--json] [--fix] [--strict] [--full]
                            types, errors and permissions of what changed
  audit [--json] [file]     permissions, dynamic targets and differences
  run [file] [--json] [--cost] [-- args]
                            builds without optimising and runs
  build [file] [--json] [-o path] [--explain-cost]
                            builds the optimised binary
  test [path] [--json] [--all | --all-reaching] [--no-cache]
       [--only test|suite]... [--seed n] [--timeout s] [--coverage]
                            runs affected tests; pure unchanged ones use cache;
                            --coverage runs all and says which lines ran
  bench [file] [--json] [--only benchmark|suite]... [--timeout s]
                            times the `benchmark` blocks, optimised
  profile [file] [--json] [-- args]
                            runs the program under perf: time by function and line
  format [--check] [--json] formats the code
  doc [--json] [name]       signatures and documentation
  guide [topic]             the language, one short card at a time
  show name [--callers] [--json]\n                            a declaration with its body and who uses it
  explain <code>            why a kind of error exists, with an example
  lsp                       language server for editors, over standard input
  add name|repo@version|member [--allow permission]
  search [--json] [term]    packages of the catalog
  remove name...            takes dependencies out
  update [name] [--latest]  newer versions; `--latest` also ones that may break
  outdated [--json] [name]  what has newer versions
  vendor                    copies the downloaded packages into vendor/
  clean                     removes what builds left in the project
  task [name] [args]        runs tasks/<name>.ray; without a name, lists them
                            (`task --json` lists them as JSON)
  list [--json]             packages and what each one uses
  why [--json] name         who brings a dependency in
  hooks install             installs the Git hooks of the manifest
  version

In a workspace, `-r` runs a command in every member and `--filter` in some:
`name`, `a*`, `name...` (and what it uses), `...name` (and who uses it), `!name`.

Global flag: --self-profile-json (or RAYLINE_SELF_PROFILE=1) writes phase timings
as one JSON line to standard error.";

/// The passes recurse over the tree; the parser bounds its depth and this
/// leaves room for it.
const STACK: usize = 256 << 20;

/// `rayline x | head` ends quietly: Rust ignores the signal and then panics.
#[cfg(unix)]
fn die_on_broken_pipe() {
    extern "C" {
        fn signal(number: i32, handler: usize) -> usize;
    }
    const PIPE: i32 = 13;
    const DEFAULT: usize = 0;
    // SAFETY: restores the default action before any other thread exists.
    unsafe { signal(PIPE, DEFAULT) };
}

/// The lines of `HELP` about one command.
fn help_of(command: &str) -> String {
    let mut lines = HELP.lines().skip_while(|l| !starts_with_command(l, command));
    let first = lines.next();
    let continued = lines.take_while(|l| l.starts_with("       ") || starts_with_command(l, command));
    let found: Vec<&str> = first.into_iter().chain(continued).collect();
    if found.is_empty() {
        HELP.to_string()
    } else {
        found.join("\n")
    }
}

fn starts_with_command(line: &str, command: &str) -> bool {
    line.strip_prefix("  ").and_then(|l| l.split(' ').next()) == Some(command)
}

fn main() -> ExitCode {
    #[cfg(unix)]
    die_on_broken_pipe();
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
    // `--filter` and `-r` go before or after the command.
    let (args, filters) = match commands::filter::take(&args) {
        Ok(taken) => taken,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::FAILURE;
        }
    };
    let Some((command, rest)) = args.split_first() else {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    };
    if let Some(filters) = filters {
        return commands::filter::run(&args, &filters).unwrap_or_else(|message| {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        });
    }
    // After `--`, or a task name, the flags belong to the program that runs.
    let own = match command.as_str() {
        "task" => &rest[..rest.len().min(1)],
        _ => rest.split(|a| a == "--").next().unwrap_or_default(),
    };
    if own.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", help_of(command));
        return ExitCode::SUCCESS;
    }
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
        "bench" => commands::bench::run(rest),
        "profile" => commands::profile::run(rest),
        "show" => commands::show::run(rest),
        "explain" => commands::explain::run(rest),
        "lsp" => ray_lsp::run().map(|()| ExitCode::SUCCESS),
        "add" => commands::add::run(rest),
        "search" => commands::search::run(rest),
        "remove" => commands::deps::remove(rest),
        "update" => commands::deps::update(rest),
        "outdated" => commands::deps::outdated(rest),
        "vendor" => commands::deps::vendor(rest),
        "clean" => commands::clean::run(rest),
        "task" => commands::task::run(rest),
        "list" => commands::deps::list(rest),
        "why" => commands::deps::why(rest),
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
        if own.iter().any(|a| a == "--json") {
            commands::emit_failure(&message);
        } else {
            eprintln!("error: {message}");
        }
        ExitCode::FAILURE
    })
}

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
