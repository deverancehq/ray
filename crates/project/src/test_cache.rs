//! Affected-test analysis and persistent verdict cache.
//!
//! A pure test is cacheable by the content of its module and every module its
//! module imports transitively. Verdicts are keyed by that content cone, the
//! compiler identity and the test compilation recipe; failures are never stored.
use crate::{Loaded, Result};
use ray_check::imports_of;
use ray_syntax::ast::{self, ExprKind, ItemKind, PatternKind, StmtKind, TextSegment};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Header of the verdict cache file.
const CACHE_VERSION: &str = "rayline-test-cache-v1";
/// Domain separator for test verdict keys.
const KEY_VERSION: &str = "rayline-test-verdict-v1";

/// One executable test and the information needed to decide whether to run it.
pub struct TestInfo {
    pub name: String,
    /// Index of the module that declares the test.
    pub module: usize,
    /// Identity of that module (`package/relative.path`).
    pub module_name: String,
    /// Position of the test among the executable tests of its module.
    pub ordinal: usize,
    /// No declared permission and no `parallel` in the body.
    pub pure: bool,
    /// Complete content-addressed verdict key.
    pub key: String,
    /// The module and all modules reachable through imports.
    pub cone: Vec<usize>,
}

fn hash_part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The compilation recipe of a `rayline test` binary.
pub fn recipe() -> String {
    let sanitize = if std::env::var_os("RAYLINE_SANITIZE").is_some() { "on" } else { "off" };
    format!("profile=debug;entry=tests;sanitize={sanitize};cost=false")
}

fn module_identity(loaded: &Loaded, module: usize) -> String {
    let info = &loaded.input.modules[module];
    format!("{}/{}", loaded.input.packages[info.package].name, info.path.join("."))
}

/// Content hash of one module: path, source text and module identity.
fn module_hash(loaded: &Loaded, module: usize) -> String {
    let info = &loaded.input.modules[module];
    let file = loaded.map.file(info.file);
    let mut hash = Sha256::new();
    hash_part(&mut hash, KEY_VERSION.as_bytes());
    hash_part(&mut hash, &(info.package as u64).to_le_bytes());
    for part in &info.path {
        hash_part(&mut hash, part.as_bytes());
    }
    hash_part(&mut hash, file.path.to_string_lossy().as_bytes());
    hash_part(&mut hash, file.text.as_bytes());
    hex(hash)
}

fn cone_hash(loaded: &Loaded, cone: &[usize], hashes: &[String]) -> String {
    let mut pairs: Vec<(String, &str)> =
        cone.iter().map(|&module| (module_identity(loaded, module), hashes[module].as_str())).collect();
    pairs.sort();
    let mut hash = Sha256::new();
    hash_part(&mut hash, KEY_VERSION.as_bytes());
    for (name, content) in pairs {
        hash_part(&mut hash, name.as_bytes());
        hash_part(&mut hash, content.as_bytes());
    }
    hex(hash)
}

fn test_key(name: &str, ordinal: usize, module: &str, cone: &str, recipe: &str) -> String {
    let mut hash = Sha256::new();
    hash_part(&mut hash, KEY_VERSION.as_bytes());
    hash_part(&mut hash, ray_source::BUILD_ID.as_bytes());
    hash_part(&mut hash, recipe.as_bytes());
    hash_part(&mut hash, name.as_bytes());
    hash_part(&mut hash, &(ordinal as u64).to_le_bytes());
    hash_part(&mut hash, module.as_bytes());
    hash_part(&mut hash, cone.as_bytes());
    hex(hash)
}

/// Every executable test, in module and item order.
pub fn benchmarks(loaded: &Loaded) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (index, module) in loaded.input.modules.iter().enumerate() {
        if !loaded.input.packages[module.package].tests {
            continue;
        }
        for item in &module.ast.items {
            let ItemKind::Test(function) = &item.kind else { continue };
            if function.name.starts_with(ray_check::BENCHMARK) {
                found.push((index, function.name.clone()));
            }
        }
    }
    found
}

pub fn test_infos(loaded: &Loaded, recipe: &str) -> Vec<TestInfo> {
    let input = &loaded.input;
    let imports = imports_of(input);
    let module_hashes: Vec<String> = (0..input.modules.len()).map(|m| module_hash(loaded, m)).collect();
    let mut infos = Vec::new();
    for (module_index, module) in input.modules.iter().enumerate() {
        if !input.packages[module.package].tests {
            continue;
        }
        let mut seen = BTreeSet::new();
        let mut pending = vec![module_index];
        while let Some(next) = pending.pop() {
            if seen.insert(next) {
                pending.extend(imports.get(next).into_iter().flatten().copied());
            }
        }
        let cone: Vec<usize> = seen.into_iter().collect();
        let digest = cone_hash(loaded, &cone, &module_hashes);
        let identity = module_identity(loaded, module_index);
        let mut ordinal = 0;
        for item in &module.ast.items {
            let ItemKind::Test(function) = &item.kind else { continue };
            if function.name.starts_with([ray_check::EXAMPLE, ray_check::BENCHMARK]) {
                continue;
            }
            let pure = function.uses.is_empty() && !has_parallel(&function.body);
            let key = test_key(&function.name, ordinal, &identity, &digest, recipe);
            infos.push(TestInfo {
                name: function.name.clone(),
                module: module_index,
                module_name: identity.clone(),
                ordinal,
                pure,
                key,
                cone: cone.clone(),
            });
            ordinal += 1;
        }
    }
    infos
}

