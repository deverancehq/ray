use ray_compiler as compiler;
use rayline_project::{add, manifest::Manifest, resolve};
use std::collections::BTreeSet;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let mut allow = Vec::new();
    let mut specs = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--allow" {
            allow.push(args.next().ok_or("`--allow` needs a permission")?.clone());
        } else {
            specs.push(arg);
        }
    }
    let [spec] = specs.as_slice() else { return Err("usage: rayline add repo@version [--allow permission]".into()) };
    let spec = add::parse_spec(spec)?;
    let directory = compiler::project()?;
    let manifest = Manifest::read(&directory.join(rayline_project::MANIFEST))?;
    if manifest.dependencies.contains_key(&spec.name) {
        return Err(format!("`{}` is already a dependency", spec.name));
    }
    let before = add::add(&directory, &spec, &allow)?;
    let restore = || std::fs::write(directory.join(rayline_project::MANIFEST), &before);
    let graph = match resolve(&directory) {
        Ok(graph) => graph,
        Err(error) => {
            let _ = restore();
            return Err(error);
        }
    };
    println!("added {} {}", spec.name, spec.version);
    let needs = permissions(&graph, &spec.name)?;
    let missing: Vec<&String> = needs.iter().filter(|n| !allow.contains(n)).collect();
    if needs.is_empty() {
        println!("it asks for no permissions");
    } else {
        println!("asks for: {}", needs.iter().cloned().collect::<Vec<_>>().join(", "));
    }
    if !missing.is_empty() {
        println!("not granted: if you trust it, add them to its `allow` in rayline.toml");
    }
    Ok(ExitCode::SUCCESS)
}

/// Every permission a public or private function of the package declares.
fn permissions(graph: &rayline_project::Graph, name: &str) -> Result<BTreeSet<String>, String> {
    let index = graph.packages.iter().flat_map(|p| &p.dependencies).find(|(n, _)| n == name).map(|d| d.1);
    let Some(index) = index else { return Ok(BTreeSet::new()) };
    let loaded = rayline_project::load(graph)?;
    let mut found = BTreeSet::new();
    for module in loaded.input.modules.iter().filter(|m| m.package == index) {
        for item in &module.ast.items {
            if let ray_syntax::ast::ItemKind::Function(f) = &item.kind {
                for p in &f.uses {
                    found.insert(p.host.as_ref().map_or(p.name.clone(), |h| format!("{}:{h}", p.name)));
                }
            }
        }
    }
    Ok(found)
}
