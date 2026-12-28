//! Names, types, errors and permissions. Turns syntax into `rose_hir`.
mod body;
mod collect;
mod env;
mod generics;
mod imports;
mod input;
mod perms;
mod prelude;
mod types;

pub use body::EXAMPLE;
pub use input::{Input, ModuleInput, PackageInput};

/// Libraries written in Rose that come with the compiler, by import name. The
/// first one holds the list methods.
pub const LIBRARIES: &[(&str, &str)] = &[
    ("list", include_str!("../std/list.rose")),
    ("bytes", include_str!("../std/bytes.rose")),
    ("net", include_str!("../std/net.rose")),
];

use rose_hir::Program;
use rose_source::Diagnostics;

/// For every module, the modules it imports.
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
    let mut env = env::Env::new(input);
    prelude::declare(&mut env);
    collect::collect(&mut env);
    body::check_all(&mut env);
    imports::check_unused(&mut env);
    perms::check_allow(&mut env);
    let mut diagnostics = env.diagnostics;
    diagnostics.sort_by_key(|d| (d.span.file, d.span.start));
    // Every instance of a generic function would repeat its diagnostics.
    diagnostics.dedup_by_key(|d| (d.span, d.code));
    let program = diagnostics.is_empty().then_some(env.program);
    (program, diagnostics)
}
