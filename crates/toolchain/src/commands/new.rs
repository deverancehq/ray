use std::path::Path;
use std::process::ExitCode;

const MAIN: &str = r#"import console

function greeting(name: Text): Text {
  return "hello, {name}"
}

function main() uses console {
  console.write(greeting("Ray"))
}
"#;

const INDEX: &str = r#"public function greeting(name: Text): Text {
  return "hello, {name}"
}
"#;

const TEST: &str = r#"test "greets by name" {
  expect greeting("Ana") == "hello, Ana"
}
"#;

const USAGE: &str = "usage: rayline new <name> | new project <name> | new package <name>";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    // A project has a `main` to run; a package is imported by others.
    let (package_kind, name) = match args {
        [kind, name] if kind == "project" => (false, name),
        [kind, name] if kind == "package" => (true, name),
        [name] if name != "project" && name != "package" => (false, name),
        _ => return Err(USAGE.into()),
    };
    let directory = Path::new(name);
    let package = directory.file_name().and_then(|n| n.to_str()).unwrap_or_default().replace('-', "_");
    if !ray_project::manifest::is_name(&package) {
        return Err(format!("`{package}` is not a valid package name"));
    }
    if directory.exists() && directory.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!("`{name}` already exists and is not empty"));
    }
    let io = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(directory.join("source")).map_err(io)?;
    let manifest = format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\n\n[hooks]\npre-commit = [\"format --check\", \"check\"]\npre-push = [\"test\"]\n");
    std::fs::write(directory.join(ray_project::MANIFEST), manifest).map_err(io)?;
    let (module, code) = if package_kind { ("index", INDEX) } else { ("main", MAIN) };
    std::fs::write(directory.join(format!("source/{module}.ray")), code).map_err(io)?;
    std::fs::create_dir_all(directory.join("tests")).map_err(io)?;
    std::fs::write(directory.join(format!("tests/{module}.test.ray")), TEST).map_err(io)?;
    std::fs::write(directory.join(".gitignore"), "/build/\n").map_err(io)?;
    let next = if package_kind { "test" } else { "run" };
    println!("created {name}; try `cd {name}` and `rayline {next}`");
    Ok(ExitCode::SUCCESS)
}
