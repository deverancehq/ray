//! The dependency graph of the package being built.
use crate::fetch::{fetch, Request};
use crate::lock::Lock;
use crate::manifest::{Dependency, Manifest};
use crate::{workspace_root, Result, MANIFEST};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Package {
    pub name: String,
    pub directory: PathBuf,
    pub dependencies: Vec<(String, usize)>,
    /// `None` for packages being developed.
    pub allow: Option<Vec<String>>,
    /// A workspace member whose tests run.
    pub developed: bool,
}

pub struct Graph {
    /// The first one is the package the command was run in.
    pub packages: Vec<Package>,
    /// Workspace root, where the lockfile lives.
    pub root: PathBuf,
}

struct Resolver {
    packages: Vec<Package>,
    /// Cache entry of each package, to confine its path dependencies.
    entries: Vec<Option<PathBuf>>,
    versions: BTreeMap<String, String>,
    old: Lock,
    new: Lock,
}

pub fn resolve(directory: &Path) -> Result<Graph> {
    let directory = directory.canonicalize().map_err(|e| format!("{}: {e}", directory.display()))?;
    let root = workspace_root(&directory)?;
    let manifest = Manifest::read(&directory.join(MANIFEST))?;
    let mut members = Vec::new();
    if manifest.package.is_some() {
        members.push(directory.clone());
    }
    // At the workspace root every member takes part.
    if directory == root {
        for member in manifest.workspace.iter().flat_map(|w| &w.members) {
            members.push(root.join(member).canonicalize().map_err(|e| format!("member `{member}`: {e}"))?);
        }
    }
    if members.is_empty() {
        return Err(format!("{}: missing `[package]`", directory.join(MANIFEST).display()));
    }
    let old = Lock::read(&root)?;
    let mut resolver =
        Resolver { packages: Vec::new(), entries: Vec::new(), versions: BTreeMap::new(), old, new: Lock::default() };
    let mut first = 0;
    for (position, member) in members.iter().enumerate() {
        let index = resolver.visit(member, None, &mut Vec::new())?;
        resolver.packages[index].developed = true;
        if position == 0 {
            first = index;
        }
    }
    move_to_front(&mut resolver.packages, first);
    // A member only sees part of the workspace: keep the other entries.
    if directory != root {
        for (key, hash) in &resolver.old.0 {
            resolver.new.0.entry(key.clone()).or_insert_with(|| hash.clone());
        }
    }
    if resolver.new != resolver.old {
        resolver.new.write(&root)?;
    }
    Ok(Graph { packages: resolver.packages, root })
}

impl Resolver {
    fn visit(&mut self, directory: &Path, entry: Option<PathBuf>, stack: &mut Vec<PathBuf>) -> Result<usize> {
        if stack.iter().any(|d| d == directory) {
            return Err(format!("circular dependency at {}", directory.display()));
        }
        if let Some(found) = self.packages.iter().position(|p| p.directory == directory) {
            return Ok(found);
        }
        let manifest = Manifest::read(&directory.join(MANIFEST))?;
        let Some(section) = &manifest.package else {
            return Err(format!("{}: missing `[package]`", directory.join(MANIFEST).display()));
        };
        stack.push(directory.to_path_buf());
        let mut dependencies = Vec::new();
        for (name, dependency) in &manifest.dependencies {
            let index = self.dependency(directory, entry.as_ref(), name, dependency, stack)?;
            restrict(&mut self.packages[index].allow, &dependency.allow);
            dependencies.push((name.clone(), index));
        }
        stack.pop();
        self.packages.push(Package {
            name: section.name.clone(),
            directory: directory.to_path_buf(),
            dependencies,
            allow: None,
            developed: false,
        });
        self.entries.push(entry);
        Ok(self.packages.len() - 1)
    }

    fn dependency(
        &mut self,
        from: &Path,
        entry: Option<&PathBuf>,
        name: &str,
        dependency: &Dependency,
        stack: &mut Vec<PathBuf>,
    ) -> Result<usize> {
        match (&dependency.path, &dependency.git) {
            (Some(path), None) => {
                let target = from.join(path).canonicalize().map_err(|e| format!("dependency `{name}`: {path}: {e}"))?;
                if entry.is_some_and(|entry| !target.starts_with(entry)) {
                    return Err(format!("dependency `{name}`: leaves its package"));
                }
                self.visit(&target, entry.cloned(), stack)
            }
            (None, Some(git)) => {
                let version =
                    dependency.version.as_deref().ok_or_else(|| format!("dependency `{name}`: missing `version`"))?;
                let request = Request { git, member: dependency.package.as_deref(), version };
                let source = request.source();
                let previous = self.versions.insert(source.clone(), version.to_string());
                if previous.as_deref().is_some_and(|p| p != version) {
                    return Err(format!(
                        "two versions of {source} are requested: {} and {version}",
                        previous.unwrap_or_default()
                    ));
                }
                let key = (source, version.to_string());
                let fetched = fetch(&request, self.old.0.get(&key).map(String::as_str))?;
                self.new.0.insert(key, fetched.hash);
                let entry = fetched.entry.canonicalize().map_err(|e| e.to_string())?;
                let directory = fetched.directory.canonicalize().map_err(|e| e.to_string())?;
                self.visit(&directory, Some(entry), stack)
            }
            _ => Err(format!("dependency `{name}`: use exactly one of `path` or `git`")),
        }
    }
}

/// Every dependent limits the package: keep what all of them allow.
fn restrict(current: &mut Option<Vec<String>>, granted: &[String]) {
    let covered = |list: &[String], item: &str| {
        list.iter().any(|a| a == item || item.strip_prefix(a.as_str()).is_some_and(|rest| rest.starts_with(':')))
    };
    *current = Some(match current.take() {
        None => granted.to_vec(),
        Some(previous) => {
            let mut both: Vec<String> = previous.iter().filter(|p| covered(granted, p)).cloned().collect();
            both.extend(granted.iter().filter(|g| covered(&previous, g) && !previous.contains(g)).cloned());
            both
        }
    });
}

/// Dependencies are visited first; the package being built must be number 0.
fn move_to_front(packages: &mut [Package], first: usize) {
    packages.swap(0, first);
    for package in packages {
        for (_, index) in &mut package.dependencies {
            if *index == 0 {
                *index = first;
            } else if *index == first {
                *index = 0;
            }
        }
    }
}
