//! Names, types, errors and permissions. Turns syntax into `ray_hir`.
mod audit;
mod body;
pub mod builtins;
mod collect;
mod env;
mod foreign;
mod generics;
mod imports;
pub mod index;
mod input;
mod interfaces;
mod perms;
mod record;
mod refine;
mod types;

pub use audit::{audit, AuditDynamic, AuditFunction, AuditPackage, AuditReport};
pub use body::EXAMPLE;
pub use input::{Input, ModuleInput, PackageInput, OWN_PREFIX};
pub use perms::NAMES as PERMISSIONS;
pub use ray_syntax::ast::BENCHMARK;

use ray_hir::Program;
use ray_source::Diagnostics;

/// For every module, the modules it imports.
/// The module that `import path` names, seen from a module of `package`.
pub fn resolve(input: &Input, package: usize, path: &[String]) -> Option<usize> {
    collect::resolve_import(input, package, path).map(|env::ModuleRef::User(target)| target)
}

/// `cart.test.ray`, as `cart.bench.ray`, is part of the module `cart`: it sees all of it.
pub fn parent_of(input: &Input, module: usize) -> Option<usize> {
    let found = &input.modules[module];
    let (last, folders) = found.path.split_last()?;
    let name = last.strip_suffix(".test").or_else(|| last.strip_suffix(".bench"))?;
    input
        .modules
        .iter()
        .position(|m| m.package == found.package && m.path.split_last().is_some_and(|(l, f)| l == name && f == folders))
}

pub fn imports_of(input: &Input) -> Vec<Vec<usize>> {
    input
        .modules
        .iter()
        .enumerate()
        .map(|(index, module)| {
            let targets = module.ast.imports.iter();
            targets
                .filter_map(|i| match collect::resolve_import(input, module.package, &i.path) {
                    Some(env::ModuleRef::User(target)) => Some(target),
                    _ => None,
                })
                .chain(parent_of(input, index))
                .collect()
        })
        .collect()
}

/// The program is only returned when there are no errors.
pub fn check(input: &Input) -> (Option<Program>, Diagnostics) {
    check_with(input, false)
}

/// With `strict`, unused parameters and `_` locals are also reported as warnings.
pub fn check_with(input: &Input, strict: bool) -> (Option<Program>, Diagnostics) {
    let env = run_env_unchanged(input, None, strict, false, None, false);
    let (program, diagnostics, _) = finish(env);
    (program, diagnostics)
}

/// Like `check_with`, trusting the bodies of `unchanged` modules.
pub fn check_with_unchanged(
    input: &Input,
    strict: bool,
    unchanged: std::collections::HashSet<usize>,
) -> (Option<Program>, Diagnostics) {
    let env = run_env_unchanged(input, None, strict, false, Some(unchanged), false);
    let (program, diagnostics, _) = finish(env);
    (program, diagnostics)
}

/// What `check_with` reports, without keeping the program: each body is
/// dropped as soon as it has been checked.
pub fn diagnose(input: &Input, strict: bool, unchanged: Option<std::collections::HashSet<usize>>) -> Diagnostics {
    finish(run_env_unchanged(input, None, strict, false, unchanged, true)).1
}

/// Also records what every name means, for editors.
pub fn analyse(input: &Input) -> (Diagnostics, index::Index) {
    let env = run_env_unchanged(input, Some(index::Index::default()), false, false, None, true);
    let (_, diagnostics, index) = finish(env);
    (diagnostics, index.unwrap_or_default())
}

fn run_env<'a>(input: &'a Input, index: Option<index::Index>, strict: bool, collect_audit: bool) -> env::Env<'a> {
    run_env_unchanged(input, index, strict, collect_audit, None, false)
}

fn run_env_unchanged<'a>(
    input: &'a Input,
    index: Option<index::Index>,
    strict: bool,
    collect_audit: bool,
    unchanged: Option<std::collections::HashSet<usize>>,
    discard: bool,
) -> env::Env<'a> {
    let mut env = env::Env::new(input);
    if let Some(unchanged) = unchanged {
        env.unchanged = unchanged;
    }
    env.index = index;
    env.strict = strict;
    env.collect_audit = collect_audit;
    env.discard = discard;
    env.diagnostics.extend(input.layout.iter().cloned());
    collect::collect(&mut env);
    record::globals(&mut env);
    body::check_all(&mut env);
    record::relations(&mut env);
    imports::check_unused(&mut env);
    perms::check_allow(&mut env);
    env
}

fn finish(mut env: env::Env<'_>) -> (Option<Program>, Diagnostics, Option<index::Index>) {
    let mut diagnostics = std::mem::take(&mut env.diagnostics);
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    // Every instance of a generic function would repeat its diagnostics.
    diagnostics.dedup_by_key(|d| (d.span, d.code));
    let fatal = diagnostics.iter().any(|d| d.severity == ray_source::Severity::Error);
    let program = (!fatal).then_some(env.program);
    (program, diagnostics, env.index)
}
