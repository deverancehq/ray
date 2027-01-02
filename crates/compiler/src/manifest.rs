//! Reuses a previous sharded build's layout for body-only edits.
//!
//! A manifest records the shard groups, their meta key, public structures and
//! function body hashes. When only function bodies change, unchanged shards are
//! linked from the object cache, dirty shards are emitted from an incremental
//! check, and any structural change falls back to a full build.
use crate::artifact;
use crate::frontend::Target;
use crate::objects;
use crate::profile;
use crate::shards;
use crate::Profile;
use ray_codegen::Entry;
use ray_hir::{Program, Type};
use ray_project::{Loaded, ModuleHashes};
use ray_source::Span;
use ray_syntax::ast::{Block, Expr, ExprKind, ItemKind, PatternKind, Stmt, StmtKind, TextSegment};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

const VERSION: &str = "rayline-build-manifest-v1";

#[derive(Clone, Serialize, Deserialize)]
struct FunctionMeta {
    name: String,
    params: usize,
    fails: bool,
    test: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct SourceFunction {
    index: usize,
    name: String,
    generic: bool,
    test: bool,
    body: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Manifest {
    version: String,
    meta: String,
    package: String,
    shard_size: usize,
    module_names: Vec<String>,
    module_files: Vec<u32>,
    module_contents: Vec<String>,
    module_structures: Vec<String>,
    module_functions: Vec<Vec<SourceFunction>>,
    reachable: Vec<usize>,
    reachable_modules: Vec<u32>,
    groups: Vec<Vec<usize>>,
    normal_count: usize,
    test_start: usize,
    base_functions: usize,
    test_count: usize,
    function_count: usize,
    /// `ray_codegen::has_tasks` of the full build these shards come from.
    tasks: bool,
    pretest_generated: Vec<FunctionMeta>,
    generated: Vec<FunctionMeta>,
    incremental: bool,
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn body_hash(text: &str, block: &Block) -> String {
    let mut hash = Sha256::new();
    let start = block.span.start as usize;
    let end = block.span.end as usize;
    if start <= end && end <= text.len() {
        hash.update(&text.as_bytes()[start..end]);
    } else {
        hash.update(b"invalid-span");
    }
    hex(hash)
}

fn source_functions(loaded: &Loaded, test_start: usize) -> (Vec<Vec<SourceFunction>>, usize, usize) {
    let modules = loaded.input.modules.len();
    let mut functions = vec![Vec::new(); modules];
    let mut normal = 0usize;
    for (module, info) in loaded.input.modules.iter().enumerate() {
        let text = &loaded.map.file(info.file).text;
        for item in &info.ast.items {
            if let ItemKind::Function(f) = &item.kind {
                functions[module].push(SourceFunction {
                    index: normal,
                    name: f.name.clone(),
                    generic: !f.type_params.is_empty(),
                    test: false,
                    body: body_hash(text, &f.body),
                });
                normal += 1;
            }
        }
    }
    let mut test = 0usize;
    for (module, info) in loaded.input.modules.iter().enumerate() {
        if !loaded.input.packages[info.package].tests {
            continue;
        }
        let text = &loaded.map.file(info.file).text;
        for item in &info.ast.items {
            let ItemKind::Test(f) = &item.kind else { continue };
            if f.name.starts_with(ray_check::EXAMPLE) {
                continue;
            }
            functions[module].push(SourceFunction {
                index: test_start + test,
                name: f.name.clone(),
                generic: false,
                test: true,
                body: body_hash(text, &f.body),
            });
            test += 1;
        }
    }
    (functions, normal, test)
}

fn package_signature(loaded: &Loaded) -> String {
    let mut hash = Sha256::new();
    for package in &loaded.input.packages {
        hash_part(&mut hash, package.name.as_bytes());
        hash.update([package.tests as u8]);
        match &package.allow {
            Some(allow) => {
                hash.update([1]);
                for item in allow {
                    hash_part(&mut hash, item.as_bytes());
                }
            }
            None => hash.update([0]),
        }
        for (name, index) in &package.dependencies {
            hash_part(&mut hash, name.as_bytes());
            hash.update((*index as u64).to_le_bytes());
        }
    }
    hex(hash)
}

fn manifest_path(root: &Path, recipe: &str, shard_size: usize, target: &str) -> PathBuf {
    let mut hash = Sha256::new();
    hash.update(VERSION.as_bytes());
    hash_part(&mut hash, ray_source::BUILD_ID.as_bytes());
    hash_part(&mut hash, recipe.as_bytes());
    hash_part(&mut hash, target.as_bytes());
    hash.update((shard_size as u64).to_le_bytes());
    root.join("build/manifests").join(format!("{}.bin", hex(hash)))
}

fn save_path(path: &Path, manifest: &Manifest) {
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(bytes) = bincode::serialize(manifest) else { return };
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&temporary, bytes).is_ok() && std::fs::rename(&temporary, path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

fn load_path(path: &Path) -> Option<Manifest> {
    let bytes = std::fs::read(path).ok()?;
    let manifest: Manifest = bincode::deserialize(&bytes).ok()?;
    (manifest.version == VERSION).then_some(manifest)
}

/// Groups reachable functions by whole modules so an edit touches only the
/// modules of its shard. Modules with calls beyond local helpers get a shard
/// of their own, which keeps incremental checks free of new generic instances.
pub fn shard_groups(loaded: &Loaded, program: &Program, reachable: &[usize], shard_size: usize) -> Vec<Vec<usize>> {
    let chunk = shard_size.max(1);
    let mut by_file: HashMap<u32, usize> = HashMap::new();
    for (index, module) in loaded.input.modules.iter().enumerate() {
        by_file.insert(module.file, index);
    }
    let mut order: Vec<usize> = Vec::new();
    let mut per_module: HashMap<usize, Vec<usize>> = HashMap::new();
    for &function in reachable {
        let key = program
            .functions
            .get(function)
            .and_then(|info| by_file.get(&info.span.file).copied())
            .unwrap_or(usize::MAX);
        if !per_module.contains_key(&key) {
            order.push(key);
        }
        per_module.entry(key).or_default().push(function);
    }
    let (source, _, _) = source_functions(loaded, 0);
    let lookups = build_lookups(&source);
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for key in order {
        let functions = per_module.remove(&key).unwrap_or_default();
        if functions.is_empty() {
            continue;
        }
        let simple = key != usize::MAX && module_is_simple(loaded, key, &lookups);
        if simple {
            for chunk_functions in functions.chunks(chunk) {
                if !current.is_empty() && current.len() + chunk_functions.len() > chunk {
                    groups.push(std::mem::take(&mut current));
                }
                current.extend_from_slice(chunk_functions);
                if current.len() >= chunk {
                    groups.push(std::mem::take(&mut current));
                }
            }
        } else {
            if !current.is_empty() {
                groups.push(std::mem::take(&mut current));
            }
            groups.push(functions);
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

/// Saves the layout of a complete sharded build for later body-only edits.
#[allow(clippy::too_many_arguments)]
pub fn save_from_build(
    root: &Path,
    recipe: &str,
    shard_size: usize,
    target: &Target,
    program: &Program,
    hashes: &ModuleHashes,
    meta: &str,
    reachable: &[usize],
    groups: &[Vec<usize>],
) {
    if std::env::var_os("RAYLINE_NO_CACHE").is_some() {
        return;
    }
    let loaded = &target.loaded;
    let normal_count = source_functions(loaded, 0).1;
    let test_start = program.tests.first().map_or(normal_count, |test| test.function);
    let (module_functions, _, test_count) = source_functions(loaded, test_start);
    let base_functions = test_start + test_count;
    if base_functions > program.functions.len() {
        return;
    }
    let mut incremental = program.defaults.is_empty() && program.refined.is_empty() && !program.reflected;
    if !program.tests.iter().enumerate().all(|(offset, test)| test.function == test_start + offset) {
        incremental = false;
    }
    let tests: HashSet<usize> = program.tests.iter().map(|test| test.function).collect();
    let function_meta = |index: usize, function: &ray_hir::Function| FunctionMeta {
        name: function.name.clone(),
        params: function.params.len(),
        fails: function.fails.is_some(),
        test: tests.contains(&index),
    };
    let pretest_start = normal_count.min(test_start);
    let pretest_generated: Vec<FunctionMeta> = program.functions[pretest_start..test_start]
        .iter()
        .enumerate()
        .map(|(offset, function)| function_meta(pretest_start + offset, function))
        .collect();
    let generated: Vec<FunctionMeta> = program
        .functions
        .iter()
        .enumerate()
        .skip(base_functions)
        .map(|(index, function)| function_meta(index, function))
        .collect();
    let module_files: Vec<u32> = loaded.input.modules.iter().map(|module| module.file).collect();
    let module_structures: Vec<String> =
        (0..loaded.input.modules.len()).map(|index| ray_project::structure_hash(loaded, index)).collect();
    let mut module_by_file: HashMap<u32, usize> = HashMap::with_capacity(module_files.len());
    for (index, file) in module_files.iter().enumerate() {
        module_by_file.insert(*file, index);
    }
    let mut reachable_modules = Vec::with_capacity(reachable.len());
    for &index in reachable {
        let Some(function) = program.functions.get(index) else {
            incremental = false;
            reachable_modules.push(u32::MAX);
            continue;
        };
        match module_by_file.get(&function.span.file) {
            Some(module) => reachable_modules.push(*module as u32),
            None => {
                incremental = false;
                reachable_modules.push(u32::MAX);
            }
        }
    }
    if generated.iter().any(|function| function.test) || pretest_generated.iter().any(|function| function.test) {
        incremental = false;
    }
    let manifest = Manifest {
        version: VERSION.into(),
        meta: meta.to_string(),
        package: package_signature(loaded),
        shard_size,
        module_names: hashes.names.clone(),
        module_files,
        module_contents: hashes.content.clone(),
        module_structures,
        module_functions,
        reachable: reachable.to_vec(),
        reachable_modules,
        groups: groups.to_vec(),
        normal_count,
        test_start,
        base_functions,
        test_count,
        function_count: program.functions.len(),
        tasks: ray_codegen::has_tasks(program, reachable),
        pretest_generated,
        generated,
        incremental,
    };
    save_path(&manifest_path(root, recipe, shard_size, &target.name), &manifest);
}

struct Resolver<'a> {
    lookups: &'a [HashMap<String, Option<usize>>],
    module: usize,
    aliases: HashMap<String, usize>,
    direct: HashMap<String, usize>,
    shadowed: HashSet<String>,
    reachable: Option<&'a HashSet<usize>>,
}

impl Resolver<'_> {
    fn call_target(&self, callee: &Expr) -> Option<usize> {
        match &callee.kind {
            ExprKind::Name(name) if !self.shadowed.contains(name) => {
                if let Some(index) = self.lookups.get(self.module).and_then(|map| map.get(name)).copied().flatten() {
                    return Some(index);
                }
                if let Some(&target_module) = self.direct.get(name) {
                    return self.lookups.get(target_module).and_then(|map| map.get(name)).copied().flatten();
                }
                None
            }
            ExprKind::Field { base, name, .. } => {
                let ExprKind::Name(alias) = &base.kind else { return None };
                if self.shadowed.contains(alias) {
                    return None;
                }
                let &target_module = self.aliases.get(alias)?;
                self.lookups.get(target_module).and_then(|map| map.get(name)).copied().flatten()
            }
            _ => None,
        }
    }
}

fn build_lookups(functions: &[Vec<SourceFunction>]) -> Vec<HashMap<String, Option<usize>>> {
    functions
        .iter()
        .map(|entries| {
            let mut map: HashMap<String, Option<usize>> = HashMap::new();
            for function in entries.iter().filter(|function| !function.test && !function.generic) {
                map.entry(function.name.clone()).and_modify(|entry| *entry = None).or_insert(Some(function.index));
            }
            map
        })
        .collect()
}

fn import_maps(loaded: &Loaded, module: usize) -> (HashMap<String, usize>, HashMap<String, usize>) {
    let info = &loaded.input.modules[module];
    let mut aliases = HashMap::new();
    let mut direct = HashMap::new();
    for import in &info.ast.imports {
        let Some(target) = ray_check::resolve(&loaded.input, info.package, &import.path) else { continue };
        if import.names.is_empty() {
            if let Some(last) = import.path.last() {
                aliases.insert(last.clone(), target);
            }
        } else {
            for (name, _) in &import.names {
                direct.insert(name.clone(), target);
            }
        }
    }
    (aliases, direct)
}

fn collect_shadowed_block(block: &Block, names: &mut HashSet<String>) {
    for statement in &block.stmts {
        collect_shadowed_stmt(statement, names);
    }
}

fn collect_shadowed_stmt(statement: &Stmt, names: &mut HashSet<String>) {
    match &statement.kind {
        StmtKind::Declare { name, value, .. } => {
            names.insert(name.clone());
            collect_shadowed_expr(value, names);
        }
        StmtKind::Assign { target, value } => {
            collect_shadowed_expr(target, names);
            collect_shadowed_expr(value, names);
        }
        StmtKind::Expr(value) => collect_shadowed_expr(value, names),
        StmtKind::Return(value) => {
            if let Some(value) = value {
                collect_shadowed_expr(value, names);
            }
        }
        StmtKind::Fail(error) => collect_shadowed_expr(error, names),
        StmtKind::If { cond, then, otherwise } => {
            collect_shadowed_expr(cond, names);
            collect_shadowed_block(then, names);
            if let Some(otherwise) = otherwise {
                collect_shadowed_stmt(otherwise, names);
            }
        }
        StmtKind::Block(block) => collect_shadowed_block(block, names),
        StmtKind::For { name, value, iterable, body, .. } => {
            names.insert(name.clone());
            if let Some((name, _)) = value {
                names.insert(name.clone());
            }
            collect_shadowed_expr(iterable, names);
            collect_shadowed_block(body, names);
        }
        StmtKind::While { cond, body } => {
            collect_shadowed_expr(cond, names);
            collect_shadowed_block(body, names);
        }
        StmtKind::Break | StmtKind::Continue => {}
        StmtKind::Match { subject, arms } => {
            collect_shadowed_expr(subject, names);
            for arm in arms {
                collect_shadowed_pattern(&arm.pattern, names);
                collect_shadowed_block(&arm.body, names);
            }
        }
        StmtKind::With(value) => collect_shadowed_expr(value, names),
        StmtKind::Parallel(block) => collect_shadowed_block(block, names),
        StmtKind::Expect { expr, .. } => collect_shadowed_expr(expr, names),
    }
}

fn collect_shadowed_pattern(pattern: &ray_syntax::ast::Pattern, names: &mut HashSet<String>) {
    match &pattern.kind {
        PatternKind::Typed { name, .. } => {
            names.insert(name.clone());
        }
        PatternKind::Variant { bindings, .. } => {
            for (name, _) in bindings {
                names.insert(name.clone());
            }
        }
        PatternKind::Literal(expr) => collect_shadowed_expr(expr, names),
        PatternKind::Wildcard | PatternKind::None => {}
    }
}

fn collect_shadowed_expr(expr: &Expr, names: &mut HashSet<String>) {
    match &expr.kind {
        ExprKind::Integer(_) | ExprKind::Number(_) | ExprKind::Boolean(_) | ExprKind::None | ExprKind::Name(_) => {}
        ExprKind::Text(segments) => {
            for segment in segments {
                if let TextSegment::Expr(expr) = segment {
                    collect_shadowed_expr(expr, names);
                }
            }
        }
        ExprKind::Field { base, .. } => collect_shadowed_expr(base, names),
        ExprKind::Call { callee, args, .. } => {
            collect_shadowed_expr(callee, names);
            for arg in args {
                collect_shadowed_expr(&arg.value, names);
            }
        }
        ExprKind::Index { base, index } => {
            collect_shadowed_expr(base, names);
            collect_shadowed_expr(index, names);
        }
        ExprKind::List(items) => {
            for item in items {
                collect_shadowed_expr(item, names);
            }
        }
        ExprKind::Map(entries) => {
            for (key, value) in entries {
                collect_shadowed_expr(key, names);
                collect_shadowed_expr(value, names);
            }
        }
        ExprKind::Set(items) => {
            for item in items {
                collect_shadowed_expr(item, names);
            }
        }
        ExprKind::Recover { call, binding, body, .. } => {
            names.insert(binding.0.clone());
            collect_shadowed_expr(call, names);
            collect_shadowed_block(body, names);
        }
        ExprKind::Unary { value, .. } => collect_shadowed_expr(value, names),
        ExprKind::Binary { left, right, .. } => {
            collect_shadowed_expr(left, names);
            collect_shadowed_expr(right, names);
        }
        ExprKind::Try { value, or_fail } => {
            collect_shadowed_expr(value, names);
            if let Some(or_fail) = or_fail {
                collect_shadowed_expr(&or_fail.error, names);
            }
        }
        ExprKind::If(statement) | ExprKind::Element(statement) | ExprKind::Exit(statement) => {
            collect_shadowed_stmt(statement, names);
        }
        ExprKind::Children(block) => collect_shadowed_block(block, names),
        ExprKind::Group(inner) => collect_shadowed_expr(inner, names),
        ExprKind::Match { subject, arms } => {
            collect_shadowed_expr(subject, names);
            for arm in arms {
                collect_shadowed_pattern(&arm.pattern, names);
                collect_shadowed_block(&arm.body, names);
            }
        }
        ExprKind::Lambda { params, body, .. } => {
            for param in params {
                names.insert(param.name.clone());
            }
            collect_shadowed_block(body, names);
        }
    }
}

fn shadowed(function: &ray_syntax::ast::Function) -> HashSet<String> {
    let mut names: HashSet<String> = function.params.iter().map(|param| param.name.clone()).collect();
    collect_shadowed_block(&function.body, &mut names);
    names
}

fn allowed_block(block: &Block, resolver: &Resolver) -> bool {
    block.stmts.iter().all(|statement| allowed_stmt(statement, resolver))
}

fn allowed_stmt(statement: &Stmt, resolver: &Resolver) -> bool {
    match &statement.kind {
        StmtKind::Declare { value, .. } => allowed_expr(value, resolver),
        StmtKind::Assign { target, value } => allowed_expr(target, resolver) && allowed_expr(value, resolver),
        StmtKind::Expr(value) | StmtKind::With(value) => allowed_expr(value, resolver),
        StmtKind::Return(value) => value.as_ref().is_none_or(|value| allowed_expr(value, resolver)),
        StmtKind::Fail(error) => allowed_expr(error, resolver),
        StmtKind::If { cond, then, otherwise } => {
            allowed_expr(cond, resolver)
                && allowed_block(then, resolver)
                && otherwise.as_deref().is_none_or(|branch| allowed_stmt(branch, resolver))
        }
        StmtKind::Block(block) => allowed_block(block, resolver),
        StmtKind::For { iterable, body, .. } => allowed_expr(iterable, resolver) && allowed_block(body, resolver),
        StmtKind::While { cond, body } => allowed_expr(cond, resolver) && allowed_block(body, resolver),
        StmtKind::Break | StmtKind::Continue => true,
        StmtKind::Match { subject, arms } => {
            allowed_expr(subject, resolver)
                && arms.iter().all(|arm| allowed_pattern(&arm.pattern, resolver) && allowed_block(&arm.body, resolver))
        }
        StmtKind::Parallel(block) => allowed_block(block, resolver),
        StmtKind::Expect { expr, .. } => allowed_expr(expr, resolver),
    }
}

fn allowed_pattern(pattern: &ray_syntax::ast::Pattern, resolver: &Resolver) -> bool {
    match &pattern.kind {
        PatternKind::Literal(expr) => allowed_expr(expr, resolver),
        PatternKind::Wildcard | PatternKind::None | PatternKind::Typed { .. } | PatternKind::Variant { .. } => true,
    }
}

fn allowed_expr(expr: &Expr, resolver: &Resolver) -> bool {
    match &expr.kind {
        ExprKind::Integer(_) | ExprKind::Number(_) | ExprKind::Boolean(_) | ExprKind::None | ExprKind::Name(_) => true,
        ExprKind::Text(segments) => segments.iter().all(|segment| match segment {
            TextSegment::Literal(_) => true,
            TextSegment::Expr(expr) => allowed_expr(expr, resolver),
        }),
        ExprKind::Field { base, .. } => allowed_expr(base, resolver),
        ExprKind::Call { callee, type_args, args } => {
            if !type_args.is_empty() {
                return false;
            }
            let Some(target) = resolver.call_target(callee) else { return false };
            if let Some(reachable) = resolver.reachable {
                if !reachable.contains(&target) {
                    return false;
                }
            }
            args.iter().all(|arg| allowed_expr(&arg.value, resolver))
        }
        ExprKind::Index { base, index } => allowed_expr(base, resolver) && allowed_expr(index, resolver),
        ExprKind::List(items) => items.iter().all(|item| allowed_expr(item, resolver)),
        ExprKind::Map(entries) => {
            entries.iter().all(|(key, value)| allowed_expr(key, resolver) && allowed_expr(value, resolver))
        }
        ExprKind::Set(items) => items.iter().all(|item| allowed_expr(item, resolver)),
        ExprKind::Recover { call, body, .. } => allowed_expr(call, resolver) && allowed_block(body, resolver),
        ExprKind::Unary { value, .. } => allowed_expr(value, resolver),
        ExprKind::Binary { left, right, .. } => allowed_expr(left, resolver) && allowed_expr(right, resolver),
        ExprKind::Try { value, or_fail } => {
            allowed_expr(value, resolver)
                && or_fail.as_ref().is_none_or(|or_fail| allowed_expr(&or_fail.error, resolver))
        }
        ExprKind::If(statement) | ExprKind::Element(statement) | ExprKind::Exit(statement) => {
            allowed_stmt(statement, resolver)
        }
        ExprKind::Children(block) => allowed_block(block, resolver),
        ExprKind::Group(inner) => allowed_expr(inner, resolver),
        ExprKind::Match { subject, arms } => {
            allowed_expr(subject, resolver)
                && arms.iter().all(|arm| allowed_pattern(&arm.pattern, resolver) && allowed_block(&arm.body, resolver))
        }
        ExprKind::Lambda { body, .. } => allowed_block(body, resolver),
    }
}

fn resolver<'a>(
    loaded: &Loaded,
    module: usize,
    lookups: &'a [HashMap<String, Option<usize>>],
    reachable: Option<&'a HashSet<usize>>,
    shadowed: HashSet<String>,
) -> Resolver<'a> {
    let (aliases, direct) = import_maps(loaded, module);
    Resolver { lookups, module, aliases, direct, shadowed, reachable }
}

fn module_is_simple(loaded: &Loaded, module: usize, lookups: &[HashMap<String, Option<usize>>]) -> bool {
    loaded.input.modules[module].ast.items.iter().all(|item| match &item.kind {
        ItemKind::Function(function) if function.type_params.is_empty() => {
            let context = resolver(loaded, module, lookups, None, shadowed(function));
            allowed_block(&function.body, &context)
        }
        ItemKind::Function(_) => false,
        ItemKind::Test(function) => {
            let context = resolver(loaded, module, lookups, None, shadowed(function));
            allowed_block(&function.body, &context)
        }
        _ => true,
    })
}

fn placeholder(generated: &FunctionMeta) -> ray_hir::Function {
    ray_hir::Function {
        name: generated.name.clone(),
        params: vec![usize::MAX; generated.params],
        locals: Vec::new(),
        ret: Type::Unit,
        fails: generated.fails.then_some(Type::Unknown),
        body: Default::default(),
        span: Span::default(),
    }
}

pub struct Request<'a> {
    pub recipe: &'a str,
    pub entry: Entry,
    pub profile: Profile,
    pub output: &'a Path,
    pub only: Option<&'a str>,
    pub cost: bool,
    pub key: &'a str,
    pub optimisation: &'a [&'static str],
    pub runtime_flags: &'a [&'static str],
    pub sanitize: &'a [&'static str],
    pub shard_size: usize,
}

