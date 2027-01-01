//! Changes to manifests that keep comments and order.
use crate::manifest::Dependency;
use crate::{read, write, Result, MANIFEST};
use std::path::Path;
use toml_edit::{DocumentMut, InlineTable, Item, Value};

fn open(directory: &Path) -> Result<DocumentMut> {
    let path = directory.join(MANIFEST);
    read(&path)?.parse().map_err(|e| format!("{}: {e}", path.display()))
}

/// Takes `name` out of `[dependencies]`; whether it was there.
pub fn remove(directory: &Path, name: &str) -> Result<bool> {
    let mut document = open(directory)?;
    let Some(table) = document.get_mut("dependencies").and_then(Item::as_table_like_mut) else { return Ok(false) };
    if table.remove(name).is_none() {
        return Ok(false);
    }
    write(&directory.join(MANIFEST), &document.to_string())?;
    Ok(true)
}

/// Writes the version of `name`, in `[dependencies]` or, with `shared`, in
/// `[workspace.dependencies]`.
pub fn set_version(directory: &Path, name: &str, version: &str, shared: bool) -> Result<()> {
    let mut document = open(directory)?;
    let table = if shared {
        document.get_mut("workspace").and_then(|w| w.get_mut("dependencies"))
    } else {
        document.get_mut("dependencies")
    };
    let entry = table.and_then(|t| t.get_mut(name)).and_then(Item::as_table_like_mut);
    let entry = entry.ok_or_else(|| format!("`{name}` is not a dependency of {}", directory.display()))?;
    match entry.get_mut("version").and_then(Item::as_value_mut) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = Value::from(version);
            *old.decor_mut() = decor;
        }
        None => return Err(format!("`{name}` has no version to change")),
    }
    write(&directory.join(MANIFEST), &document.to_string())
}

/// Replaces entries of the manifest of a stored copy, which is read-only.
pub fn replace_dependencies(directory: &Path, entries: &[(String, Dependency)]) -> Result<()> {
    let mut document = open(directory)?;
    for (name, dependency) in entries {
        let mut entry = InlineTable::new();
        let fields = [
            ("git", &dependency.git),
            ("path", &dependency.path),
            ("package", &dependency.package),
            ("version", &dependency.version),
        ];
        for (key, value) in fields {
            if let Some(value) = value {
                entry.insert(key, value.as_str().into());
            }
        }
        if !dependency.allow.is_empty() {
            entry.insert("allow", Value::Array(dependency.allow.iter().map(String::as_str).collect()));
        }
        document["dependencies"][name.as_str()] = Item::Value(Value::InlineTable(entry));
    }
    let path = directory.join(MANIFEST);
    // A new file in place of the read-only one, which is then made so too.
    std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    write(&path, &document.to_string())?;
    let mut permissions = std::fs::metadata(&path).map_err(|e| e.to_string())?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).map_err(|e| e.to_string())
}
