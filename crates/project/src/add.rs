//! `roseline add`: edits the manifest keeping comments and order.
use crate::manifest::is_name;
use crate::{read, write, Result, MANIFEST};
use std::path::Path;
use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};

pub struct Spec {
    pub name: String,
    pub git: String,
    pub member: Option<String>,
    pub version: String,
}

/// `host/owner/repository[#member]@version`
pub fn parse_spec(spec: &str) -> Result<Spec> {
    let usage = "usa `roseline add host/usuario/repo@1.2.0` (o `repo#paquete@1.2.0` para un monorepo)";
    let (source, version) = spec.rsplit_once('@').ok_or(usage)?;
    let (git, member) = match source.split_once('#') {
        Some((git, member)) => (git, Some(member.to_string())),
        None => (source, None),
    };
    let last = git.trim_end_matches('/').rsplit('/').next().unwrap_or_default().trim_end_matches(".git");
    let name = member.clone().unwrap_or_else(|| last.replace('-', "_"));
    if git.is_empty() || git.starts_with('-') || version.is_empty() || !is_name(&name) {
        return Err(usage.into());
    }
    Ok(Spec { name, git: git.to_string(), member, version: version.to_string() })
}

/// Writes the dependency; returns the previous manifest to restore on failure.
pub fn add(directory: &Path, spec: &Spec, allow: &[String]) -> Result<String> {
    let path = directory.join(MANIFEST);
    let before = read(&path)?;
    let mut document: DocumentMut = before.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    let table = document.entry("dependencies").or_insert(Item::Table(Table::new()));
    let table = table.as_table_mut().ok_or("`dependencies` no es una tabla")?;
    let mut entry = InlineTable::new();
    entry.insert("git", spec.git.as_str().into());
    if let Some(member) = &spec.member {
        entry.insert("package", member.as_str().into());
    }
    entry.insert("version", spec.version.as_str().into());
    if !allow.is_empty() {
        entry.insert("allow", Value::Array(allow.iter().map(String::as_str).collect()));
    }
    table.insert(&spec.name, Item::Value(Value::InlineTable(entry)));
    write(&path, &document.to_string())?;
    Ok(before)
}
