//! An anonymous function captures by value. One that is still around after a
//! variable it captured has changed would silently see the old value.
//!
//! A function value is "kept" when a variable holds it, directly or inside a
//! list, record or other value. One passed to a call that gives no function
//! back is used up there. Using a holder after the captured variable changed is
//! the error.
use crate::env::Env;
use ray_hir::{Block, Builtin, Expr, ExprKind, Local, LocalId, Place, Proj, Stmt, UnionArm};
use ray_source::{Diagnostic, Span};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// (holder, captured variable, where the function was written) to where that
/// is and whether the variable has changed since.
type State = BTreeMap<(LocalId, LocalId, u32), (Span, bool)>;

/// The captures a value takes with it: (variable, where).
type Carried = BTreeSet<(LocalId, u32, u32, u32)>;

struct Walk<'e, 'a, 'f> {
    env: &'e mut Env<'a>,
    locals: &'f [Local],
    state: State,
    /// States that leave or restart the innermost loop.
    breaks: State,
    continues: State,
    reported: HashSet<u32>,
}

pub fn check(env: &mut Env, locals: &[Local], body: &Block) {
    if env.in_instance || !locals.iter().any(|l| l.mutable) {
        return;
    }
    let state = State::new();
    let mut walk = Walk { env, locals, state, breaks: State::new(), continues: State::new(), reported: HashSet::new() };
    walk.block(body);
}

fn join(into: &mut State, from: &State) {
    for (key, value) in from {
        into.entry(*key).or_insert(*value).1 |= value.1;
    }
}

