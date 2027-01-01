//! What `check` can skip: a module is unchanged when neither its source nor
//! the public face of anything it imports has moved since it passed.
use crate::Loaded;
use ray_syntax::ast::ItemKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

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
        out.push_str(if item.public { "public\n" } else { "private\n" });
        out.push_str(&text[item.span.start as usize..end as usize]);
        out.push('\n');
        if let ItemKind::Function(f) = &item.kind {
            for permission in &f.uses {
                out.push_str(&permission.name);
                if let Some(host) = &permission.host {
                    out.push_str(host);
                }
                out.push('\n');
            }
            if f.native {
                out.push_str("native\n");
            }
            if let Some(foreign) = &f.foreign {
                out.push_str(foreign.library.as_deref().unwrap_or_default());
                out.push('\n');
            }
        }
    }
    out
}

fn hash_parts(parts: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn feed(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

/// Changes with every build of the compiler, without hashing the executable.
fn compiler() -> String {
    format!("{} {}", env!("CARGO_PKG_VERSION"), ray_source::BUILD_ID)
}

const FACE_VERSION: &str = "rayline-interface-cache-v1";
const CHECK_VERSION: &str = "# rayline-check-cache v5";

#[derive(Clone, Serialize, Deserialize)]
struct Face {
    name: String,
    content: String,
    interface: String,
}

#[derive(Serialize, Deserialize)]
struct FaceFile {
    version: String,
    faces: Vec<Face>,
}

/// Content and interface hashes aligned with the loaded modules.
pub struct ModuleHashes {
    pub names: Vec<String>,
    pub content: Vec<String>,
    pub interface: Vec<String>,
}

fn face_path(root: &Path) -> PathBuf {
    root.join("build/interface-cache")
}

/// Content hash used by the interface cache (compiler + source text).
pub(crate) fn content_hash(text: &str) -> String {
    hash_parts(&[compiler().as_bytes(), text.as_bytes()])
}

/// Previously cached content hash of every module by identity.
pub(crate) fn previous_contents(root: &Path) -> HashMap<String, String> {
    if std::env::var_os("RAYLINE_NO_CACHE").is_some() {
        return HashMap::new();
    }
    read_faces(root).into_iter().map(|(name, face)| (name, face.content)).collect()
}

fn read_faces(root: &Path) -> BTreeMap<String, Face> {
    let Ok(bytes) = std::fs::read(face_path(root)) else { return BTreeMap::new() };
    let Ok(file) = bincode::deserialize::<FaceFile>(&bytes) else { return BTreeMap::new() };
    if file.version != FACE_VERSION {
        return BTreeMap::new();
    }
    file.faces.into_iter().map(|face| (face.name.clone(), face)).collect()
}

fn write_faces(root: &Path, faces: &[Face]) {
    let path = face_path(root);
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let file = FaceFile { version: FACE_VERSION.into(), faces: faces.to_vec() };
    let Ok(bytes) = bincode::serialize(&file) else { return };
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&temporary, bytes).is_ok() && std::fs::rename(&temporary, &path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Everything that shapes the program beyond function bodies and tests.
pub fn structure_hash(loaded: &Loaded, module: usize) -> String {
    let mut parts = vec![interface(loaded, module)];
    let mut extra = String::new();
    let source = &loaded.map.file(loaded.input.modules[module].file).text;
    for import in &loaded.input.modules[module].ast.imports {
        let start = import.span.start as usize;
        let end = import.span.end as usize;
        if start <= end && end <= source.len() {
            extra.push_str("import:");
            extra.push_str(&source[start..end]);
            extra.push('\n');
        }
    }
    for item in &loaded.input.modules[module].ast.items {
        if let Some(doc) = &item.doc {
            extra.push_str("doc:");
            extra.push_str(doc);
            extra.push('\n');
        }
        match &item.kind {
            ItemKind::Test(f) => {
                extra.push_str("test:");
                extra.push_str(&f.name);
                extra.push('\n');
                for permission in &f.uses {
                    extra.push_str(&permission.name);
                    if let Some(host) = &permission.host {
                        extra.push_str(host);
                    }
                    extra.push('\n');
                }
            }
            ItemKind::Function(f) => {
                if let Some(foreign) = &f.foreign {
                    extra.push_str("foreign:");
                    extra.push_str(foreign.library.as_deref().unwrap_or_default());
                    extra.push('\n');
                }
            }
            _ => {}
        }
    }
    parts.push(extra);
    let refs: Vec<&[u8]> = parts.iter().map(String::as_bytes).collect();
    hash_parts(&refs)
}

/// Hashes module contents and public faces, reusing unchanged faces from disk.
pub fn module_hashes(root: &Path, loaded: &Loaded) -> ModuleHashes {
    let previous = if std::env::var_os("RAYLINE_NO_CACHE").is_some() { BTreeMap::new() } else { read_faces(root) };
    let compiler = compiler();
    let mut faces = Vec::with_capacity(loaded.input.modules.len());
    let mut names = Vec::with_capacity(loaded.input.modules.len());
    let mut content_hashes = Vec::with_capacity(loaded.input.modules.len());
    let mut interfaces = Vec::with_capacity(loaded.input.modules.len());
    let mut changed = previous.len() != loaded.input.modules.len();
    for (index, module) in loaded.input.modules.iter().enumerate() {
        let package = &loaded.input.packages[module.package].name;
        let name = format!("{package}/{}", module.path.join("."));
        let text = &loaded.map.file(module.file).text;
        let content = hash_parts(&[compiler.as_bytes(), text.as_bytes()]);
        let interface = match previous.get(&name) {
            Some(old) if old.content == content => old.interface.clone(),
            _ => hash_parts(&[interface(loaded, index).as_bytes()]),
        };
        if previous.get(&name).is_none_or(|old| old.content != content || old.interface != interface) {
            changed = true;
        }
        names.push(name.clone());
        content_hashes.push(content.clone());
        interfaces.push(interface.clone());
        faces.push(Face { name, content, interface });
    }
    if std::env::var_os("RAYLINE_NO_CACHE").is_none() && changed {
        write_faces(root, &faces);
    }
    ModuleHashes { names, content: content_hashes, interface: interfaces }
}

pub struct Incremental {
    file: PathBuf,
    /// (module identity, combined hash)
    modules: Vec<(String, String)>,
}

impl Incremental {
    /// Marks the unchanged modules of `loaded`.
    pub fn plan(root: &Path, loaded: &mut Loaded) -> Self {
        let file = root.join("build/check-cache");
        let raw = std::fs::read_to_string(&file).unwrap_or_default();
        let previous: BTreeMap<String, String> = raw
            .lines()
            .next()
            .filter(|line| *line == CHECK_VERSION)
            .map(|_| {
                raw.lines()
                    .skip(1)
                    .filter_map(|line| {
                        let (combined, name) = line.split_once(' ')?;
                        Some((name.to_string(), combined.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let hashes = module_hashes(root, loaded);
        let imports = ray_check::imports_of(&loaded.input);
        let compiler = compiler();
        let library = loaded.input.library_package;

        let mut modules: Vec<(String, String)> = Vec::with_capacity(loaded.input.modules.len());
        for index in 0..loaded.input.modules.len() {
            let mut seen = BTreeSet::new();
            let mut pending = imports[index].clone();
            while let Some(next) = pending.pop() {
                if seen.insert(next) {
                    pending.extend(&imports[next]);
                }
            }
            let mut hash = Sha256::new();
            feed(&mut hash, compiler.as_bytes());
            feed(&mut hash, hashes.content[index].as_bytes());
            let parent = ray_check::parent_of(&loaded.input, index);
            for dependency in seen {
                feed(&mut hash, hashes.interface[dependency].as_bytes());
                // A test file sees the private side of its module.
                if Some(dependency) == parent {
                    feed(&mut hash, hashes.content[dependency].as_bytes());
                }
                // Library bodies matter even when their signatures do not change.
                if Some(loaded.input.modules[dependency].package) == library {
                    feed(&mut hash, hashes.content[dependency].as_bytes());
                }
            }
            let combined: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
            modules.push((hashes.names[index].clone(), combined));
        }

        loaded.input.unchanged = modules
            .iter()
            .enumerate()
            .filter(|(i, (name, combined))| {
                Some(*i) != loaded.input.prelude && previous.get(name).is_some_and(|old| old == combined)
            })
            .map(|(i, _)| i)
            .collect();
        Incremental { file, modules }
    }

    /// Records the modules without diagnostics. A cache that cannot be written
    /// only costs time, so failures are ignored.
    pub fn save(&self, failed: &HashSet<usize>) {
        let mut lines = String::from(CHECK_VERSION);
        lines.push('\n');
        for (i, (name, combined)) in self.modules.iter().enumerate() {
            if !failed.contains(&i) {
                lines.push_str(&format!("{combined} {name}\n"));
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
