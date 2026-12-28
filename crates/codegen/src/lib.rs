//! Lowers the typed program to textual LLVM IR.
mod arithmetic;
mod builtin;
mod closure;
mod descriptor;
mod expr;
mod function;
mod ir;
mod matching;
mod parallel;
mod place;
mod stmt;

use function::{Emitter, Mode};
use rose_hir::Program;
use rose_source::Span;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Main,
    Tests,
}

/// `location` renders a span as `file:line` for runtime messages.
pub fn emit(program: &Program, entry: Entry, location: &dyn Fn(Span) -> String) -> String {
    let mut module = ir::Module::default();
    let mut emitter = Emitter { program, module: &mut module, location, descriptors: Default::default() };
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
