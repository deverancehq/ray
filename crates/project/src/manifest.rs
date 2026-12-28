use crate::{read, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Option<PackageSection>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,
    pub workspace: Option<Workspace>,
    #[serde(default)]
    pub hooks: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageSection {
    pub name: String,
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    pub members: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub git: Option<String>,
    pub path: Option<String>,
    pub version: Option<String>,
    /// Member name inside a monorepo.
    pub package: Option<String>,
    /// Permissions it may use, as `name` or `network:host`.
    #[serde(default)]
    pub allow: Vec<String>,
}

/// Names usable in `import`.
pub fn is_name(name: &str) -> bool {
    !matches!(name, rose_check::OWN_PREFIX | "app" | "std" | "")
        && rose_library::LIBRARIES.iter().all(|l| l.0 != name)
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
}

impl Manifest {
    pub fn read(path: &Path) -> Result<Self> {
        let manifest: Manifest = toml::from_str(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
        for name in manifest.dependencies.keys() {
            if !is_name(name) {
                return Err(format!(
                    "{}: `{name}` is not a valid dependency name (letters, numbers and _)",
                    path.display()
                ));
            }
        }
        Ok(manifest)
    }
}
