//! `rayline search`: the packages of the catalog, described by their own manifests.
use ray_project::catalog::Catalog;
use serde_json::json;
use std::process::ExitCode;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let (json, args) = super::take_json(args);
    let term = args.first().map(|t| t.to_lowercase()).unwrap_or_default();
    let catalog = Catalog::load()?;
    let mut found = Vec::new();
    // shortcut: downloads every package to read its manifest; publish an index when the catalog grows.
    for name in catalog.packages.keys() {
        let (version, description, deprecated) = match catalog.find(name, None) {
            Ok(entry) => (entry.spec.version, entry.package.description.unwrap_or_default(), entry.package.deprecated),
            Err(error) => (String::new(), format!("unavailable: {error}"), None),
        };
        if name.to_lowercase().contains(&term) || description.to_lowercase().contains(&term) {
            let source = catalog.packages[name].clone();
            found.push((name.clone(), source, version, description, deprecated));
        }
    }
    if json {
        let packages: Vec<_> = found
            .iter()
            .map(|(name, source, version, description, deprecated)| {
                json!({
                    "name": name, "source": source, "version": version,
                    "description": description, "deprecated": deprecated,
                })
            })
            .collect();
        super::emit_data("packages", json!(packages));
        return Ok(ExitCode::SUCCESS);
    }
    if found.is_empty() {
        println!("nothing in the catalog matches");
    }
    for (name, _, version, description, deprecated) in found {
        let mark = deprecated.map(|d| format!(" [deprecated: {d}]")).unwrap_or_default();
        println!("{}", super::printable(format!("{name} {version}  {description}{mark}").as_str()));
    }
    Ok(ExitCode::SUCCESS)
}