fn has_parallel(block: &ast::Block) -> bool {
    block.stmts.iter().any(stmt_parallel)
}

fn stmt_parallel(stmt: &ast::Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Declare { value, .. } => expr_parallel(value),
        StmtKind::Assign { target, value } => expr_parallel(target) || expr_parallel(value),
        StmtKind::Expr(expr) => expr_parallel(expr),
        StmtKind::Return(value) => value.as_ref().is_some_and(expr_parallel),
        StmtKind::Fail(error) => expr_parallel(error),
        StmtKind::If { cond, then, otherwise } => {
            expr_parallel(cond) || has_parallel(then) || otherwise.as_deref().is_some_and(stmt_parallel)
        }
        StmtKind::Block(block) => has_parallel(block),
        StmtKind::For { iterable, body, .. } => expr_parallel(iterable) || has_parallel(body),
        StmtKind::While { cond, body } => expr_parallel(cond) || has_parallel(body),
        StmtKind::Break | StmtKind::Continue => false,
        StmtKind::Match { subject, arms } => {
            expr_parallel(subject) || arms.iter().any(|arm| pattern_parallel(&arm.pattern) || has_parallel(&arm.body))
        }
        // Substitutes are impure state, like concurrency.
        StmtKind::Parallel(_) | StmtKind::With(_) => true,
        StmtKind::Expect { expr, .. } => expr_parallel(expr),
    }
}

fn pattern_parallel(pattern: &ast::Pattern) -> bool {
    match &pattern.kind {
        PatternKind::Literal(expr) => expr_parallel(expr),
        PatternKind::Wildcard | PatternKind::None | PatternKind::Typed { .. } | PatternKind::Variant { .. } => false,
    }
}

fn expr_parallel(expr: &ast::Expr) -> bool {
    match &expr.kind {
        ExprKind::Integer(_) | ExprKind::Number(_) | ExprKind::Boolean(_) | ExprKind::None | ExprKind::Name(_) => false,
        ExprKind::Text(segments) => segments.iter().any(|segment| match segment {
            TextSegment::Literal(_) => false,
            TextSegment::Expr(expr) => expr_parallel(expr),
        }),
        ExprKind::Field { base, .. } => expr_parallel(base),
        ExprKind::Call { callee, args, .. } => {
            expr_parallel(callee) || args.iter().any(|arg| expr_parallel(&arg.value))
        }
        ExprKind::Index { base, index } => expr_parallel(base) || expr_parallel(index),
        ExprKind::List(items) => items.iter().any(expr_parallel),
        ExprKind::Map(entries) => entries.iter().any(|(key, value)| expr_parallel(key) || expr_parallel(value)),
        ExprKind::Set(items) => items.iter().any(expr_parallel),
        ExprKind::Recover { call, body, .. } => expr_parallel(call) || has_parallel(body),
        ExprKind::Unary { value, .. } => expr_parallel(value),
        ExprKind::Binary { left, right, .. } => expr_parallel(left) || expr_parallel(right),
        ExprKind::Try { value, or_fail } => {
            expr_parallel(value) || or_fail.as_ref().is_some_and(|or_fail| expr_parallel(&or_fail.error))
        }
        ExprKind::If(stmt) | ExprKind::Element(stmt) | ExprKind::Exit(stmt) => stmt_parallel(stmt),
        ExprKind::Children(block) => has_parallel(block),
        ExprKind::Group(inner) => expr_parallel(inner),
        ExprKind::Match { subject, arms } => {
            expr_parallel(subject) || arms.iter().any(|arm| pattern_parallel(&arm.pattern) || has_parallel(&arm.body))
        }
        ExprKind::Lambda { body, .. } => has_parallel(body),
    }
}

/// The verdict cache path below the target root.
pub fn verdicts_path(root: &Path) -> PathBuf {
    root.join("build/test-cache")
}

