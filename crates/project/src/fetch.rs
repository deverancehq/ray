//! Downloads a tagged package from Git into the cache.
use crate::manifest::{is_name, Manifest};
use crate::{cache, Result, MANIFEST};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A request for one package of a repository.
pub struct Request<'a> {
    pub git: &'a str,
    pub member: Option<&'a str>,
    pub version: &'a str,
}

impl Request<'_> {
    /// Shorthands are expanded, so both spellings are one package.
    pub fn source(&self) -> String {
        match self.member {
            Some(member) => format!("{}#{member}", expand(self.git)),
            None => expand(self.git),
        }
    }
}

pub struct Fetched {
    /// Directory of the package inside the cache.
    pub directory: PathBuf,
    /// Cache entry; path dependencies may not leave it.
    pub entry: PathBuf,
    pub hash: String,
}

fn open(entry: PathBuf, hash: String) -> Result<Fetched> {
    let relative = crate::read(&entry.with_extension("package"))?;
    Ok(Fetched { directory: entry.join(relative.trim()), entry, hash })
}

/// Uses the cache when `locked` is there and intact; downloads otherwise.
pub fn fetch(request: &Request, locked: Option<&str>) -> Result<Fetched> {
    let store = cache::root()?.join("packages");
    if let Some(hash) = locked {
        let entry = store.join(hash);
        if entry.is_dir() {
            if cache::hash(&entry)? != hash {
                return Err(format!(
                    "the cached copy of {} was modified: delete {}",
                    request.source(),
                    entry.display()
                ));
            }
            return open(entry, hash.to_string());
        }
    }
    let version = request.version;
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c)) {
        return Err(format!("invalid version: `{version}`"));
    }
    std::fs::create_dir_all(&store).map_err(|e| e.to_string())?;
    let work = store.join(format!(".download-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let result = download(request, &work, &store);
    let _ = std::fs::remove_dir_all(&work);
    let (entry, hash) = result?;
    if let Some(expected) = locked {
        if expected != hash {
            return Err(format!(
                "{} {version} does not match roseline.lock: the published content changed",
                request.source()
            ));
        }
    }
    open(entry, hash)
}

fn clone(url: &str, tag: &str, into: &Path) -> bool {
    Command::new("git")
        .args(["-c", "core.hooksPath=/dev/null", "-c", "protocol.ext.allow=never", "-c", "advice.detachedHead=false"])
        .args(["clone", "--quiet", "--depth", "1", "--no-recurse-submodules", "--branch", tag, "--"])
        .arg(url)
        .arg(into)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `github/a/b` stands for `github.com/a/b`.
const PROVIDERS: &[(&str, &str)] = &[
    ("github", "github.com"),
    ("gitlab", "gitlab.com"),
    ("bitbucket", "bitbucket.org"),
    ("codeberg", "codeberg.org"),
    ("sourcehut", "git.sr.ht"),
    ("gitea", "gitea.com"),
    ("gitee", "gitee.com"),
    ("huggingface", "huggingface.co"),
];

fn expand(git: &str) -> String {
    let shorthand = git.split_once('/').and_then(|(name, path)| {
        let host = PROVIDERS.iter().find(|p| p.0 == name)?.1;
        Some(format!("{host}/{path}"))
    });
    shorthand.unwrap_or_else(|| git.to_string())
}

/// `github.com/a/b` is shorthand for its HTTPS URL.
fn url(git: &str) -> String {
    if git.contains("://") || git.starts_with('/') || git.contains('@') {
        git.to_string()
    } else {
        format!("https://{git}")
    }
}

fn download(request: &Request, work: &Path, store: &Path) -> Result<(PathBuf, String)> {
    let url = url(&expand(request.git));
    let version = request.version;
    let tags = match request.member {
        Some(member) => vec![format!("{member}@{version}")],
        None => vec![format!("v{version}"), version.to_string()],
    };
    let repository = work.join("repository");
    if !tags.iter().any(|tag| {
        let _ = std::fs::remove_dir_all(&repository);
        clone(&url, tag, &repository)
    }) {
        return Err(format!("could not download {url} with tag {}", tags.join(" or ")));
    }
    let repository = repository.canonicalize().map_err(|e| e.to_string())?;
    let member = match request.member {
        Some(name) => find_member(&repository, name)?,
        None => repository.clone(),
    };

    // Keep the package and the local packages it depends on, nothing else.
    let tree = work.join("tree");
    let mut pending = vec![member.clone()];
    let mut copied = Vec::new();
    while let Some(directory) = pending.pop() {
        if copied.contains(&directory) {
            continue;
        }
        let manifest = Manifest::read(&directory.join(MANIFEST))?;
        for dependency in manifest.dependencies.values().filter_map(|d| d.path.as_ref()) {
            let target = directory.join(dependency).canonicalize().map_err(|e| format!("{dependency}: {e}"))?;
            if !target.starts_with(&repository) {
                return Err(format!("`{dependency}` leaves the repository"));
            }
            pending.push(target);
        }
        let relative = directory.strip_prefix(&repository).map_err(|e| e.to_string())?;
        cache::copy(&directory, &tree.join(relative))?;
        copied.push(directory);
    }
    let relative = member.strip_prefix(&repository).map_err(|e| e.to_string())?.to_string_lossy().into_owned();
    let hash = cache::hash(&tree)?;
    let entry = store.join(&hash);
    if !entry.exists() {
        std::fs::rename(&tree, &entry).map_err(|e| e.to_string())?;
    }
    let pointer = entry.with_extension("package");
    crate::write(&pointer, &relative)?;
    Ok((entry, hash))
}

fn find_member(repository: &Path, name: &str) -> Result<PathBuf> {
    if !is_name(name) {
        return Err(format!("invalid package name: `{name}`"));
    }
    let manifest = Manifest::read(&repository.join(MANIFEST))?;
    let members = manifest.workspace.map(|w| w.members).unwrap_or_default();
    for member in members {
        let Ok(directory) = repository.join(&member).canonicalize() else { continue };
        if !directory.starts_with(repository) {
            continue;
        }
        let manifest = Manifest::read(&directory.join(MANIFEST))?;
        if manifest.package.is_some_and(|p| p.name == name) {
            return Ok(directory);
        }
    }
    Err(format!("the repository has no package `{name}` in its workspace"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_shorthands_become_https_urls() {
        assert_eq!(url(&expand("github/a/b")), "https://github.com/a/b");
        assert_eq!(url(&expand("sourcehut/~a/b")), "https://git.sr.ht/~a/b");
        for untouched in ["github.com/a/b", "https://example.com/a", "/srv/github/a", "git@github.com:a/b"] {
            assert_eq!(expand(untouched), untouched);
        }
    }
}
