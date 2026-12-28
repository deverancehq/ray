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

/// Source of the list methods, to be parsed as one more module.
pub const LIST_LIBRARY: &str = include_str!("../std/list.rose");

use rose_hir::Program;
use rose_source::Diagnostics;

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
