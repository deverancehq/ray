//! Lowers the typed program to textual LLVM IR.
mod arithmetic;
mod builtin;
mod closure;
mod debug;
mod descriptor;
mod expr;
mod ffi;
mod function;
mod ir;
mod matching;
mod parallel;
mod place;
mod stmt;

use function::{Emitter, Mode};
use ray_hir::Program;
use ray_source::Span;
use std::collections::HashSet;

pub use debug::Position;

/// The file and line of a statement, when its line coverage is wanted.
pub type Cover<'a> = &'a (dyn Fn(Span) -> Option<(String, u32)> + Sync);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Entry {
    Main,
    Tests,
}

fn roots(program: &Program, entry: Entry) -> Vec<usize> {
    let mut roots = Vec::new();
    match entry {
        Entry::Main => roots.extend(program.main),
        Entry::Tests => roots.extend(program.tests.iter().map(|t| t.function)),
    }
    roots.extend(program.defaults.values().copied());
    roots.extend(program.refined.values().copied());
    roots
}

/// Reachable functions in their original index order.
pub fn reachable_functions(program: &Program, entry: Entry) -> Vec<usize> {
    let seen = ray_hir::reachable(program, &roots(program, entry));
    (0..program.functions.len()).filter(|index| seen[*index]).collect()
}

pub fn is_test(program: &Program, index: usize, entry: Entry) -> bool {
    entry == Entry::Tests && program.tests.iter().any(|t| t.function == index)
}

fn signature(program: &Program, entry: Entry, index: usize) -> String {
    let function = &program.functions[index];
    let mut params = vec!["i64"; function.params.len()].join(", ");
    if function.fails.is_some() && !is_test(program, index, entry) {
        if !params.is_empty() {
            params.push_str(", ");
        }
        params.push_str("ptr");
    }
    format!("declare i64 @ray.{index}({params})")
}

/// Declares the functions the module names and does not define. Declaring all
/// of them in every shard would grow with the square of the program.
fn declare_others(
    module: &mut ir::Module,
    program: &Program,
    entry: Entry,
    reachable: &[usize],
    defined: &HashSet<usize>,
) {
    for index in module.references() {
        if !defined.contains(&index) && reachable.binary_search(&index).is_ok() {
            module.declare(signature(program, entry, index));
        }
    }
}

/// Whether a task of this program can be cancelled, and so has to be looked for.
pub fn has_tasks(program: &Program, reachable: &[usize]) -> bool {
    program.tasks || reachable.iter().any(|&index| ray_hir::runs_tasks(&program.functions[index]))
}

fn emitter<'a>(
    program: &'a Program,
    module: &'a mut ir::Module,
    location: &'a (dyn Fn(Span) -> String + Sync),
    position: Option<Position<'a>>,
    cost: bool,
    tasks: bool,
) -> Emitter<'a> {
    Emitter {
        program,
        module,
        location,
        position,
        cover: None,
        descriptors: Default::default(),
        c_descriptors: Default::default(),
        cost,
        tasks,
    }
}

/// `location` renders a span as `file:line` for runtime messages; with a
/// `position`, the binary also carries what a debugger needs.
pub fn emit(
    program: &Program,
    entry: Entry,
    location: &(dyn Fn(Span) -> String + Sync),
    position: Option<Position>,
) -> String {
    emit_with_cost(program, entry, location, position, false)
}

/// With `cost`, copies go through the counted runtime retain.
pub fn emit_with_cost(
    program: &Program,
    entry: Entry,
    location: &(dyn Fn(Span) -> String + Sync),
    position: Option<Position>,
    cost: bool,
) -> String {
    emit_module(program, entry, location, position, cost, &reachable_functions(program, entry), None)
}

/// One module for the coverage and profiling builds. `extra` functions are
/// kept though nothing reaches them, so that their lines count as not run.
pub fn emit_instrumented(
    program: &Program,
    entry: Entry,
    location: &(dyn Fn(Span) -> String + Sync),
    position: Position,
    extra: &[usize],
    cover: Option<Cover>,
) -> String {
    let mut wanted = roots(program, entry);
    wanted.extend_from_slice(extra);
    let seen = ray_hir::reachable(program, &wanted);
    let functions: Vec<usize> = (0..program.functions.len()).filter(|index| seen[*index]).collect();
    emit_module(program, entry, location, Some(position), false, &functions, cover)
}

fn emit_module(
    program: &Program,
    entry: Entry,
    location: &(dyn Fn(Span) -> String + Sync),
    position: Option<Position>,
    cost: bool,
    functions: &[usize],
    cover: Option<Cover>,
) -> String {
    let mut module = ir::Module::default();
    module.debug = position.map(|_| Default::default());
    let mut emitter = emitter(program, &mut module, location, position, cost, has_tasks(program, functions));
    emitter.cover = cover;
    for &index in functions {
        let function = &program.functions[index];
        let mode = if is_test(program, index, entry) { Mode::Test } else { Mode::Normal };
        emitter.function(index, function, mode);
    }
    match entry {
        Entry::Main => emitter.main(),
        Entry::Tests => emitter.test_main(),
    }
    module.debug_script();
    module.finish()
}

/// Emits one shard with the given reachable functions, declaring all others.
pub fn emit_shard(
    program: &Program,
    entry: Entry,
    location: &(dyn Fn(Span) -> String + Sync),
    position: Option<Position>,
    cost: bool,
    reachable: &[usize],
    group: &[usize],
) -> String {
    let mut module = ir::Module::default();
    module.debug = position.map(|_| Default::default());
    let defined: HashSet<usize> = group.iter().copied().collect();
    let mut emitter = emitter(program, &mut module, location, position, cost, has_tasks(program, reachable));
    for &index in group {
        let function = &program.functions[index];
        let mode = if is_test(program, index, entry) { Mode::Test } else { Mode::Normal };
        emitter.function(index, function, mode);
    }
    declare_others(&mut module, program, entry, reachable, &defined);
    module.finish()
}

/// Emits the final module with C `main` and the test table.
pub fn emit_glue(
    program: &Program,
    entry: Entry,
    location: &(dyn Fn(Span) -> String + Sync),
    position: Option<Position>,
    cost: bool,
    reachable: &[usize],
) -> String {
    let mut glue = ir::Module::default();
    glue.debug = position.map(|_| Default::default());
    let mut emitter = emitter(program, &mut glue, location, position, cost, has_tasks(program, reachable));
    match entry {
        Entry::Main => emitter.main(),
        Entry::Tests => emitter.test_main(),
    }
    glue.debug_script();
    declare_others(&mut glue, program, entry, reachable, &HashSet::new());
    glue.finish()
}

/// Emits one module per chunk of reachable functions plus a final glue module
/// defining C `main`. Function indices stay stable, so unchanged shards hit.
pub fn emit_shards(
    program: &Program,
    entry: Entry,
    location: &(dyn Fn(Span) -> String + Sync),
    position: Option<Position>,
    cost: bool,
    chunk: usize,
) -> Vec<String> {
    let chunk = chunk.max(1);
    let reachable = reachable_functions(program, entry);
    let mut modules = Vec::new();
    for group in reachable.chunks(chunk) {
        modules.push(emit_shard(program, entry, location, position, cost, &reachable, group));
    }
    modules.push(emit_glue(program, entry, location, position, cost, &reachable));
    modules
}
