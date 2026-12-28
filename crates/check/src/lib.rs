//! Names, types, errors and permissions. Turns syntax into `rose_hir`.
mod body;
mod collect;
mod env;
mod generics;
mod imports;
pub mod index;
mod input;
mod interfaces;
mod perms;
mod record;
mod types;

pub use body::EXAMPLE;
pub use input::{Input, ModuleInput, PackageInput, OWN_PREFIX};
pub use perms::NAMES as PERMISSIONS;

use rose_hir::Program;
use rose_source::Diagnostics;

/// For every module, the modules it imports.
/// The module that `import path` names, seen from a module of `package`.
pub fn resolve(input: &Input, package: usize, path: &[String]) -> Option<usize> {
    collect::resolve_import(input, package, path).map(|env::ModuleRef::User(target)| target)
}

pub fn imports_of(input: &Input) -> Vec<Vec<usize>> {
    input
        .modules
        .iter()
        .map(|module| {
            let targets = module.ast.imports.iter();
            targets
                .filter_map(|i| match collect::resolve_import(input, module.package, &i.path) {
                    Some(env::ModuleRef::User(target)) => Some(target),
                    _ => None,
                })
                .collect()
        })
        .collect()
}

/// The program is only returned when there are no errors.
pub fn check(input: &Input) -> (Option<Program>, Diagnostics) {
    let (program, diagnostics, _) = run(input, None);
    (program, diagnostics)
}

/// Also records what every name means, for editors.
pub fn analyse(input: &Input) -> (Diagnostics, index::Index) {
    let (_, diagnostics, index) = run(input, Some(index::Index::default()));
    (diagnostics, index.unwrap_or_default())
}

fn run(input: &Input, index: Option<index::Index>) -> (Option<Program>, Diagnostics, Option<index::Index>) {
    let mut env = env::Env::new(input);
    env.index = index;
    collect::collect(&mut env);
    record::globals(&mut env);
    body::check_all(&mut env);
    imports::check_unused(&mut env);
    perms::check_allow(&mut env);
    let mut diagnostics = env.diagnostics;
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    // Every instance of a generic function would repeat its diagnostics.
    diagnostics.dedup_by_key(|d| (d.span, d.code));
    let program = diagnostics.is_empty().then_some(env.program);
    (program, diagnostics, env.index)
}
