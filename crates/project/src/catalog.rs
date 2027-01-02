//! The catalog: a Git repository whose `catalog.toml` gives packages short names.
//! Everything else about a package is read from its own manifest.
use crate::add::{parse_spec, Spec};
use crate::manifest::{is_name, Manifest, PackageSection};
use crate::{cache, fetch, versions, Result, MANIFEST};
use serde::Deserialize;
use std::collections::BTreeMap;

const DEFAULT: &str = "github.com/deverancehq/catalog";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    /// Name to `host/owner/repository[#member]`.
    #[serde(default)]
    pub packages: BTreeMap<String, String>,
    /// Marks set by the catalog, for packages whose authors are gone.
    #[serde(default)]
    pub deprecated: BTreeMap<String, String>,
}

/// A catalog entry at its newest tag.
pub struct Found {
    pub spec: Spec,
    pub package: PackageSection,
}

impl Catalog {
    /// Downloads the catalog; `RAYLINE_CATALOG` names another one.
    // shortcut: downloaded on every use; cache it when that gets slow.
    pub fn load() -> Result<Self> {
        let source = std::env::var("RAYLINE_CATALOG").unwrap_or_else(|_| DEFAULT.to_string());
        let url = fetch::url(&fetch::expand(&source));
        let work = cache::root()?.join(format!(".catalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let file = work.join("repository").join("catalog.toml");
        let text = if fetch::clone(&url, None, &work.join("repository")) {
            crate::read(&file)
        } else {
            Err(format!("could not download the catalog from {url}"))
        };
        let _ = std::fs::remove_dir_all(&work);
        toml::from_str(&text?).map_err(|e| format!("the catalog at {url}: {e}"))
    }

    /// The newest version of `name`, or `version` when one is asked for.
    pub fn find(&self, name: &str, version: Option<&str>) -> Result<Found> {
        let source = self.packages.get(name).ok_or_else(|| format!("the catalog has no package `{name}`"))?;
        if !is_name(name) {
            return Err(format!("`{name}` is not a valid package name"));
        }
        // Parsed with a placeholder: the version is only known after asking the repository.
        let mut spec = parse_spec(&format!("{source}@0"))
            .map_err(|_| format!("the catalog entry of `{name}` is not a repository"))?;
        spec.name = name.to_string();
        spec.version = match version {
            Some(version) => version.to_string(),
            None => versions::newer(&spec.git, spec.member.as_deref(), "0.0.0")?
                .latest
                .ok_or_else(|| format!("`{name}` has no tagged version yet"))?,
        };
        let request = fetch::Request { git: &spec.git, member: spec.member.as_deref(), version: &spec.version };
        let fetched = fetch::fetch(&request, None, &cache::root()?.join("vendor"))?;
        let manifest = Manifest::read(&fetched.directory.join(MANIFEST))?;
        let mut package = manifest.package.ok_or_else(|| format!("`{name}` has no `[package]`"))?;
        if let Some(mark) = self.deprecated.get(name) {
            package.deprecated = Some(mark.clone());
        }
        Ok(Found { spec, package })
    }
}
