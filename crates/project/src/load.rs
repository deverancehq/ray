//! Reads and parses every source file into the checker's input.
use crate::{read, Graph, Result};
use ray_check::{Input, ModuleInput, PackageInput, EXAMPLE};
use ray_library::LIBRARIES;
use ray_source::{Diagnostics, SourceMap};
use ray_syntax::ast::{Block, Function, ItemKind, Module};
use ray_syntax::Parsed;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Loaded {
    pub input: Input,
    pub map: SourceMap,
    /// Syntax errors; the checker only runs when there are none.
    pub diagnostics: Diagnostics,
    /// Modules loaded without function bodies by the check-only path.
    pub slim: Vec<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Full,
    Check,
}

pub(crate) fn sources(directory: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    if !directory.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory).map_err(|e| format!("{}: {e}", directory.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            sources(&path, found)?;
        } else if path.extension().is_some_and(|e| e == "ray") {
            found.push(path);
        }
    }
    Ok(())
}

/// Text that replaces what is on disk, or files not saved yet.
pub type Overlay = std::collections::HashMap<PathBuf, String>;

pub fn load(graph: &Graph) -> Result<Loaded> {
    load_with(graph, &Overlay::default())
}

pub fn load_with(graph: &Graph, overlay: &Overlay) -> Result<Loaded> {
    let mut loaded = empty_loaded();
    load_project(graph, overlay, &mut loaded, Mode::Full)?;
    Ok(loaded)
}

/// Parses a project for `check`, loading cached stripped ASTs for modules
/// whose source and inferred face have not changed since a previous run.
pub fn load_check(graph: &Graph) -> Result<Loaded> {
    let mut loaded = empty_loaded();
    load_project(graph, &Overlay::default(), &mut loaded, Mode::Check)?;
    Ok(loaded)
}

fn empty_loaded() -> Loaded {
    Loaded {
        input: Input {
            packages: Vec::new(),
            modules: Vec::new(),
            prelude: None,
            library_package: None,
            unchanged: Default::default(),
        },
        map: SourceMap::default(),
        diagnostics: Vec::new(),
        slim: Vec::new(),
    }
}

struct Task {
    package: usize,
    path: Vec<String>,
    file: u32,
    identity: String,
}

type ParallelModule = (usize, (Module, Diagnostics, bool));

fn jobs(count: usize) -> usize {
    let configured = std::env::var("RAYLINE_JOBS").ok().and_then(|value| value.parse::<usize>().ok());
    let default = std::thread::available_parallelism().map_or(1, |n| n.get());
    configured.unwrap_or(default).clamp(1, 32).min(count.max(1))
}

/// The modules of a package and their files, in the order they are read.
fn modules_of(graph: &Graph, index: usize, overlay: &Overlay) -> Result<Vec<(Vec<String>, PathBuf)>> {
    let package = &graph.packages[index];
    let root = package.directory.join("source");
    let mut files = Vec::new();
    sources(&root, &mut files)?;
    // The tests and benchmarks of a dependency are not ours to compile.
    files.retain(|f| package.developed || !is_companion(&f.to_string_lossy()));
    files.extend(overlay.keys().filter(|f| f.starts_with(&root) && !f.exists()).cloned());
    files.sort();
    // The first package is the one the command was run in.
    let entry = graph.entry.as_ref().filter(|_| index == 0);
    let mut modules = Vec::new();
    for file in files {
        let relative = file.strip_prefix(&root).map_err(|e| e.to_string())?.with_extension("");
        let path: Vec<String> = relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        if entry.is_none()
            || !matches!(path.as_slice(), [name] if name == "main" || name == "main.test" || name == "main.bench")
        {
            modules.push((path, file));
        }
    }
    modules.extend(entry.map(|file| (vec!["main".to_string()], file.clone())));
    Ok(modules)
}

