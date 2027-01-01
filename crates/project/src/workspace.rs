//! The members of a workspace, what they share and which of them a command is
//! asked to act on.
use crate::manifest::{Dependency, Manifest};
use crate::{find_root, Result, MANIFEST};
use std::path::{Path, PathBuf};

/// Directories of the members, sorted and without repeats. `*` in a pattern
/// stands for part of one folder name, and `!pattern` leaves folders out.
pub fn members(root: &Path, manifest: &Manifest) -> Result<Vec<PathBuf>> {
    let Some(workspace) = &manifest.workspace else { return Ok(Vec::new()) };
    let mut found: Vec<PathBuf> = Vec::new();
    for pattern in &workspace.members {
        match pattern.strip_prefix('!') {
            Some(excluded) => {
                let excluded = expand(root, excluded)?;
                found.retain(|member| !excluded.contains(member));
            }
            None => {
                let matched = expand(root, pattern)?;
                if matched.is_empty() && !pattern.contains('*') {
                    return Err(format!("member `{pattern}` has no `{MANIFEST}`"));
                }
                for member in matched {
                    if !found.contains(&member) {
                        found.push(member);
                    }
                }
            }
        }
    }
    Ok(found)
}

/// The package directories a pattern names, never outside the workspace.
fn expand(root: &Path, pattern: &str) -> Result<Vec<PathBuf>> {
    let mut directories = vec![root.to_path_buf()];
    for part in pattern.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part == ".." {
            return Err(format!("member `{pattern}` leaves the workspace"));
        }
        let mut next = Vec::new();
        for directory in directories {
            if !part.contains('*') {
                next.push(directory.join(part));
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&directory) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                if !name.starts_with('.') && name != "target" && matches(part, name) && entry.path().is_dir() {
                    next.push(entry.path());
                }
            }
        }
        next.sort();
        directories = next;
    }
    let mut found = Vec::new();
    for directory in directories.into_iter().filter(|d| d.join(MANIFEST).is_file()) {
        let directory = directory.canonicalize().map_err(|e| format!("member `{pattern}`: {e}"))?;
        if !directory.starts_with(root) {
            return Err(format!("member `{pattern}` leaves the workspace"));
        }
        found.push(directory);
    }
    Ok(found)
}

/// `*` stands for any run of characters.
pub fn matches(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((head, tail)) => name.strip_prefix(head).is_some_and(|rest| {
            (0..=rest.len()).filter(|&i| rest.is_char_boundary(i)).any(|i| matches(tail, &rest[i..]))
        }),
    }
}

/// What the members of one repository share.
pub struct Shared {
    pub root: PathBuf,
    pub manifest: Manifest,
    /// Name and directory of every member that is a package.
    pub members: Vec<(String, PathBuf)>,
}

impl Shared {
    pub fn read(root: &Path) -> Result<Shared> {
        let manifest = Manifest::read(&root.join(MANIFEST))?;
        let mut named: Vec<(String, PathBuf)> = Vec::new();
        for directory in members(root, &manifest)? {
            let Some(package) = Manifest::read(&directory.join(MANIFEST))?.package else { continue };
            if let Some((_, other)) = named.iter().find(|(name, _)| *name == package.name) {
                return Err(format!(
                    "two members are called `{}`: {} and {}",
                    package.name,
                    other.display(),
                    directory.display()
                ));
            }
            named.push((package.name, directory));
        }
        Ok(Shared { root: root.to_path_buf(), manifest, members: named })
    }

    /// What `{ workspace = true }` stands for in the manifest of `from`: the
    /// entry of `[workspace.dependencies]`, or else the member of that name.
    pub fn concrete(&self, from: &Path, name: &str, dependency: &Dependency) -> Result<Dependency> {
        if dependency.workspace != Some(true) {
            return Ok(dependency.clone());
        }
        if dependency.git.is_some() || dependency.path.is_some() || dependency.version.is_some() {
            return Err(format!("dependency `{name}`: with `workspace = true`, only `allow` is written here"));
        }
        let shared = self.manifest.workspace.as_ref().and_then(|w| w.dependencies.get(name));
        let mut found = match shared {
            Some(shared) if shared.workspace == Some(true) => {
                return Err(format!("`[workspace.dependencies]`: `{name}` cannot point to itself"))
            }
            Some(shared) => {
                let mut found = shared.clone();
                // Paths are written from the root.
                if let Some(path) = &found.path {
                    found.path = Some(relative(from, &self.root.join(path)));
                }
                found
            }
            None => {
                let member = self.members.iter().find(|(member, _)| member == name).ok_or_else(|| {
                    format!("dependency `{name}`: not in `[workspace.dependencies]` and no member is called so")
                })?;
                Dependency { path: Some(relative(from, &member.1)), ..dependency.clone() }
            }
        };
        found.workspace = None;
        if !dependency.allow.is_empty() {
            found.allow = dependency.allow.clone();
        }
        Ok(found)
    }

