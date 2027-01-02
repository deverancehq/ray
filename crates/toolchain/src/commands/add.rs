use ray_compiler as compiler;
use ray_project::{add, catalog::Catalog, manifest::Manifest, resolve};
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
    let [spec] = specs.as_slice() else {
        return Err("usage: rayline add name[@version] | repo@version | member [--allow permission]".into());
    };
    let directory = compiler::project()?;
    // A repository is written as a path; a bare name is of the workspace or the catalog.
    let spec = if spec.contains('/') {
        if !spec.contains('@') {
            return add_shared(&directory, spec, &allow);
        }
        add::parse_spec(spec)?
    } else {
        let (name, version) = spec.split_once('@').map_or((spec.as_str(), None), |(n, v)| (n, Some(v)));
        if version.is_none() && is_shared(&directory, name)? {
            return add_shared(&directory, name, &allow);
        }
        let found = Catalog::load()?.find(name, version)?;
        if let Some(mark) = &found.package.deprecated {
            eprintln!("warning: `{name}` is deprecated: {}", super::printable(mark));
        }
        found.spec
    };
    let manifest = Manifest::read(&directory.join(ray_project::MANIFEST))?;
    if manifest.dependencies.contains_key(&spec.name) {
        return Err(format!("`{}` is already a dependency", spec.name));
    }
    let before = add::add(&directory, &spec, &allow)?;
    let restore = || std::fs::write(directory.join(ray_project::MANIFEST), &before);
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

/// Whether the workspace has a member or a shared dependency of that name.
fn is_shared(directory: &std::path::Path, name: &str) -> Result<bool, String> {
    let shared = ray_project::workspace::shared(directory)?;
    let offered = shared.manifest.workspace.as_ref().is_some_and(|w| w.dependencies.contains_key(name));
    Ok(offered || shared.members.iter().any(|(member, _)| member == name))
}

/// `name = { workspace = true }`, for a member or a shared dependency.
fn add_shared(directory: &std::path::Path, name: &str, allow: &[String]) -> Result<ExitCode, String> {
    if !is_shared(directory, name)? {
        return Err(format!("`{name}` is not in the workspace; a repository is written `repo@version`"));
    }
    let manifest = Manifest::read(&directory.join(ray_project::MANIFEST))?;
    if manifest.dependencies.contains_key(name) {
        return Err(format!("`{name}` is already a dependency"));
    }
    let before = add::add_shared(directory, name, allow)?;
    if let Err(error) = resolve(directory) {
        let _ = std::fs::write(directory.join(ray_project::MANIFEST), &before);
        return Err(error);
    }
    println!("added {name} from the workspace");
    Ok(ExitCode::SUCCESS)
}

/// Every permission a public or private function of the package declares.
pub(super) fn permissions(graph: &ray_project::Graph, name: &str) -> Result<BTreeSet<String>, String> {
    let index = graph.packages.iter().flat_map(|p| &p.dependencies).find(|(n, _)| n == name).map(|d| d.1);
    let Some(index) = index else { return Ok(BTreeSet::new()) };
    let loaded = ray_project::load(graph)?;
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
