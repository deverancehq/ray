//! Reads and parses every source file into the checker's input.
use crate::{read, Graph, Result};
use rose_check::{Input, ModuleInput, PackageInput, EXAMPLE};
use rose_library::LIBRARIES;
use rose_source::{Diagnostics, SourceMap};
use rose_syntax::ast::{Function, ItemKind, Module};
use rose_syntax::Parsed;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Loaded {
    pub input: Input,
    pub map: SourceMap,
    /// Syntax errors; the checker only runs when there are none.
    pub diagnostics: Diagnostics,
}

fn sources(directory: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    if !directory.is_dir() {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory).map_err(|e| format!("{}: {e}", directory.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            sources(&path, found)?;
        } else if path.extension().is_some_and(|e| e == "rose") {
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
    let mut loaded = Loaded {
        input: Input {
            packages: Vec::new(),
            modules: Vec::new(),
            prelude: None,
            library_package: None,
            unchanged: Default::default(),
        },
        map: SourceMap::default(),
        diagnostics: Vec::new(),
    };
    for (index, package) in graph.packages.iter().enumerate() {
        loaded.input.packages.push(PackageInput {
            name: package.name.clone(),
            dependencies: package.dependencies.clone(),
            allow: package.allow.clone(),
            tests: package.developed,
        });
        let root = package.directory.join("source");
        let mut files = Vec::new();
        sources(&root, &mut files)?;
        files.extend(overlay.keys().filter(|f| f.starts_with(&root) && !f.exists()).cloned());
        files.sort();
        for file in files {
            let relative = file.strip_prefix(&root).map_err(|e| e.to_string())?.with_extension("");
            let path = relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            add_module(&mut loaded, index, path, file, overlay)?;
        }
    }
    if loaded.input.modules.is_empty() {
        return Err("there are no `.rose` files in `source/`".into());
    }
    standard_library(&mut loaded);
    Ok(loaded)
}

/// A single file without a manifest.
pub fn load_file(file: &Path) -> Result<Loaded> {
    load_file_with(file, &Overlay::default())
}

pub fn load_file_with(file: &Path, overlay: &Overlay) -> Result<Loaded> {
    let mut loaded = Loaded {
        input: Input {
            packages: vec![PackageInput { name: "main".into(), dependencies: Vec::new(), allow: None, tests: true }],
            modules: Vec::new(),
            prelude: None,
            library_package: None,
            unchanged: Default::default(),
        },
        map: SourceMap::default(),
        diagnostics: Vec::new(),
    };
    add_module(&mut loaded, 0, vec!["main".into()], file.to_path_buf(), overlay)?;
    standard_library(&mut loaded);
    Ok(loaded)
}

/// Parses once what does not change between loads: a language server loads the
/// same files after every keystroke.
fn parse(id: u32, source: &str) -> Parsed {
    thread_local! {
        static SEEN: RefCell<HashMap<u32, (String, Parsed)>> = RefCell::default();
    }
    SEEN.with_borrow_mut(|seen| match seen.get(&id) {
        Some((text, parsed)) if text == source => parsed.clone(),
        _ => {
            let parsed = rose_syntax::parse(id, source);
            seen.insert(id, (source.to_string(), parsed.clone()));
            parsed
        }
    })
}

/// The libraries written in Rose.
fn standard_library(loaded: &mut Loaded) {
    let package = loaded.input.packages.len();
    loaded.input.packages.push(PackageInput {
        name: "rose".into(),
        dependencies: Vec::new(),
        allow: None,
        tests: false,
    });
    loaded.input.library_package = Some(package);
    loaded.input.prelude = Some(loaded.input.modules.len());
    for (name, source) in LIBRARIES {
        let id = loaded.map.add(format!("rose/{name}.rose").into(), source.to_string());
        let parsed = parse(id, source);
        loaded.diagnostics.extend(parsed.diagnostics);
        let module = ModuleInput { package, path: vec![name.to_string()], file: id, ast: parsed.module };
        loaded.input.modules.push(module);
    }
}

fn add_module(loaded: &mut Loaded, package: usize, path: Vec<String>, file: PathBuf, overlay: &Overlay) -> Result<()> {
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
    let parsed = parse(id, &loaded.map.file(id).text);
    loaded.diagnostics.extend(parsed.diagnostics);
    let mut ast = parsed.module;
    examples(loaded, &shown, &mut ast);
    loaded.input.modules.push(ModuleInput { package, path, file: id, ast });
    Ok(())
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
                None if matches!(fence.trim(), "" | "rose") => current = Some(Vec::new()),
                None => {}
            }
        } else if let Some(lines) = &mut current {
            lines.push(line);
        }
    }
    blocks
}