    /// The members a `--filter` names: `name` (`*` allowed), `name...` with what
    /// it uses, `...name` with who uses it, and `!name` to leave some out. The
    /// result is ordered so that each one comes after what it uses.
    pub fn select(&self, filters: &[String]) -> Result<Vec<(String, PathBuf)>> {
        let uses = self.uses()?;
        let count = self.members.len();
        let mut chosen = vec![false; count];
        let only_excludes = filters.iter().all(|f| f.starts_with('!'));
        if only_excludes {
            chosen = vec![true; count];
        }
        for filter in filters {
            let (exclude, filter) = match filter.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, filter.as_str()),
            };
            let (dependents, filter) = match filter.strip_prefix("...") {
                Some(rest) => (true, rest),
                None => (false, filter),
            };
            let (dependencies, pattern) = match filter.strip_suffix("...") {
                Some(rest) => (true, rest),
                None => (false, filter),
            };
            let named: Vec<usize> = (0..count).filter(|&i| matches(pattern, &self.members[i].0)).collect();
            if named.is_empty() {
                return Err(format!("no member matches `{pattern}`"));
            }
            let mut selected = vec![false; count];
            let mut pending = named.clone();
            while let Some(index) = pending.pop() {
                if std::mem::replace(&mut selected[index], true) {
                    continue;
                }
                if dependencies {
                    pending.extend(&uses[index]);
                }
            }
            let mut pending = if dependents { named } else { Vec::new() };
            while let Some(index) = pending.pop() {
                let users: Vec<usize> = (0..count).filter(|&user| uses[user].contains(&index)).collect();
                for user in users {
                    if !std::mem::replace(&mut selected[user], true) {
                        pending.push(user);
                    }
                }
            }
            for index in (0..count).filter(|&i| selected[i]) {
                chosen[index] = !exclude;
            }
        }
        let mut order = Vec::new();
        let mut seen = vec![false; count];
        for index in 0..count {
            visit(index, &uses, &mut seen, &mut order);
        }
        Ok(order.into_iter().filter(|&i| chosen[i]).map(|i| self.members[i].clone()).collect())
    }

    /// For each member, the members it depends on.
    fn uses(&self) -> Result<Vec<Vec<usize>>> {
        let mut uses = Vec::new();
        for (_, directory) in &self.members {
            let manifest = Manifest::read(&directory.join(MANIFEST))?;
            let mut found = Vec::new();
            for (name, dependency) in &manifest.dependencies {
                let dependency = self.concrete(directory, name, dependency)?;
                let Some(path) = dependency.path else { continue };
                let Ok(target) = directory.join(path).canonicalize() else { continue };
                found.extend(self.members.iter().position(|(_, d)| *d == target));
            }
            uses.push(found);
        }
        Ok(uses)
    }
}

fn visit(index: usize, uses: &[Vec<usize>], seen: &mut [bool], order: &mut Vec<usize>) {
    if std::mem::replace(&mut seen[index], true) {
        return;
    }
    for &used in &uses[index] {
        visit(used, uses, seen, order);
    }
    order.push(index);
}

/// The way from one directory to another, as written in a manifest.
fn relative(from: &Path, to: &Path) -> String {
    let to = to.canonicalize().unwrap_or_else(|_| to.to_path_buf());
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut path = PathBuf::new();
    for _ in same..from.len() {
        path.push("..");
    }
    for part in &to[same..] {
        path.push(part);
    }
    path.to_string_lossy().into_owned()
}

/// The shared part of the workspace that `directory` belongs to.
pub fn shared(directory: &Path) -> Result<Shared> {
    let directory = find_root(directory).ok_or_else(|| format!("there is no `{MANIFEST}` here"))?;
    Shared::read(&crate::workspace_root(&directory)?)
}
