//! What `check` can skip: a module is unchanged when neither its source nor
//! the public face of anything it imports has moved since it passed.
use crate::Loaded;
use ray_syntax::ast::ItemKind;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

pub struct Incremental {
    file: PathBuf,
    /// Per module: its identity and the hash of all it depends on.
    modules: Vec<(String, String)>,
    previous: BTreeMap<String, String>,
}

/// The signatures of a module: what its importers can see.
fn interface(loaded: &Loaded, module: usize) -> String {
    let module = &loaded.input.modules[module];
    let text = &loaded.map.file(module.file).text;
    let mut out = String::new();
    for import in &module.ast.imports {
        out.push_str(&import.path.join("."));
        out.push('\n');
    }
    for item in &module.ast.items {
        let end = match &item.kind {
            // A constant is copied into its users: its value is part of the face.
            ItemKind::Type(_) | ItemKind::Constant { .. } => item.span.end,
            // Its body is checked again for each type a caller gives it.
            ItemKind::Function(f) if !f.type_params.is_empty() => item.span.end,
            ItemKind::Function(f) => f.signature_end,
            ItemKind::Test(_) => continue,
        };
        out.push_str(&text[item.span.start as usize..end as usize]);
        out.push('\n');
    }
    out
}

/// Changes with every build of the compiler, without hashing the executable.
fn compiler() -> String {
    format!("{} {}", env!("CARGO_PKG_VERSION"), ray_source::BUILD_ID)
}

const VERSION: &str = "# rayline-check-cache v3";

impl Incremental {
    /// Marks the unchanged modules of `loaded`.
    pub fn plan(root: &Path, loaded: &mut Loaded) -> Self {
        let file = root.join("target/ray/check-cache");
        let raw = std::fs::read_to_string(&file).unwrap_or_default();
        let previous: BTreeMap<String, String> = raw
            .lines()
            .next()
            .filter(|line| *line == VERSION)
            .map(|_| {
                raw.lines()
                    .skip(1)
                    .filter_map(|l| l.split_once(' ').map(|(hash, name)| (name.to_string(), hash.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let imports = ray_check::imports_of(&loaded.input);
        let interfaces: Vec<String> = (0..imports.len()).map(|m| interface(loaded, m)).collect();
        let compiler = compiler();

        let modules: Vec<(String, String)> = loaded
            .input
            .modules
            .iter()
            .enumerate()
            .map(|(index, module)| {
                let mut seen = BTreeSet::new();
                let mut pending = imports[index].clone();
                while let Some(next) = pending.pop() {
                    if seen.insert(next) {
                        pending.extend(&imports[next]);
                    }
                }
                let mut hash = Sha256::new();
                for part in [&compiler, &loaded.map.file(module.file).text] {
                    hash.update((part.len() as u64).to_le_bytes());
                    hash.update(part);
                }
                for dependency in seen {
                    hash.update((interfaces[dependency].len() as u64).to_le_bytes());
                    hash.update(&interfaces[dependency]);
                    // Library bodies matter even when their signatures do not change.
                    if Some(loaded.input.modules[dependency].package) == loaded.input.library_package {
                        let body = &loaded.map.file(loaded.input.modules[dependency].file).text;
                        hash.update((body.len() as u64).to_le_bytes());
                        hash.update(body);
                    }
                }
                let hash = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
                let package = &loaded.input.packages[module.package].name;
                (format!("{package}/{}", module.path.join(".")), hash)
            })
            .collect();

        let plan = Incremental { file, modules, previous };
        loaded.input.unchanged = plan
            .modules
            .iter()
            .enumerate()
            .filter(|(i, (name, hash))| Some(*i) != loaded.input.prelude && plan.previous.get(name) == Some(hash))
            .map(|(i, _)| i)
            .collect();
        plan
    }

    /// Records the modules without diagnostics. A cache that cannot be written
    /// only costs time, so failures are ignored.
    pub fn save(&self, failed: &HashSet<usize>) {
        let mut lines = String::from(VERSION);
        lines.push('\n');
        for (i, (name, hash)) in self.modules.iter().enumerate() {
            if !failed.contains(&i) {
                lines.push_str(&format!("{hash} {name}\n"));
            }
        }
        if let Some(parent) = self.file.parent() {
            let _ = std::fs::create_dir_all(parent);
            let partial = self.file.with_extension(format!("tmp.{}", std::process::id()));
            if std::fs::write(&partial, lines).is_ok() {
                let _ = std::fs::rename(&partial, &self.file);
            }
        }
    }
}