/// Builds from a compatible manifest; `Ok(false)` means a full build is needed.
pub fn try_incremental(target: &Target, request: &Request) -> Result<bool, String> {
    if request.only.is_some() || std::env::var_os("RAYLINE_NO_CACHE").is_some() {
        return Ok(false);
    }
    let root = &target.root;
    let path = manifest_path(root, request.recipe, request.shard_size, &target.name);
    let Some(manifest) = load_path(&path) else { return Ok(false) };
    let loaded = &target.loaded;
    if !manifest.incremental || !loaded.diagnostics.is_empty() {
        return Ok(false);
    }
    let hashes = profile::time("hashes", || ray_project::module_hashes(root, loaded));
    if manifest.module_names != hashes.names || manifest.shard_size != request.shard_size {
        return Ok(false);
    }
    if manifest.module_files.len() != loaded.input.modules.len() {
        return Ok(false);
    }
    for (index, module) in loaded.input.modules.iter().enumerate() {
        if manifest.module_files[index] != module.file {
            return Ok(false);
        }
    }
    if package_signature(loaded) != manifest.package {
        return Ok(false);
    }
    let structures: Vec<String> = profile::time("structures", || {
        (0..loaded.input.modules.len()).map(|i| ray_project::structure_hash(loaded, i)).collect()
    });
    if structures != manifest.module_structures {
        return Ok(false);
    }
    let (current_functions, normal_count, test_count) =
        profile::time("functions", || source_functions(loaded, manifest.test_start));
    if normal_count != manifest.normal_count
        || test_count != manifest.test_count
        || current_functions.len() != manifest.module_functions.len()
    {
        return Ok(false);
    }
    for (module, current) in current_functions.iter().enumerate() {
        let old = &manifest.module_functions[module];
        if current.len() != old.len() {
            return Ok(false);
        }
        for (now, before) in current.iter().zip(old) {
            if now.index != before.index
                || now.name != before.name
                || now.generic != before.generic
                || now.test != before.test
            {
                return Ok(false);
            }
        }
    }
    let changed_modules: Vec<usize> = (0..loaded.input.modules.len())
        .filter(|&index| manifest.module_contents.get(index) != hashes.content.get(index))
        .collect();
    if changed_modules.is_empty() {
        return Ok(false);
    }
    let reachable_set: HashSet<usize> = manifest.reachable.iter().copied().collect();
    let normal_before: Vec<usize> = {
        let mut counts = Vec::with_capacity(current_functions.len());
        let mut total = 0;
        for functions in &current_functions {
            counts.push(total);
            total += functions.iter().filter(|function| !function.test).count();
        }
        counts
    };
    let test_before: Vec<usize> = {
        let mut counts = Vec::with_capacity(current_functions.len());
        let mut total = 0;
        for functions in &current_functions {
            counts.push(total);
            total += functions.iter().filter(|function| function.test).count();
        }
        counts
    };
    for &module in &changed_modules {
        let old = &manifest.module_functions[module];
        let current = &current_functions[module];
        let changed: HashSet<usize> =
            current.iter().zip(old).filter(|(now, before)| now.body != before.body).map(|(now, _)| now.index).collect();
        if changed.is_empty() {
            continue;
        }
        let lookups = build_lookups(&current_functions);
        let info = &loaded.input.modules[module];
        let mut normal_index = normal_before[module];
        let mut test_index = manifest.test_start + test_before[module];
        for item in &info.ast.items {
            match &item.kind {
                ItemKind::Function(function) => {
                    let index = normal_index;
                    normal_index += 1;
                    if changed.contains(&index) {
                        let context = resolver(loaded, module, &lookups, Some(&reachable_set), shadowed(function));
                        if !allowed_block(&function.body, &context) {
                            return Ok(false);
                        }
                    }
                }
                ItemKind::Test(function)
                    if loaded.input.packages[info.package].tests && !function.name.starts_with(ray_check::EXAMPLE) =>
                {
                    let index = test_index;
                    test_index += 1;
                    if changed.contains(&index) {
                        let context = resolver(loaded, module, &lookups, Some(&reachable_set), shadowed(function));
                        if !allowed_block(&function.body, &context) {
                            return Ok(false);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let mut function_hashes: HashMap<usize, &str> = HashMap::with_capacity(manifest.reachable.len());
    for (position, &function) in manifest.reachable.iter().enumerate() {
        let Some(&module) = manifest.reachable_modules.get(position) else { return Ok(false) };
        if module == u32::MAX {
            return Ok(false);
        }
        let Some(content) = hashes.content.get(module as usize) else { return Ok(false) };
        function_hashes.insert(function, content.as_str());
    }
    let cache = ray_project::cache_directory()?;
    let glue_key = shards::glue_key(&manifest.meta);
    let Some(glue_object) = objects::cached_shard(&glue_key, &cache) else { return Ok(false) };
    let mut slots: Vec<Option<PathBuf>> = vec![None; manifest.groups.len() + 1];
    slots[manifest.groups.len()] = Some(glue_object);
    let mut misses: Vec<(usize, String)> = Vec::new();
    let mut shard_hits = 0usize;
    let mut dirty: HashSet<usize> = changed_modules.iter().copied().collect();
    for (slot, group) in manifest.groups.iter().enumerate() {
        let mut file_hashes = Vec::with_capacity(group.len());
        for &function in group {
            let Some(hash) = function_hashes.get(&function) else { return Ok(false) };
            file_hashes.push((*hash).to_string());
        }
        let key = shards::shard_key(&manifest.meta, group, &file_hashes);
        if let Some(object) = objects::cached_shard(&key, &cache) {
            slots[slot] = Some(object);
            shard_hits += 1;
        } else {
            if group.iter().any(|&function| {
                !(function < manifest.normal_count
                    || (function >= manifest.test_start && function < manifest.test_start + manifest.test_count))
            }) {
                return Ok(false);
            }
            for &function in group {
                let Some(position) = manifest.reachable.binary_search(&function).ok() else { return Ok(false) };
                let module = manifest.reachable_modules[position];
                if module == u32::MAX || module as usize >= loaded.input.modules.len() {
                    return Ok(false);
                }
                dirty.insert(module as usize);
            }
            misses.push((slot, key));
        }
    }
    if misses.is_empty() || misses.len() == manifest.groups.len() {
        return Ok(false);
    }
    let unchanged: HashSet<usize> = (0..loaded.input.modules.len()).filter(|index| !dirty.contains(index)).collect();
    let (program, _diagnostics) =
        profile::time("check", || ray_check::check_with_unchanged(&loaded.input, false, unchanged));
    let Some(mut program) = program else {
        return Ok(false);
    };
    if program.functions.len() != manifest.normal_count + manifest.test_count
        || program.tests.len() != manifest.test_count
    {
        return Ok(false);
    }
    if !program.tests.iter().enumerate().all(|(offset, test)| test.function == manifest.normal_count + offset) {
        return Ok(false);
    }
    let mut test_functions = program.functions.split_off(manifest.normal_count);
    let pretest_count = manifest.test_start - manifest.normal_count;
    for generated in &manifest.pretest_generated {
        if generated.test {
            return Ok(false);
        }
        program.functions.push(placeholder(generated));
    }
    program.functions.append(&mut test_functions);
    for test in &mut program.tests {
        test.function += pretest_count;
    }
    for generated in &manifest.generated {
        if generated.test {
            return Ok(false);
        }
        program.functions.push(placeholder(generated));
    }
    if program.functions.len() != manifest.function_count {
        return Ok(false);
    }
    if request.entry == Entry::Main && program.main.is_none() {
        return Ok(false);
    }

    // The first task of a program changes what every shard has to contain.
    if !manifest.tasks && ray_codegen::has_tasks(&program, &manifest.reachable) {
        return Ok(false);
    }
    program.tasks = manifest.tasks;

    let map = &loaded.map;
    let location = |span: Span| {
        let (line, _) = map.position(span);
        format!("{}:{line}", map.file(span.file).path.display())
    };
    let position = |span: Span| {
        let (line, column) = map.position(span);
        (map.file(span.file).path.display().to_string(), line as u32, column as u32)
    };
    let debugging = matches!(request.profile, Profile::Debug).then_some(&position as ray_codegen::Position);
    let mut irs = Vec::with_capacity(misses.len());
    let mut miss_keys = Vec::with_capacity(misses.len());
    let mut miss_slots = Vec::with_capacity(misses.len());
    let mut bytes = 0usize;
    for (slot, key) in misses {
        let ir = profile::time("codegen", || {
            ray_codegen::emit_shard(
                &program,
                request.entry,
                &location,
                debugging,
                request.cost,
                &manifest.reachable,
                &manifest.groups[slot],
            )
        });
        bytes += ir.len();
        irs.push(ir);
        miss_keys.push(key);
        miss_slots.push(slot);
    }
    let shard_misses = irs.len();
    let flags: Vec<&str> = request.optimisation.iter().chain(request.sanitize.iter()).copied().collect();
    let (compiled, internal_hits, internal_misses) =
        profile::time("object_compile", || objects::compile_all_keyed(&irs, &flags, &cache))?;
    for ((object, _hit, ir_key), (slot, shard_key)) in compiled.into_iter().zip(miss_slots.into_iter().zip(miss_keys)) {
        let _ = objects::store_shard(&shard_key, &ir_key, &cache);
        slots[slot] = Some(object);
    }
    let objects: Vec<PathBuf> = slots.into_iter().map(|slot| slot.expect("every shard cached or compiled")).collect();
    if let Some(parent) = request.output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", request.output.display()))?;
    }
    let runtime_flags: Vec<&str> = request.runtime_flags.iter().chain(request.sanitize.iter()).copied().collect();
    let runtime = profile::time("runtime", || ray_runtime::objects(&cache, &runtime_flags))?;
    let mut clang = ray_runtime::linker();
    clang
        .args(request.optimisation)
        .arg("-Wno-override-module")
        .args(request.sanitize)
        .args(&objects)
        .args(&runtime)
        .args(ray_runtime::LIBRARIES);
    add_links(&mut clang, &program.links);
    let result = profile::time("clang", || clang.arg("-o").arg(request.output).output())
        .map_err(|e| format!("could not run clang (is it installed?): {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "clang rejected the generated code; this is a Rayline bug ({}):\n{}",
            request.output.display(),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    profile::metric("shards", (manifest.groups.len() + 1) as i64);
    profile::metric("shard_hits", shard_hits as i64);
    profile::metric("shard_misses", shard_misses as i64);
    profile::metric("ir_bytes", bytes as i64);
    profile::metric("object_hits", (shard_hits + internal_hits) as i64);
    profile::metric("object_misses", internal_misses as i64);
    profile::metric("functions", manifest.reachable.len() as i64);
    profile::metric("program_functions", program.functions.len() as i64);
    profile::metric("incremental", 1);
    profile::time("artifact_store", || artifact::store(target, request.key, request.output));

    let mut updated = manifest;
    updated.module_contents = hashes.content;
    updated.module_functions = current_functions;
    save_path(&path, &updated);
    Ok(true)
}

fn add_links(clang: &mut Command, links: &[String]) {
    for library in links {
        if library.contains('/') || library.ends_with(".a") || library.ends_with(".so") || library.ends_with(".c") {
            clang.arg(library);
            if let Some(parent) =
                Path::new(library).parent().filter(|path| !path.as_os_str().is_empty() && !library.ends_with(".c"))
            {
                clang.arg(format!("-Wl,-rpath,{}", parent.display()));
            }
        } else {
            clang.arg(format!("-l{library}"));
        }
    }
}
