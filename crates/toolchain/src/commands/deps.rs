//! Looking after dependencies: `remove`, `update`, `outdated`, `vendor`,
//! `list` and `why`.
use super::add::permissions;
use ray_compiler as compiler;
use ray_project::manifest::{Dependency, Manifest};
use ray_project::workspace::Shared;
use ray_project::{edit, resolve, vendor as store, versions, workspace_root, Graph, MANIFEST};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The package the command is run in, and what its workspace shares.
fn here() -> Result<(PathBuf, Shared), String> {
    let directory = compiler::project()?.canonicalize().map_err(|e| e.to_string())?;
    let shared = Shared::read(&workspace_root(&directory)?)?;
    Ok((directory, shared))
}

/// Manifests as they were, to put back if the change does not resolve.
struct Saved(Vec<(PathBuf, String)>);

impl Saved {
    fn of(directories: &[&Path]) -> Result<Saved, String> {
        let read = |d: &&Path| {
            let path = d.join(MANIFEST);
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            Ok::<_, String>((path, text))
        };
        Ok(Saved(directories.iter().map(read).collect::<Result<_, _>>()?))
    }

    fn restore(&self) {
        for (path, text) in &self.0 {
            let _ = std::fs::write(path, text);
        }
    }
}

/// Rewrites the lockfile for the whole workspace, and checks this package.
fn settle(directory: &Path, root: &Path) -> Result<Graph, String> {
    resolve(root)?;
    resolve(directory)
}

pub fn remove(args: &[String]) -> Result<ExitCode, String> {
    if args.is_empty() {
        return Err("usage: rayline remove name...".into());
    }
    let (directory, shared) = here()?;
    let saved = Saved::of(&[&directory])?;
    let removed = args.iter().try_for_each(|name| {
        if edit::remove(&directory, name)? {
            Ok(())
        } else {
            Err(format!("`{name}` is not a dependency"))
        }
    });
    // A root without a package of its own has nothing else to resolve.
    if let Err(error) = removed.and_then(|()| settle(&directory, &shared.root).map(drop)) {
        saved.restore();
        return Err(error);
    }
    println!("removed {}", args.join(", "));
    Ok(ExitCode::SUCCESS)
}

/// A Git dependency of this package, and the manifest that writes its version.
struct Published {
    name: String,
    dependency: Dependency,
    shared: bool,
}

/// The ones named, or all of them.
fn published(directory: &Path, shared: &Shared, names: &[&String]) -> Result<Vec<Published>, String> {
    let manifest = Manifest::read(&directory.join(MANIFEST))?;
    let table = shared.manifest.workspace.as_ref().map(|w| &w.dependencies);
    let mut found: Vec<Published> = Vec::new();
    for (name, dependency) in &manifest.dependencies {
        let in_workspace = dependency.workspace == Some(true);
        let dependency = match table.and_then(|t| t.get(name)) {
            Some(entry) if in_workspace => entry.clone(),
            _ => dependency.clone(),
        };
        if dependency.git.is_some() {
            found.push(Published { name: name.clone(), dependency, shared: in_workspace });
        }
    }
    // The root also looks after what it offers the members.
    if directory == shared.root {
        for (name, dependency) in table.into_iter().flatten() {
            if dependency.git.is_some() && !found.iter().any(|p| p.name == *name) {
                found.push(Published { name: name.clone(), dependency: dependency.clone(), shared: true });
            }
        }
    }
    if let Some(unknown) = names.iter().find(|n| !found.iter().any(|p| p.name == n.as_str())) {
        return Err(format!("`{unknown}` is not a dependency that comes from Git"));
    }
    found.retain(|p| names.is_empty() || names.iter().any(|n| n.as_str() == p.name));
    Ok(found)
}

struct Upgrade {
    published: Published,
    from: String,
    compatible: Option<String>,
    latest: Option<String>,
}

fn upgrades(
    directory: &Path,
    shared: &Shared,
    names: &[&String],
    held: &mut Vec<String>,
) -> Result<Vec<Upgrade>, String> {
    let mut found = Vec::new();
    for published in published(directory, shared, names)? {
        let Dependency { git: Some(git), version: Some(version), package, .. } = &published.dependency else {
            continue;
        };
        if shared.manifest.overrides.keys().any(|k| k.split('#').next() == Some(git.as_str())) {
            held.push(published.name);
            continue;
        }
        let newer = versions::newer(git, package.as_deref(), version)?;
        if newer.latest.is_some() {
            let from = version.clone();
            found.push(Upgrade { published, from, compatible: newer.compatible, latest: newer.latest });
        }
    }
    Ok(found)
}

pub fn outdated(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    let (directory, shared) = here()?;
    let mut held = Vec::new();
    let found = upgrades(&directory, &shared, &args.iter().collect::<Vec<_>>(), &mut held)?;
    if json {
        let dependencies: Vec<_> = found
            .iter()
            .map(|u| {
                json!({
                    "name": u.published.name, "current": u.from,
                    "compatible": u.compatible, "latest": u.latest,
                })
            })
            .collect();
        let mut answer = json!({ "ok": true, "diagnostics": [], "outdated": dependencies });
        answer["held"] = json!(held);
        super::emit_json(answer);
        return Ok(ExitCode::SUCCESS);
    }
    for name in &held {
        println!("{name}: held by [overrides]");
    }
    if found.is_empty() {
        println!("everything is up to date");
    }
    for upgrade in found {
        let compatible = upgrade.compatible.as_deref().unwrap_or("-");
        let latest = upgrade.latest.as_deref().unwrap_or("-");
        println!("{}: {} (compatible {compatible}, latest {latest})", upgrade.published.name, upgrade.from);
    }
    Ok(ExitCode::SUCCESS)
}

