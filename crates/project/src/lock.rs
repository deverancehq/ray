//! `roseline.lock`: the content hash of every downloaded package.
use crate::{read, write, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

pub const LOCKFILE: &str = "roseline.lock";

#[derive(Debug, Deserialize)]
struct File {
    #[serde(default)]
    package: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    source: String,
    version: String,
    hash: String,
}

/// (source, version) to hash. The source includes `#member` for monorepos.
#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Lock(pub BTreeMap<(String, String), String>);

impl Lock {
    pub fn read(directory: &Path) -> Result<Lock> {
        let path = directory.join(LOCKFILE);
        if !path.is_file() {
            return Ok(Lock::default());
        }
        let file: File = toml::from_str(&read(&path)?).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Lock(file.package.into_iter().map(|e| ((e.source, e.version), e.hash)).collect()))
    }

    pub fn write(&self, directory: &Path) -> Result<()> {
        let mut text = String::from("# Generado por Roseline. No lo edites.\n");
        for ((source, version), hash) in &self.0 {
            let quote = |s: &str| toml::Value::String(s.to_string()).to_string();
            text.push_str(&format!(
                "\n[[package]]\nsource = {}\nversion = {}\nhash = {}\n",
                quote(source),
                quote(version),
                quote(hash)
            ));
        }
        write(&directory.join(LOCKFILE), &text)
    }
}
