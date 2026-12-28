//! Each task becomes a function reading its inputs from an environment:
//! `[result, error, captured...]`.
use crate::function::{Lowering, Mode};
use rose_hir::{Expr, ExprKind, LocalId, Task, Type};
use std::collections::BTreeSet;

/// Locals the expression reads, and those it binds itself.
fn locals(e: &Expr, read: &mut BTreeSet<LocalId>) {
    match &e.kind {
        ExprKind::Local { id, .. } => {
            read.insert(*id);
        }
        ExprKind::Some(a) | ExprKind::Not(a) | ExprKind::Negate(a) | ExprKind::Field { base: a, .. } => locals(a, read),
        ExprKind::Index { base, index } => {
            locals(base, read);
            locals(index, read);
        }
        ExprKind::Concat(items)
        | ExprKind::List(items)
        | ExprKind::Call { args: items, .. }
        | ExprKind::Builtin { args: items, .. }
        | ExprKind::Record { fields: items, .. }
        | ExprKind::Variant { fields: items, .. } => items.iter().for_each(|i| locals(i, read)),
        ExprKind::Binary { left, right, .. } => {
            locals(left, read);
            locals(right, read);
        }
        ExprKind::Try { call, on_error } => {
            locals(call, read);
            if let Some(handler) = on_error {
                let mut inner = BTreeSet::new();
                locals(&handler.error, &mut inner);
                if let Some(binding) = handler.binding {
                    inner.remove(&binding);
                }
                read.extend(inner);
            }
        }
        _ => {}
    }
}

impl Lowering<'_, '_> {
    pub fn parallel(&mut self, tasks: &[Task]) {
        if tasks.is_empty() {
            return;
        }
        let mut functions = Vec::new();
        let mut environments = Vec::new();
        let mut pointers = Vec::new();
        for task in tasks {
            let mut captured = BTreeSet::new();
            locals(&task.value, &mut captured);
            let captured: Vec<LocalId> = captured.into_iter().collect();
            functions.push(self.task_function(&task.value, &captured));
            let env = self.body.array("i64", captured.len() + 2);
            for (i, &local) in captured.iter().enumerate() {
                let slot = self.local_slot(local);
                let v = self.load(&slot.pointer);
                self.retain(&v, &slot.ty);
                let at = self.body.value(format!("getelementptr i64, ptr {env}, i64 {}", i + 2));
                self.store(&v, &at);
            }
            for i in 0..2 {
                let at = self.body.value(format!("getelementptr i64, ptr {env}, i64 {i}"));
                self.store("0", &at);
            }
            environments.push(env.clone());
            pointers.push(env);
        }
        let runs = self.array("ptr", &functions);
        let envs = self.array("ptr", &pointers);
        let count = tasks.len().to_string();
        let failed = self.call("rose_parallel", &[("i64", &count), ("ptr", &runs), ("ptr", &envs)]);

        let (bad, good) = (self.body.label("failed"), self.body.label("joined"));
        let any = self.body.value(format!("icmp sge i64 {failed}, 0"));
        self.body.branch(&any, &bad, &good);
        self.body.start(&bad);
        self.first_error(tasks, &environments, &failed);
        self.body.jump(&good);
        self.body.start(&good);
        for (task, env) in tasks.iter().zip(&environments) {
            let v = self.load(env);
            match task.target {
                Some(local) => {
                    let slot = self.local_slot(local);
                    self.store(&v, &slot.pointer);
                }
                None => self.release(&v, &task.value.ty),
            }
        }
    }

    /// Releases every result and error except the first one, which propagates.
    fn first_error(&mut self, tasks: &[Task], environments: &[String], failed: &str) {
        for (index, (task, env)) in tasks.iter().zip(environments).enumerate() {
            let result = self.load(env);
            self.release(&result, &task.value.ty);
            let Some(ty) = error_type(&task.value) else { continue };
            let at = self.body.value(format!("getelementptr i64, ptr {env}, i64 1"));
            let error = self.load(&at);
            let (other, first, next) = (self.body.label("other"), self.body.label("first"), self.body.label("next"));
            let is_first = self.body.value(format!("icmp eq i64 {failed}, {index}"));
            self.body.branch(&is_first, &first, &other);
            self.body.start(&other);
            self.release(&error, &ty);
            self.body.jump(&next);
            self.body.start(&first);
            self.body.jump(&next);
            self.body.start(&next);
        }
        for (index, (task, env)) in tasks.iter().zip(environments).enumerate() {
            let Some(ty) = error_type(&task.value) else { continue };
            let (here, next) = (self.body.label("raise"), self.body.label("next"));
            let is_first = self.body.value(format!("icmp eq i64 {failed}, {index}"));
            self.body.branch(&is_first, &here, &next);
            self.body.start(&here);
            let at = self.body.value(format!("getelementptr i64, ptr {env}, i64 1"));
            let error = self.load(&at);
            self.propagate(&error, &ty, task.value.span);
            self.body.jump(&next);
            self.body.start(&next);
        }
    }

    fn task_function(&mut self, value: &Expr, captured: &[LocalId]) -> String {
        let name = self.emitter.module.global("task");
        let source = self.source;
        let mut task = Lowering::new(&mut *self.emitter, source, Mode::Task);
        for (i, &local) in captured.iter().enumerate() {
            let at = task.body.value(format!("getelementptr i64, ptr %env, i64 {}", i + 2));
            let v = task.load(&at);
            let slot = task.local_slot(local);
            task.store(&v, &slot.pointer);
        }
        let result = task.value(value);
        task.store(&result, "%env");
        task.release_all();
        let text = task.body.finish(&format!("internal i64 {name}(ptr %env)"));
        self.emitter.module.add_function(&text);
        name
    }
}

/// The type of the error a task can end with.
fn error_type(e: &Expr) -> Option<Type> {
    match &e.kind {
        ExprKind::Try { call, on_error } => match on_error {
            Some(handler) => Some(handler.error.ty.clone()),
            None => call.fails.clone(),
        },
        _ => None,
    }
}