fn load_project(graph: &Graph, overlay: &Overlay, loaded: &mut Loaded, mode: Mode) -> Result<()> {
    let cache = parse_cache_directory(&graph.root);
    let previous =
        if mode == Mode::Check { crate::incremental::previous_contents(&graph.root) } else { HashMap::new() };
    if !overlay.is_empty() {
        for (index, package) in graph.packages.iter().enumerate() {
            loaded.input.packages.push(PackageInput {
                name: package.name.clone(),
                dependencies: package.dependencies.clone(),
                allow: package.allow.clone(),
                tests: package.developed,
            });
            for (path, file) in modules_of(graph, index, overlay)? {
                add_module(loaded, index, path, file, overlay, Some(&cache), mode, &previous)?;
            }
        }
    } else {
        let mut tasks = Vec::new();
        for (index, package) in graph.packages.iter().enumerate() {
            loaded.input.packages.push(PackageInput {
                name: package.name.clone(),
                dependencies: package.dependencies.clone(),
                allow: package.allow.clone(),
                tests: package.developed,
            });
            for (path, file) in modules_of(graph, index, overlay)? {
                let text = read(&file)?;
                let shown = std::env::current_dir()
                    .ok()
                    .and_then(|cwd| file.strip_prefix(&cwd).ok().map(Path::to_path_buf))
                    .unwrap_or_else(|| file.clone());
                let id = loaded.map.add(shown, text);
                let package_name = &loaded.input.packages[index].name;
                let identity = format!("{package_name}/{}", path.join("."));
                tasks.push(Task { package: index, path, file: id, identity });
            }
        }
        let workers = jobs(tasks.len());
        let results: std::sync::Mutex<Vec<ParallelModule>> = std::sync::Mutex::new(Vec::with_capacity(tasks.len()));
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(task) = tasks.get(index) else { break };
                    let source = &loaded.map.file(task.file).text;
                    let parsed = parse_module(task.file, source, Some(&cache), &task.identity, mode, &previous);
                    if let Ok(mut done) = results.lock() {
                        done.push((index, parsed));
                    }
                });
            }
        });
        let mut results = results.into_inner().map_err(|_| "load lock poisoned".to_string())?;
        results.sort_by_key(|(index, _)| *index);
        for (index, (mut ast, diagnostics, slim)) in results {
            let task = &tasks[index];
            loaded.diagnostics.extend(diagnostics);
            let shown = loaded.map.file(task.file).path.clone();
            examples(loaded, &shown, &mut ast);
            loaded.input.modules.push(ModuleInput {
                package: task.package,
                path: task.path.clone(),
                file: task.file,
                ast,
            });
            loaded.slim.push(slim);
        }
    }
    if loaded.input.modules.is_empty() {
        return Err("there are no `.ray` files in `source/`".into());
    }
    standard_library(loaded, Some(&cache));
    Ok(())
}

/// A single file without a manifest.
pub fn load_file(file: &Path) -> Result<Loaded> {
    load_file_with(file, &Overlay::default())
}

pub fn load_file_with(file: &Path, overlay: &Overlay) -> Result<Loaded> {
    let mut loaded = empty_loaded();
    loaded.input.packages.push(PackageInput {
        name: "main".into(),
        dependencies: Vec::new(),
        allow: None,
        tests: true,
    });
    // On its own, a module still comes with its test and benchmark files, and
    // the other way round. The module is `main` either way, so that it can be run.
    let [module, test, bench] = companions(file);
    let mut modules = vec![(vec!["main".to_string()], file.to_path_buf())];
    if module.is_file() && (test.is_file() || bench.is_file()) {
        modules = vec![(vec!["main".to_string()], module)];
        modules.extend(test.is_file().then(|| (vec!["main.test".to_string()], test)));
        modules.extend(bench.is_file().then(|| (vec!["main.bench".to_string()], bench)));
    }
    for (path, file) in modules {
        add_module(&mut loaded, 0, path, file, overlay, None, Mode::Full, &HashMap::new())?;
    }
    standard_library(&mut loaded, None);
    Ok(loaded)
}

fn is_companion(name: &str) -> bool {
    name.ends_with(".test.ray") || name.ends_with(".bench.ray")
}

/// The files of one module: `x.ray`, `x.test.ray` and `x.bench.ray`.
pub fn companions(file: &Path) -> [PathBuf; 3] {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(".test.ray").or_else(|| name.strip_suffix(".bench.ray"));
    let stem = stem.or_else(|| name.strip_suffix(".ray")).unwrap_or(&name);
    [".ray", ".test.ray", ".bench.ray"].map(|end| file.with_file_name(format!("{stem}{end}")))
}

static REMEMBER: AtomicBool = AtomicBool::new(false);

/// Keeps what was parsed for the next load. For a language server, which loads
/// the same files after every keystroke; anywhere else it is a second copy of
/// the whole program.
pub fn remember_parses() {
    REMEMBER.store(true, Ordering::Relaxed);
}

