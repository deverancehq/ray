//! Lowers the typed program to textual LLVM IR.
mod arithmetic;
mod builtin;
mod closure;
mod debug;
mod descriptor;
mod expr;
mod function;
mod ir;
mod matching;
mod parallel;
mod place;
mod stmt;

use function::{Emitter, Mode};
use ray_hir::Program;
use ray_source::Span;

pub use debug::Position;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Main,
    Tests,
}

/// `location` renders a span as `file:line` for runtime messages; with a
/// `position`, the binary also carries what a debugger needs.
pub fn emit(program: &Program, entry: Entry, location: &dyn Fn(Span) -> String, position: Option<Position>) -> String {
    emit_with_cost(program, entry, location, position, false)
}

/// With `cost`, copies go through the counted runtime retain.
pub fn emit_with_cost(
    program: &Program,
    entry: Entry,
    location: &dyn Fn(Span) -> String,
    position: Option<Position>,
    cost: bool,
) -> String {
    let mut module = ir::Module::default();
    module.debug = position.map(|_| Default::default());
    let mut emitter =
        Emitter { program, module: &mut module, location, position, descriptors: Default::default(), cost };
    for (index, function) in program.functions.iter().enumerate() {
        let is_test = program.tests.iter().any(|t| t.function == index);
        if is_test && entry != Entry::Tests {
            continue;
        }
        let mode = if is_test { Mode::Test } else { Mode::Normal };
        emitter.function(index, function, mode);
    }
    match entry {
        Entry::Main => emitter.main(),
        Entry::Tests => emitter.test_main(),
    }
    module.finish()
}
