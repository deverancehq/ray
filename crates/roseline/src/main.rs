//! Command line entry point.
mod commands;
mod driver;
mod frontend;

use std::process::ExitCode;

const HELP: &str = "roseline: compilador y herramientas de Rose

  new <nombre>              crea un proyecto
  check [--json] [--fix]    tipos, errores y permisos
  run [archivo] [-- args]   compila sin optimizar y ejecuta
  build [archivo] [-o ruta] compila el binario optimizado
  test [archivo]            ejecuta los `test`
  format [--check]          da formato al código
  doc [nombre]              firmas y documentación
  add repo@versión [--allow permiso]
  hooks install             instala los hooks de Git del manifiesto
  version";

fn main() -> ExitCode {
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
        other => Err(format!("comando desconocido `{other}`; prueba `roseline help`")),
    };
    result.unwrap_or_else(|message| {
        eprintln!("error: {message}");
        ExitCode::FAILURE
    })
}
