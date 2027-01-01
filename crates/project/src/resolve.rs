//! The dependency graph of the package being built.
use crate::fetch::{fetch, Request};
use crate::lock::Lock;
use crate::manifest::{Dependency, Manifest};
use crate::workspace::Shared;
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
    /// Source and version, for a package that comes from Git.
    pub origin: Option<(String, String)>,
}

pub struct Graph {
    /// The first one is the package the command was run in.
    pub packages: Vec<Package>,
    /// Workspace root, where the lockfile lives.
    pub root: PathBuf,
    /// A file that is the program in place of the first package's
    /// `source/main.ray`, such as a task.
    pub entry: Option<PathBuf>,
}

struct Resolver {
    packages: Vec<Package>,
    /// Cache entry of each package, to confine its path dependencies.
    entries: Vec<Option<PathBuf>>,
    /// Source to the version in use and who asked for it.
    versions: BTreeMap<String, (String, String)>,
    shared: Shared,
    /// Where `rayline vendor` leaves copies.
    vendor: PathBuf,
    old: Lock,
    new: Lock,
}

pub fn resolve(directory: &Path) -> Result<Graph> {
    let directory = directory.canonicalize().map_err(|e| format!("{}: {e}", directory.display()))?;
    let root = workspace_root(&directory)?;
    let manifest = Manifest::read(&directory.join(MANIFEST))?;
    let shared = Shared::read(&root)?;
    let mut members = Vec::new();
    if manifest.package.is_some() {
        members.push(directory.clone());
    }
    // At the workspace root every member takes part.
    if directory == root {
        members.extend(crate::workspace::members(&root, &manifest)?);
    }
    if members.is_empty() {
        return Err(format!("{}: missing `[package]`", directory.join(MANIFEST).display()));
    }
    let old = Lock::read(&root)?;
    let mut resolver = Resolver {
        packages: Vec::new(),
        entries: Vec::new(),
        versions: BTreeMap::new(),
        shared,
        vendor: root.join(crate::vendor::DIRECTORY),
        old,
        new: Lock::default(),
    };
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
    Ok(Graph { packages: resolver.packages, root, entry: None })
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
            // A downloaded package has its workspace references already written.
            let dependency = match entry {
                Some(_) => dependency.clone(),
                None => self.shared.concrete(directory, name, dependency)?,
            };
            let index = self.dependency(directory, entry.as_ref(), name, &dependency, stack)?;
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
            origin: None,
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
                let mut request = Request { git, member: dependency.package.as_deref(), version };
                let source = request.source();
                let forced = self.shared.manifest.overrides.iter().find(|(key, _)| normal(key) == source);
                let version = forced.map_or_else(|| version.to_string(), |(_, v)| v.clone());
                request.version = &version;
                let chain = self.chain(stack);
                if let Some((first, by)) = self.versions.get(&source).filter(|(first, _)| *first != version) {
                    return Err(format!(
                        "two versions of {source} are requested:\n  {first} by {by}\n  {version} by {chain}\n\
                         a build holds one version of each package; pick one in rayline.toml:\n  \
                         [overrides]\n  \"{source}\" = \"{version}\""
                    ));
                }
                self.versions.insert(source.clone(), (version.clone(), chain));
                let key = (source, version.clone());
                let fetched = fetch(&request, self.old.0.get(&key).map(String::as_str), &self.vendor)?;
                self.new.0.insert(key.clone(), fetched.hash);
                let entry = fetched.entry.canonicalize().map_err(|e| e.to_string())?;
                let directory = fetched.directory.canonicalize().map_err(|e| e.to_string())?;
                let index = self.visit(&directory, Some(entry), stack)?;
                self.packages[index].origin = Some(key);
                Ok(index)
            }
            _ => Err(format!("dependency `{name}`: use exactly one of `path` or `git`")),
        }
    }

    /// Who is asking, as `app -> billing`.
    fn chain(&self, stack: &[PathBuf]) -> String {
        let names = stack.iter().map(|directory| {
            let named = Manifest::read(&directory.join(MANIFEST)).ok().and_then(|m| m.package);
            named.map_or_else(|| directory.display().to_string(), |p| p.name)
        });
        names.collect::<Vec<_>>().join(" -> ")
    }
}

/// An override is written as short as a dependency is.
fn normal(key: &str) -> String {
    let (git, member) = key.split_once('#').map_or((key, None), |(g, m)| (g, Some(m)));
    Request { git, member, version: "" }.source()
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