impl Walk<'_, '_, '_> {
    fn holds(&self, ty: &ray_hir::Type) -> bool {
        crate::types::holds_function(self.env, ty, &mut Vec::new())
    }

    fn held(&self, holder: LocalId) -> Carried {
        let own = self.state.range((holder, 0, 0)..(holder + 1, 0, 0));
        own.map(|(&(_, captured, _), &(span, _))| (captured, span.start, span.end, span.file)).collect()
    }

    fn bind(&mut self, holder: LocalId, carried: &Carried, replace: bool) {
        if replace {
            self.state.retain(|key, _| key.0 != holder);
        }
        for &(captured, start, end, file) in carried {
            self.state.insert((holder, captured, start), (Span { file, start, end }, false));
        }
    }

    fn changed(&mut self, variable: LocalId) {
        for (key, value) in &mut self.state {
            value.1 |= key.1 == variable;
        }
    }

    fn used(&mut self, holder: LocalId, at: Span) {
        let stale = self.state.range((holder, 0, 0)..(holder + 1, 0, 0)).find(|(_, v)| v.1);
        let Some((&(_, captured, _), &(created, _))) = stale else { return };
        if !self.reported.insert(created.start) {
            return;
        }
        let name = &self.locals[captured].name;
        self.env.report(
            Diagnostic::error("capture", at, format!("this function still sees the old value of `{name}`"))
                .label(format!("used after `{name}` changed"))
                .secondary(created, format!("`{name}` is copied here, when the function is created"))
                .note("anonymous functions capture by value")
                .help(format!(
                    "create the function after the last change, or pass `{name}` to it: `(value, {name}: Type) => ...`"
                )),
        );
    }

    fn block(&mut self, block: &Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
    }

    /// Runs each block from the current state and keeps what any leaves.
    fn branches(&mut self, blocks: Vec<&Block>) {
        let before = std::mem::take(&mut self.state);
        let mut after = State::new();
        for block in blocks {
            self.state = before.clone();
            self.block(block);
            join(&mut after, &self.state);
        }
        self.state = after;
    }

    /// Repeats the body until another turn changes nothing.
    fn repeat(&mut self, condition: Option<&Expr>, variable: Option<(LocalId, &Carried)>, body: &Block) {
        let breaks = std::mem::take(&mut self.breaks);
        let continues = std::mem::take(&mut self.continues);
        loop {
            let entry = self.state.clone();
            if let Some(condition) = condition {
                self.expr(condition);
            }
            if let Some((variable, carried)) = variable {
                self.bind(variable, carried, true);
            }
            self.block(body);
            join(&mut self.state, &self.continues);
            join(&mut self.state, &entry);
            if self.state == entry {
                break;
            }
        }
        join(&mut self.state, &self.breaks);
        self.breaks = breaks;
        self.continues = continues;
    }

    fn arms(&mut self, subject: &Carried, arms: &[UnionArm], success: Option<&Block>) {
        for binding in arms.iter().flat_map(|a| a.bindings.iter().flatten()) {
            self.bind(*binding, subject, true);
        }
        self.branches(arms.iter().map(|a| &a.body).chain(success).collect());
    }

    fn place(&mut self, place: &Place) {
        for step in &place.path {
            if let Proj::Index(index) = step {
                self.expr(index);
            }
        }
    }

    /// A value stored at `place`, which changes its variable.
    fn store(&mut self, place: &Place, value: &Expr) {
        self.place(place);
        let carried = self.expr(value);
        self.changed(place.local);
        let whole = place.path.is_empty() && place.ty == value.ty;
        self.bind(place.local, &carried, whole);
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let { local, value } => {
                let carried = self.expr(value);
                self.bind(*local, &carried, true);
            }
            Stmt::Assign { place, value } | Stmt::Push { place, value } => self.store(place, value),
            Stmt::Remove { place, key } => {
                self.place(place);
                self.expr(key);
                self.changed(place.local);
            }
            Stmt::Expr(e) | Stmt::Expect { cond: e, .. } | Stmt::ExpectFails { call: e, .. } => {
                self.expr(e);
            }
            Stmt::Return(value) => {
                if let Some(value) = value {
                    self.expr(value);
                }
                self.state.clear();
            }
            Stmt::Fail(e) => {
                self.expr(e);
                self.state.clear();
            }
            Stmt::Break => {
                let state = std::mem::take(&mut self.state);
                join(&mut self.breaks, &state);
            }
            Stmt::Continue => {
                let state = std::mem::take(&mut self.state);
                join(&mut self.continues, &state);
            }
            Stmt::If { cond, then, otherwise } => {
                self.expr(cond);
                self.branches(vec![then, otherwise]);
            }
            Stmt::While { cond, body } => self.repeat(Some(cond), None, body),
            Stmt::ForList { var, list, body } => {
                let carried = self.expr(list);
                self.repeat(None, Some((*var, &carried)), body);
            }
            Stmt::ForRange { start, end, body, .. } => {
                self.expr(start);
                self.expr(end);
                self.repeat(None, None, body);
            }
            Stmt::MatchUnion { subject, arms } => {
                let carried = self.expr(subject);
                self.arms(&carried, arms, None);
            }
            Stmt::MatchOptional { subject, binding, some, none } => {
                let carried = self.expr(subject);
                if let Some(binding) = binding {
                    self.bind(*binding, &carried, true);
                }
                self.branches(vec![some, none]);
            }
            Stmt::MatchResult { call, ok, success, arms } => {
                let carried = self.expr(call);
                if let Some(ok) = ok {
                    self.bind(*ok, &carried, true);
                }
                self.arms(&carried, arms, Some(success));
            }
            Stmt::MatchLiteral { subject, arms, default } => {
                self.expr(subject);
                self.branches(arms.iter().map(|a| &a.1).chain([default]).collect());
            }
            Stmt::Parallel(tasks) => {
                for task in tasks {
                    let carried = self.expr(&task.value);
                    if let Some(target) = task.target {
                        self.bind(target, &carried, true);
                    }
                }
            }
        }
    }

    /// Looks for uses of stale functions and gives what the value keeps.
    fn expr(&mut self, e: &Expr) -> Carried {
        let mut carried = Carried::new();
        match &e.kind {
            ExprKind::Local { id, .. } => {
                self.used(*id, e.span);
                carried = self.held(*id);
            }
            ExprKind::Closure { captures, .. } => {
                for capture in captures {
                    if let ExprKind::Local { id, .. } = capture.kind {
                        if self.locals[id].mutable {
                            carried.insert((id, e.span.start, e.span.end, e.span.file));
                        }
                        carried.extend(self.expr(capture));
                    }
                }
            }
            // Reading plain data next to a function does not use the function.
            ExprKind::Field { base, .. } if matches!(base.kind, ExprKind::Local { .. }) && !self.holds(&e.ty) => {}
            ExprKind::Builtin { builtin: Builtin::ListLength | Builtin::MapLength, args }
                if args.iter().all(|a| matches!(a.kind, ExprKind::Local { .. })) => {}
            ExprKind::Pop(place) => {
                self.place(place);
                self.used(place.local, e.span);
                carried = self.held(place.local);
                self.changed(place.local);
            }
            ExprKind::Match { stmt, result } => {
                self.stmt(stmt);
                carried = self.held(*result);
            }
            ExprKind::Try { call, on_error } => {
                carried = self.expr(call);
                if let Some(on_error) = on_error {
                    let before = self.state.clone();
                    carried.extend(self.expr(&on_error.error));
                    join(&mut self.state, &before);
                }
            }
            ExprKind::Call { args, .. } => {
                for arg in args {
                    match arg.kind {
                        ExprKind::Ref(id) => self.used(id, arg.span),
                        _ => carried.extend(self.expr(arg)),
                    }
                }
                // A `mutable` argument may keep what the others carry.
                for arg in args {
                    let ExprKind::Ref(id) = arg.kind else { continue };
                    self.changed(id);
                    if self.holds(&self.locals[id].ty) {
                        self.bind(id, &carried, false);
                    }
                }
            }
            ExprKind::Some(inner) | ExprKind::Not(inner) | ExprKind::Negate(inner) => carried = self.expr(inner),
            ExprKind::Guard { value, .. } => carried = self.expr(value),
            ExprKind::Field { base, .. } => carried = self.expr(base),
            ExprKind::Index { base, index } => {
                carried = self.expr(base);
                self.expr(index);
            }
            ExprKind::Concat(items)
            | ExprKind::List(items)
            | ExprKind::Record { fields: items, .. }
            | ExprKind::Variant { fields: items, .. }
            | ExprKind::Builtin { args: items, .. }
            | ExprKind::Native { args: items, .. }
            | ExprKind::Foreign { args: items, .. } => {
                for item in items {
                    carried.extend(self.expr(item));
                }
            }
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    carried.extend(self.expr(key));
                    carried.extend(self.expr(value));
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            ExprKind::Apply { callee, args } => {
                carried = self.expr(callee);
                for arg in args {
                    carried.extend(self.expr(arg));
                }
            }
            ExprKind::Integer(_)
            | ExprKind::Decimal(_)
            | ExprKind::Float(_)
            | ExprKind::Boolean(_)
            | ExprKind::Text(_)
            | ExprKind::None
            | ExprKind::Ref(_)
            | ExprKind::Constant(_) => {}
        }
        // A value with no room for a function takes none along.
        if !carried.is_empty() && !self.holds(&e.ty) {
            carried.clear();
        }
        carried
    }
}
