//! Function bodies checked on several threads, with the result of checking
//! them one after another.
//!
//! Each thread works on a copy of the tables as they are once everything is
//! declared. Checking a body only adds to them: lambdas and instances of
//! generic functions, which are logged and allocated again in source order, and
//! now and then a type, which sends that body back to be checked in order.
use crate::env::Env;
use ray_hir::{Function, Type};
use ray_source::Diagnostics;
use ray_syntax::ast::{self, ItemKind};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Below this, copying the tables costs more than the threads save.
const ENOUGH: usize = 2000;

/// Bodies a thread takes at a time; one when a test asks for threads on a
/// small program, so that they all take part.
fn batch(tasks: usize) -> usize {
    if tasks < ENOUGH {
        1
    } else {
        64
    }
}

#[derive(Clone)]
enum Made {
    Lambda(usize),
    Instance(usize, usize, Vec<Type>),
}

#[derive(Clone, Default)]
pub struct Log(Vec<Made>);

impl Log {
    pub fn lambda(&mut self, id: usize) {
        self.0.push(Made::Lambda(id));
    }

    pub fn instance(&mut self, id: usize, function: usize, types: &[Type]) {
        self.0.push(Made::Instance(id, function, types.to_vec()));
    }
}

enum Allocation {
    Lambda(usize, Box<Function>),
    Instance(usize, usize, Vec<Type>),
}

/// What checking one body gave.
pub struct Checked {
    function: Function,
    made: Vec<Allocation>,
    diagnostics: Diagnostics,
    /// Functions from here on only exist in the thread's copy.
    base: usize,
}

impl Checked {
    /// Puts it in the program, numbering what it allocated as checking it here
    /// would have.
    pub fn apply(mut self, env: &mut Env, id: usize) {
        let mut ids = HashMap::new();
        let mut lambdas = Vec::new();
        for made in self.made {
            match made {
                Allocation::Lambda(local, function) => {
                    ids.insert(local, env.program.functions.len());
                    lambdas.push(env.program.functions.len());
                    env.program.functions.push(*function);
                }
                Allocation::Instance(local, function, types) => {
                    ids.insert(local, crate::generics::instantiate(env, function, &types));
                }
            }
        }
        let base = self.base;
        let change = |id: usize| if id < base { id } else { ids[&id] };
        for lambda in lambdas {
            ray_hir::renumber(&mut env.program.functions[lambda].body, change);
        }
        ray_hir::renumber(&mut self.function.body, change);
        env.program.functions[id] = self.function;
        env.diagnostics.append(&mut self.diagnostics);
    }
}

struct Task<'a> {
    id: usize,
    module: usize,
    ast: &'a ast::Function,
}

/// The bodies worth checking apart: written in Ray, not generic, changed.
fn tasks<'a>(env: &Env<'a>) -> Vec<Task<'a>> {
    let input = env.input;
    let mut tasks = Vec::new();
    let mut id = 0;
    for (module, found) in input.modules.iter().enumerate() {
        for item in &found.ast.items {
            let ItemKind::Function(f) = &item.kind else { continue };
            let own = !f.native && f.foreign.is_none() && !env.generics.contains_key(&id);
            if own && !env.unchanged.contains(&module) {
                tasks.push(Task { id, module, ast: f });
            }
            id += 1;
        }
    }
    tasks
}

fn threads(tasks: usize) -> usize {
    let setting = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<usize>().ok());
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    // Every thread holds a copy of the tables: past four they mostly cost memory.
    let jobs = setting("RAYLINE_JOBS").unwrap_or(cores).clamp(1, 4);
    if tasks < setting("RAYLINE_PARALLEL_CHECK").unwrap_or(ENOUGH) {
        return 1;
    }
    jobs.min(tasks.div_ceil(batch(tasks))).max(1)
}

/// The results by function id; what is missing is checked in order.
pub fn check(env: &mut Env) -> HashMap<usize, Checked> {
    // Editors and audits record more than is merged here.
    if env.index.is_some() || env.collect_audit {
        return HashMap::new();
    }
    let tasks = tasks(env);
    let workers = threads(tasks.len());
    if workers < 2 {
        return HashMap::new();
    }
    let next = AtomicUsize::new(0);
    let batch = batch(tasks.len());
    let base = &*env;
    let work = || {
        let mut own = copy(base);
        let mut done = Vec::new();
        loop {
            let start = next.fetch_add(batch, Ordering::Relaxed);
            if start >= tasks.len() {
                return (done, own.used_imports, own.imported);
            }
            for task in &tasks[start..tasks.len().min(start + batch)] {
                if let Some(checked) = one(&mut own, base, task) {
                    done.push((task.id, checked));
                }
            }
        }
    };
    let results: Vec<_> = std::thread::scope(|scope| {
        let spawned: Vec<_> = (0..workers)
            // Checking recurses with the tree, as on the main thread.
            .filter_map(|_| std::thread::Builder::new().stack_size(256 << 20).spawn_scoped(scope, work).ok())
            .collect();
        // A thread that fails only leaves its bodies to be checked in order,
        // where the same failure is reported.
        spawned.into_iter().filter_map(|worker| worker.join().ok()).collect()
    });
    let mut checked = HashMap::new();
    for (done, used, imported) in results {
        checked.extend(done);
        env.used_imports.extend(used);
        for (key, import) in imported {
            if import.used {
                if let Some(own) = env.imported.get_mut(&key) {
                    own.used = true;
                }
            }
        }
    }
    checked
}

/// The tables for a thread; what was already reported stays behind.
fn copy<'a>(base: &Env<'a>) -> Env<'a> {
    let mut env = base.clone();
    env.diagnostics.clear();
    env
}

/// Nothing when the body made a type: ids of types cannot be renumbered.
fn one<'a>(env: &mut Env<'a>, base: &Env<'a>, task: &Task) -> Option<Checked> {
    let (functions, types) = (base.program.functions.len(), base.program.types.len());
    env.log = Some(Log::default());
    let signature = env.signatures[task.id].clone();
    super::function(env, task.module, task.id, task.ast, signature);
    env.type_params.clear();
    let log = env.log.take().unwrap_or_default();
    let diagnostics = std::mem::take(&mut env.diagnostics);
    env.queue.clear();
    if env.program.types.len() != types || env.constant_functions.len() != base.constant_functions.len() {
        // Which imports were used is not lost with the copy.
        let used = std::mem::take(&mut env.used_imports);
        let imported = std::mem::take(&mut env.imported);
        *env = Env { used_imports: used, imported, ..copy(base) };
        return None;
    }
    let made = log
        .0
        .into_iter()
        .map(|made| match made {
            Made::Lambda(id) => {
                let empty = empty(&env.program.functions[task.id]);
                Allocation::Lambda(id, Box::new(std::mem::replace(&mut env.program.functions[id], empty)))
            }
            Made::Instance(id, function, types) => Allocation::Instance(id, function, types),
        })
        .collect();
    let empty = empty(&env.program.functions[task.id]);
    let function = std::mem::replace(&mut env.program.functions[task.id], empty);
    Some(Checked { function, made, diagnostics, base: functions })
}

/// Stands where a body was taken from.
fn empty(function: &Function) -> Function {
    Function {
        name: String::new(),
        params: Vec::new(),
        locals: Vec::new(),
        ret: Type::Unit,
        fails: None,
        body: Default::default(),
        span: function.span,
    }
}
