//! Git hooks declared in the manifest. Only `rayline` commands, installed
//! when asked, and never those of a dependency.
use crate::manifest::Manifest;
use crate::{write, Result, MANIFEST};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

const MARKER: &str = "# installed by rayline";
const HOOKS: &[&str] = &["pre-commit", "pre-push"];
const COMMANDS: &[&str] = &["check", "format", "test", "build"];

pub fn install(directory: &Path, rayline: &Path) -> Result<Vec<String>> {
    let manifest = Manifest::read(&directory.join(MANIFEST))?;
    if manifest.hooks.is_empty() {
        return Err("there are no `[hooks]` in rayline.toml".into());
    }
    let git = directory.ancestors().map(|d| d.join(".git")).find(|g| g.is_dir());
    let git = git.ok_or("this is not a git repository")?;
    let quoted = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let mut scripts = Vec::new();
    for (hook, commands) in &manifest.hooks {
        if !HOOKS.contains(&hook.as_str()) {
            return Err(format!("hook `{hook}` is not supported: {}", HOOKS.join(", ")));
        }
        let mut script = format!("#!/bin/sh\n{MARKER}\nset -e\ncd {}\n", quoted(&directory.to_string_lossy()));
        for command in commands {
            let words: Vec<&str> = command.split_whitespace().collect();
            let safe = words.iter().all(|w| w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
            if !safe || !words.first().is_some_and(|w| COMMANDS.contains(w)) {
                return Err(format!("`{command}` is not allowed: only rayline's {}", COMMANDS.join(", ")));
            }
            script.push_str(&format!("{} {}\n", quoted(&rayline.to_string_lossy()), words.join(" ")));
        }
        let path = git.join("hooks").join(hook);
        if std::fs::read_to_string(&path).is_ok_and(|old| !old.contains(MARKER)) {
            return Err(format!("{} already exists and was not installed by rayline", path.display()));
        }
        scripts.push((hook.clone(), path, script));
    }
    let mut installed = Vec::new();
    for (hook, path, script) in scripts {
        std::fs::create_dir_all(git.join("hooks")).map_err(|e| e.to_string())?;
        write(&path, &script)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
        installed.push(hook);
    }
    Ok(installed)
}
