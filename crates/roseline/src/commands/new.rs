use std::path::Path;
use std::process::ExitCode;

const MAIN: &str = r#"function greeting(name: Text): Text {
  return "hola, {name}"
}

function main() uses console {
  print(greeting("Rose"))
}

test "saluda por el nombre" {
  expect greeting("Ana") == "hola, Ana"
}
"#;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let [name] = args else { return Err("uso: roseline new <nombre>".into()) };
    let directory = Path::new(name);
    let package = directory.file_name().and_then(|n| n.to_str()).unwrap_or_default().replace('-', "_");
    if !rose_project::manifest::is_name(&package) {
        return Err(format!("`{package}` no sirve como nombre de paquete"));
    }
    if directory.exists() && directory.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!("`{name}` ya existe y no está vacío"));
    }
    let io = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(directory.join("src")).map_err(io)?;
    let manifest = format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\n\n[hooks]\npre-commit = [\"format --check\", \"check\"]\npre-push = [\"test\"]\n");
    std::fs::write(directory.join(rose_project::MANIFEST), manifest).map_err(io)?;
    std::fs::write(directory.join("src/main.rose"), MAIN).map_err(io)?;
    std::fs::write(directory.join(".gitignore"), "target/\n").map_err(io)?;
    println!("creado {name}; prueba `cd {name}` y `roseline run`");
    Ok(ExitCode::SUCCESS)
}