fn parse(id: u32, source: &str) -> Parsed {
    if !REMEMBER.load(Ordering::Relaxed) {
        return ray_syntax::parse(id, source);
    }
    thread_local! {
        static SEEN: RefCell<HashMap<u32, (String, Parsed)>> = RefCell::default();
    }
    SEEN.with_borrow_mut(|seen| match seen.get(&id) {
        Some((text, parsed)) if text == source => parsed.clone(),
        _ => {
            let mut parsed = ray_syntax::parse(id, source);
            parsed.tokens = Vec::new();
            seen.insert(id, (source.to_string(), parsed.clone()));
            parsed
        }
    })
}

/// The libraries written in Ray.
fn standard_library(loaded: &mut Loaded, cache: Option<&Path>) {
    let package = loaded.input.packages.len();
    loaded.input.packages.push(PackageInput {
        name: "ray".into(),
        dependencies: Vec::new(),
        allow: None,
        tests: false,
    });
    loaded.input.library_package = Some(package);
    loaded.input.prelude = Some(loaded.input.modules.len());
    for (name, source) in LIBRARIES {
        let id = loaded.map.add(format!("ray/{name}.ray").into(), source.to_string());
        let identity = format!("ray/{name}");
        let (module, diagnostics, _) = parse_module(id, source, cache, &identity, Mode::Full, &HashMap::new());
        loaded.diagnostics.extend(diagnostics);
        let module = ModuleInput { package, path: vec![name.to_string()], file: id, ast: module };
        loaded.input.modules.push(module);
        loaded.slim.push(false);
    }
}

#[allow(clippy::too_many_arguments)]
fn add_module(
    loaded: &mut Loaded,
    package: usize,
    path: Vec<String>,
    file: PathBuf,
    overlay: &Overlay,
    cache: Option<&Path>,
    mode: Mode,
    previous: &HashMap<String, String>,
) -> Result<()> {
    let text = match overlay.get(&file) {
        Some(text) => text.clone(),
        None => read(&file)?,
    };
    // Messages show paths relative to where the command runs.
    let shown = std::env::current_dir()
        .ok()
        .and_then(|cwd| file.strip_prefix(cwd).ok().map(Path::to_path_buf))
        .unwrap_or_else(|| file.clone());
    let id = loaded.map.add(shown.clone(), text);
    let cache = cache.filter(|_| !overlay.contains_key(&file));
    let package_name = loaded.input.packages[package].name.clone();
    let identity = format!("{package_name}/{}", path.join("."));
    let text = &loaded.map.file(id).text;
    let (mut ast, diagnostics, slim) = parse_module(id, text, cache, &identity, mode, previous);
    loaded.diagnostics.extend(diagnostics);
    examples(loaded, &shown, &mut ast);
    loaded.input.modules.push(ModuleInput { package, path, file: id, ast });
    loaded.slim.push(slim);
    Ok(())
}

const PARSE_CACHE_VERSION: &[u8] = b"rayline-parse-cache-v1";
const SLIM_CACHE_VERSION: &[u8] = b"rayline-parse-cache-v1-slim";

fn parse_cache_directory(root: &Path) -> PathBuf {
    root.join("build/parse-cache")
}

fn versioned_key(version: &[u8], file: u32, source: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(version);
    hash.update((ray_source::BUILD_ID.len() as u64).to_le_bytes());
    hash.update(ray_source::BUILD_ID.as_bytes());
    hash.update(file.to_le_bytes());
    hash.update((source.len() as u64).to_le_bytes());
    hash.update(source.as_bytes());
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_cache_path(directory: &Path, identity: &str, extension: &str) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(PARSE_CACHE_VERSION);
    hash.update(identity.as_bytes());
    let name: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    directory.join(format!("{name}.{extension}"))
}

fn read_cached(path: &Path, key: &str) -> Option<Module> {
    let bytes = std::fs::read(path).ok()?;
    let (stored, module) = bincode::deserialize::<(String, Module)>(&bytes).ok()?;
    (stored == key).then_some(module)
}

