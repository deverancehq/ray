//! `rayline task <name>`: runs `tasks/<name>.ray`, a program of the project
//! that imports its modules and declares what it `uses`.
use ray_compiler::{compile, Entry, Profile, Target};
use ray_project::manifest::Manifest;
use ray_syntax::ast::ItemKind;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

pub const DIRECTORY: &str = "tasks";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let root = ray_compiler::project()?;
    let Some((name, rest)) = args.split_first() else {
        return list(&root, false);
    };
    if name == "--json" && rest.is_empty() {
        return list(&root, true);
    }
    let program = rest.strip_prefix(&["--".to_string()]).unwrap_or(rest);
    if !ray_project::manifest::is_name(name) {
        return Err(format!("`{name}` is not a task name: letters, digits and `_`"));
    }
    let file = root.join(DIRECTORY).join(format!("{name}.ray"));
    if !file.is_file() {
        return Err(format!("there is no task `{name}`: write it in {DIRECTORY}/{name}.ray"));
    }
    let mut graph = ray_project::resolve(&root)?;
    graph.entry = Some(file);
    let loaded = ray_project::load(&graph)?;
    // The task is not under `source/`: what was loaded says what it is built from.
    let fingerprint = ray_project::fingerprint::loaded(&loaded);
    let target = Target { root: root.clone(), name: format!("task-{name}"), fingerprint, loaded };
    let binary = super::output_path(&target, DIRECTORY);
    if !compile(&target, Entry::Main, Profile::Debug, &binary, None)? {
        return Ok(ExitCode::FAILURE);
    }
    // From the project, wherever the command was typed.
    let status = Command::new(&binary).args(program).current_dir(&root).status();
    let status = status.map_err(|e| format!("{}: {e}", binary.display()))?;
    Ok(ExitCode::from(status.code().unwrap_or(134) as u8))
}

fn list(root: &Path, json: bool) -> Result<ExitCode, String> {
    let mut tasks: Vec<(String, Vec<String>)> =
        files(root).iter().filter_map(|f| Some((f.file_stem()?.to_str()?.to_string(), documentation(f)))).collect();
    tasks.sort();
    if json {
        let tasks: Vec<_> =
            tasks.iter().map(|(name, doc)| serde_json::json!({ "name": name, "doc": doc.join("\n") })).collect();
        super::emit_data("tasks", serde_json::json!(tasks));
        return Ok(ExitCode::SUCCESS);
    }
    if tasks.is_empty() {
        println!("no tasks: write one in {DIRECTORY}/<name>.ray, with a `function main()`");
        return Ok(ExitCode::SUCCESS);
    }
    println!("Tasks (rayline task <name> [args]):\n");
    // Room for the colon.
    let column = tasks.iter().map(|(name, _)| name.len()).max().unwrap_or_default() + 1;
    for (mut name, doc) in tasks {
        if !doc.is_empty() {
            name.push(':');
        }
        let first = doc.first().map_or("", String::as_str);
        println!("{}", format!("  {name:column$} {first}").trim_end());
        for line in doc.iter().skip(1) {
            println!("{}", format!("  {:column$} {line}", "").trim_end());
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The `///` lines of a task's `main`; none if it cannot be read.
fn documentation(file: &Path) -> Vec<String> {
    let Ok(source) = std::fs::read_to_string(file) else { return Vec::new() };
    let items = ray_syntax::parse(0, &source).module.items;
    let main = items.into_iter().find(|i| matches!(&i.kind, ItemKind::Function(f) if f.name == "main"));
    main.and_then(|i| i.doc).map_or_else(Vec::new, |doc| doc.lines().map(str::to_string).collect())
}

/// The tasks of the project and, at a workspace root, of every member.
pub fn all_files(root: &Path) -> Vec<PathBuf> {
    let manifest = Manifest::read(&root.join(ray_project::MANIFEST));
    let members = manifest.and_then(|m| ray_project::workspace::members(root, &m)).unwrap_or_default();
    let mut found: Vec<PathBuf> =
        std::iter::once(root).chain(members.iter().map(PathBuf::as_path)).flat_map(files).collect();
    found.sort();
    found.dedup();
    found
}

/// The `.ray` files directly in `tasks/`.
pub fn files(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root.join(DIRECTORY)) else { return Vec::new() };
    entries.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "ray")).collect()
}
