use std::path::Path;
use std::process::ExitCode;

const MAIN: &str = r#"import console

function greeting(name: Text): Text {
  return "hello, {name}"
}

function main() uses console {
  console.write(greeting("Ray"))
}

test "greets by name" {
  expect greeting("Ana") == "hello, Ana"
}
"#;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let [name] = args else { return Err("usage: rayline new <name>".into()) };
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
    std::fs::write(directory.join("source/main.ray"), MAIN).map_err(io)?;
    std::fs::write(directory.join(".gitignore"), "/build/\n").map_err(io)?;
    println!("created {name}; try `cd {name}` and `rayline run`");
    Ok(ExitCode::SUCCESS)
}