fn write_cached(path: &Path, key: &str, module: &Module) {
    let Some(directory) = path.parent() else { return };
    if std::fs::create_dir_all(directory).is_err() {
        return;
    }
    let Ok(bytes) = bincode::serialize(&(key, module)) else { return };
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&temporary, bytes).is_ok() && std::fs::rename(&temporary, path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// A module with non-generic function bodies and test bodies removed.
fn strip_bodies(module: &Module) -> Module {
    let items = module
        .items
        .iter()
        .map(|item| {
            let mut item = item.clone();
            let remove = match &item.kind {
                ItemKind::Function(f) => f.type_params.is_empty() && !f.native && f.foreign.is_none(),
                ItemKind::Test(_) => true,
                _ => false,
            };
            if remove {
                match &mut item.kind {
                    ItemKind::Function(f) => {
                        f.body = Block { stmts: Vec::new(), span: f.body.span };
                    }
                    ItemKind::Test(f) => {
                        f.body = Block { stmts: Vec::new(), span: f.body.span };
                    }
                    _ => {}
                }
            }
            item
        })
        .collect();
    Module { doc: module.doc.clone(), imports: module.imports.clone(), items }
}

fn parse_module(
    file: u32,
    source: &str,
    cache: Option<&Path>,
    identity: &str,
    mode: Mode,
    previous: &HashMap<String, String>,
) -> (Module, Diagnostics, bool) {
    let key = versioned_key(PARSE_CACHE_VERSION, file, source);
    let slim_key = versioned_key(SLIM_CACHE_VERSION, file, source);
    let full_path = cache.map(|directory| parse_cache_path(directory, identity, "ast"));
    let slim_path = cache.map(|directory| parse_cache_path(directory, identity, "slim"));
    if mode == Mode::Check {
        let content = crate::incremental::content_hash(source);
        let unchanged = previous.get(identity).is_some_and(|old| *old == content);
        if unchanged {
            if let Some(path) = &slim_path {
                if let Some(module) = read_cached(path, &slim_key) {
                    return (module, Vec::new(), true);
                }
            }
            if let Some(path) = &full_path {
                if let Some(module) = read_cached(path, &key) {
                    let slim = strip_bodies(&module);
                    if let Some(slim_file) = &slim_path {
                        write_cached(slim_file, &slim_key, &slim);
                    }
                    return (slim, Vec::new(), true);
                }
            }
        }
        if let Some(path) = &full_path {
            if let Some(module) = read_cached(path, &key) {
                if let Some(slim_file) = &slim_path {
                    let slim = strip_bodies(&module);
                    write_cached(slim_file, &slim_key, &slim);
                }
                return (module, Vec::new(), false);
            }
        }
        let parsed = parse(file, source);
        if parsed.diagnostics.is_empty() {
            if let Some(slim_file) = &slim_path {
                let slim = strip_bodies(&parsed.module);
                write_cached(slim_file, &slim_key, &slim);
            }
        }
        let slim = unchanged && parsed.diagnostics.is_empty();
        return (parsed.module, parsed.diagnostics, slim);
    }
    if let Some(path) = &full_path {
        if let Some(module) = read_cached(path, &key) {
            return (module, Vec::new(), false);
        }
    }
    let parsed = parse(file, source);
    if parsed.diagnostics.is_empty() {
        if let Some(path) = &full_path {
            write_cached(path, &key, &parsed.module);
        }
    }
    (parsed.module, parsed.diagnostics, false)
}

/// Turns the ``` blocks of documentation comments into tests that only get checked.
fn examples(loaded: &mut Loaded, file: &Path, module: &mut Module) {
    let mut synthetic = Vec::new();
    for item in &module.items {
        let (Some(doc), ItemKind::Function(function)) = (&item.doc, &item.kind) else { continue };
        for code in code_blocks(doc) {
            let uses = function.uses.iter().map(|p| match &p.host {
                Some(host) => format!("{}(\"{host}\")", p.name),
                None => p.name.clone(),
            });
            let uses = uses.collect::<Vec<_>>().join(", ");
            let uses = if uses.is_empty() { uses } else { format!(" uses {uses}") };
            let source = format!("test \"example\"{uses} {{\n{code}\n}}\n");
            synthetic.push((function.name.clone(), source));
        }
    }
    for (name, source) in synthetic {
        let id = loaded.map.add(format!("{} (example of {name})", file.display()).into(), source);
        let parsed = parse(id, &loaded.map.file(id).text);
        loaded.diagnostics.extend(parsed.diagnostics);
        for mut item in parsed.module.items {
            if let ItemKind::Test(Function { name: test, .. }) = &mut item.kind {
                test.insert(0, EXAMPLE);
                module.items.push(item);
            }
        }
    }
}

fn code_blocks(doc: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<Vec<&str>> = None;
    for line in doc.lines() {
        if let Some(fence) = line.trim_start().strip_prefix("```") {
            match current.take() {
                Some(lines) => blocks.push(lines.join("\n")),
                // Blocks in another language are only text.
                None if matches!(fence.trim(), "" | "ray") => current = Some(Vec::new()),
                None => {}
            }
        } else if let Some(lines) = &mut current {
            lines.push(line);
        }
    }
    blocks
}