pub fn update(args: &[String]) -> Result<ExitCode, String> {
    let latest = args.iter().any(|a| a == "--latest");
    let names: Vec<&String> = args.iter().filter(|a| *a != "--latest").collect();
    let (directory, shared) = here()?;
    let mut held = Vec::new();
    let found = upgrades(&directory, &shared, &names, &mut held)?;
    for name in held {
        println!("{name}: held by [overrides]");
    }
    let mut changes = Vec::new();
    for upgrade in found {
        let to = if latest { upgrade.latest.clone() } else { upgrade.compatible.clone() };
        match to {
            Some(to) => changes.push((upgrade, to)),
            None => println!(
                "{}: {} may break; `--latest` takes it",
                upgrade.published.name,
                upgrade.latest.unwrap_or_default()
            ),
        }
    }
    if changes.is_empty() {
        println!("nothing to update");
        return Ok(ExitCode::SUCCESS);
    }
    // What each one asks for now, to say what a new version adds.
    let before = resolve(&directory).ok();
    let asked = |graph: &Option<Graph>, name: &str| graph.as_ref().and_then(|g| permissions(g, name).ok());
    let old: Vec<_> = changes.iter().map(|(u, _)| asked(&before, &u.published.name).unwrap_or_default()).collect();
    let saved = Saved::of(&[&directory, &shared.root])?;
    let written = changes.iter().try_for_each(|(upgrade, to)| {
        let owner = if upgrade.published.shared { &shared.root } else { &directory };
        edit::set_version(owner, &upgrade.published.name, to, upgrade.published.shared)
    });
    let after = match written.and_then(|()| settle(&directory, &shared.root)) {
        Ok(graph) => Some(graph),
        Err(error) => {
            saved.restore();
            return Err(error);
        }
    };
    for ((upgrade, to), old) in changes.iter().zip(old) {
        println!("{}: {} -> {to}", upgrade.published.name, upgrade.from);
        let new = asked(&after, &upgrade.published.name).unwrap_or_default();
        let added: Vec<&str> = new.difference(&old).map(String::as_str).collect();
        if !added.is_empty() {
            println!("  now also asks for: {}; grant it in `allow` only if you trust it", added.join(", "));
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn vendor(args: &[String]) -> Result<ExitCode, String> {
    if !args.is_empty() {
        return Err("usage: rayline vendor".into());
    }
    let count = store::vendor(&compiler::project()?)?;
    println!("vendor/ holds {count} packages; commit it to build without the repositories");
    Ok(ExitCode::SUCCESS)
}

/// `name 1.2.0` for what is downloaded, `name` for what is local.
fn named(graph: &Graph, index: usize) -> String {
    let package = &graph.packages[index];
    match &package.origin {
        Some((_, version)) => format!("{} {version}", package.name),
        None => package.name.clone(),
    }
}

pub fn list(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    if !args.is_empty() {
        return Err("usage: rayline list [--json]".into());
    }
    let graph = resolve(&compiler::project()?)?;
    if json {
        let package = |index: usize| {
            let package = &graph.packages[index];
            let version = package.origin.as_ref().map(|(_, version)| version.to_string());
            json!({ "name": package.name, "version": version })
        };
        let packages: Vec<_> = graph
            .packages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.developed)
            .map(|(index, p)| {
                let mut entry = package(index);
                entry["dependencies"] = p.dependencies.iter().map(|(_, d)| package(*d)).collect();
                entry
            })
            .collect();
        super::emit_data("packages", json!(packages));
        return Ok(ExitCode::SUCCESS);
    }
    for (index, package) in graph.packages.iter().enumerate().filter(|(_, p)| p.developed) {
        println!("{}", named(&graph, index));
        for (_, dependency) in &package.dependencies {
            println!("  {}", named(&graph, *dependency));
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub fn why(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    let [wanted] = &args[..] else { return Err("usage: rayline why [--json] name".into()) };
    let graph = resolve(&compiler::project()?)?;
    let mut chains = Vec::new();
    for (index, _) in graph.packages.iter().enumerate().filter(|(_, p)| p.developed) {
        reach(&graph, index, wanted, &mut vec![named(&graph, index)], &mut chains);
    }
    if chains.is_empty() {
        return Err(format!("nothing depends on `{wanted}`"));
    }
    if json {
        let chains: Vec<Vec<&str>> = chains.iter().map(|c| c.split(" -> ").collect()).collect();
        super::emit_data("chains", json!(chains));
        return Ok(ExitCode::SUCCESS);
    }
    for chain in chains {
        println!("{chain}");
    }
    Ok(ExitCode::SUCCESS)
}

fn reach(graph: &Graph, from: usize, wanted: &str, chain: &mut Vec<String>, found: &mut Vec<String>) {
    for (name, index) in &graph.packages[from].dependencies {
        chain.push(named(graph, *index));
        if name == wanted || graph.packages[*index].name == wanted {
            found.push(chain.join(" -> "));
        } else {
            reach(graph, *index, wanted, chain, found);
        }
        chain.pop();
    }
}