fn valid_key(line: &str) -> bool {
    line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads the cached verdict keys, ignoring a missing or incompatible file.
pub fn load_verdicts(root: &Path) -> BTreeSet<String> {
    let Ok(raw) = std::fs::read_to_string(verdicts_path(root)) else {
        return BTreeSet::new();
    };
    let mut lines = raw.lines();
    if lines.next() != Some(CACHE_VERSION) {
        return BTreeSet::new();
    }
    lines.filter(|line| valid_key(line)).map(str::to_string).collect()
}

/// Writes the verdict keys atomically with a version header.
pub fn save_verdicts(root: &Path, keys: &BTreeSet<String>) -> Result<()> {
    let path = verdicts_path(root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut text = String::from(CACHE_VERSION);
    text.push('\n');
    for key in keys {
        text.push_str(key);
        text.push('\n');
    }
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let temporary = path.with_file_name(format!("test-cache.tmp.{}.{unique}", std::process::id()));
    if let Err(error) = std::fs::write(&temporary, text) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("{}: {error}", temporary.display()));
    }
    if let Err(error) = std::fs::rename(&temporary, &path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("{}: {error}", path.display()));
    }
    Ok(())
}

const SNAPSHOT_VERSION: &str = "rayline-test-snapshot-v1";

#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    version: String,
    fingerprint: String,
    recipe: String,
    verdict: String,
    names: Vec<String>,
}

fn snapshot_path(root: &Path) -> PathBuf {
    root.join("build/test-state")
}

fn verdict_digest(root: &Path) -> Option<String> {
    let bytes = std::fs::read(verdicts_path(root)).ok()?;
    let mut hash = Sha256::new();
    hash.update(bytes);
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// All tests were pure passes for this exact source fingerprint and verdict file.
pub fn load_snapshot(root: &Path, fingerprint: &str, recipe: &str) -> Option<Vec<String>> {
    let bytes = std::fs::read(snapshot_path(root)).ok()?;
    let snapshot: Snapshot = bincode::deserialize(&bytes).ok()?;
    if snapshot.version != SNAPSHOT_VERSION
        || snapshot.fingerprint != fingerprint
        || snapshot.recipe != recipe
        || Some(snapshot.verdict) != verdict_digest(root)
    {
        return None;
    }
    Some(snapshot.names)
}

pub fn save_snapshot(root: &Path, fingerprint: &str, recipe: &str, names: &[String]) {
    let Some(verdict) = verdict_digest(root) else { return };
    let snapshot = Snapshot {
        version: SNAPSHOT_VERSION.into(),
        fingerprint: fingerprint.into(),
        recipe: recipe.into(),
        verdict,
        names: names.to_vec(),
    };
    let Ok(bytes) = bincode::serialize(&snapshot) else { return };
    let path = snapshot_path(root);
    let Some(parent) = path.parent() else { return };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let temporary = path.with_extension(format!("tmp.{}", std::process::id()));
    if std::fs::write(&temporary, bytes).is_ok() && std::fs::rename(&temporary, &path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

pub fn remove_snapshot(root: &Path) {
    let _ = std::fs::remove_file(snapshot_path(root));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_framed_and_versioned() {
        let parsed = ray_syntax::parse(
            0,
            "test \"one\" {\n  expect 1 == 1\n}\n\ntest \"console\" uses console {\n  expect 1 == 1\n}\n\ntest \"parallel\" {\n  parallel {\n    x = one()\n  }\n}\n\nfunction one(): Integer {\n  return 1\n}\n",
        );
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let mut map = ray_source::SourceMap::default();
        let file = map.add("source/main.ray".into(), "test \"one\" {\n  expect 1 == 1\n}\n".into());
        let loaded = Loaded {
            input: ray_check::Input {
                packages: vec![ray_check::PackageInput {
                    name: "demo".into(),
                    dependencies: Vec::new(),
                    allow: None,
                    tests: true,
                }],
                modules: vec![ray_check::ModuleInput {
                    package: 0,
                    path: vec!["main".into()],
                    file,
                    ast: parsed.module,
                }],
                prelude: None,
                library_package: None,
                layout: Vec::new(),
                unchanged: Default::default(),
            },
            map,
            diagnostics: Vec::new(),
            slim: Vec::new(),
        };
        let infos = test_infos(&loaded, "recipe");
        assert_eq!(infos.len(), 3);
        assert!(infos[0].pure && infos[0].key.len() == 64);
        assert!(!infos[1].pure);
        assert!(!infos[2].pure);
        assert_eq!(infos[0].cone, vec![0]);
        assert_ne!(infos[0].key, infos[1].key);
    }

    #[test]
    fn verdicts_survive_roundtrip_and_reject_bad_header() {
        let root = std::env::temp_dir().join(format!("ray-test-cache-{}-{}", std::process::id(), "unit"));
        let _ = std::fs::remove_dir_all(&root);
        let mut keys = BTreeSet::new();
        keys.insert("a".repeat(64));
        keys.insert("b".repeat(64));
        save_verdicts(&root, &keys).expect("save");
        assert_eq!(load_verdicts(&root), keys);
        std::fs::write(verdicts_path(&root), "old\n").expect("overwrite");
        assert!(load_verdicts(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
