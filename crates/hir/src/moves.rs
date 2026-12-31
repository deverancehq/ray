//! Last-use analysis: a backward pass that marks reads which may steal
//! the value, so that collections with one owner are mutated in place.
//! It is conservative inside loops.
use crate::{Block, Expr, ExprKind, Function, LocalId, Place, Proj, Stmt, UnionArm};
use std::collections::HashSet;
use std::rc::Rc;

#[derive(Clone)]
struct Live {
    read: HashSet<LocalId>,
    pinned: Rc<HashSet<LocalId>>,
}

impl Live {
    /// Whether this is the last use, which may take the value.
    fn insert(&mut self, id: LocalId) -> bool {
        self.read.insert(id) && !self.pinned.contains(&id)
    }
}

impl std::ops::Deref for Live {
    type Target = HashSet<LocalId>;
    fn deref(&self) -> &Self::Target {
        &self.read
    }
}

impl std::ops::DerefMut for Live {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.read
    }
}

pub fn mark_moves(function: &mut Function) {
    let pinned = function.locals.iter().enumerate().filter(|(_, l)| l.pinned).map(|(id, _)| id).collect();
    block(&mut function.body, &mut Live { read: HashSet::new(), pinned: Rc::new(pinned) });
}

fn block(b: &mut Block, live: &mut Live) {
    for s in b.stmts.iter_mut().rev() {
        stmt(s, live);
    }
}

fn branches<'a>(blocks: impl IntoIterator<Item = &'a mut Block>, live: &mut Live) {
    let after = live.clone();
    for b in blocks {
        let mut l = after.clone();
        block(b, &mut l);
        live.extend(l.read);
    }
}

fn place(p: &mut Place, live: &mut Live) {
    live.insert(p.local);
    for proj in p.path.iter_mut().rev() {
        if let Proj::Index(e) = proj {
            expr(e, live);
        }
    }
}

/// Every local read anywhere in the loop stays live throughout it.
fn loop_body(body: &mut Block, live: &mut Live) {
    let mut probe = body.clone();
    let mut reads = live.clone();
    block(&mut probe, &mut reads);
    live.extend(reads.read);
    let mut inside = live.clone();
    block(body, &mut inside);
}

fn arms(arms: &mut [UnionArm], live: &mut Live) {
    branches(arms.iter_mut().map(|a| &mut a.body), live);
}

fn stmt(s: &mut Stmt, live: &mut Live) {
    match s {
        Stmt::Let { local, value } => {
            live.remove(local);
            expr(value, live);
        }
        Stmt::Assign { place: p, value } => {
            if p.path.is_empty() {
                // If the value can jump away, the old one must survive.
                if !can_jump(value) {
                    live.remove(&p.local);
                }
            } else {
                place(p, live);
            }
            expr(value, live);
        }
        Stmt::Push { place: p, value } => {
            place(p, live);
            expr(value, live);
        }
        Stmt::Remove { place: p, key } => {
            place(p, live);
            expr(key, live);
        }
        Stmt::Expr(e) | Stmt::Fail(e) | Stmt::Expect { cond: e, .. } | Stmt::ExpectFails { call: e, .. } => {
            expr(e, live)
        }
        Stmt::Return(e) => {
            live.clear();
            if let Some(e) = e {
                expr(e, live);
            }
        }
        Stmt::If { cond, then, otherwise } => {
            branches([then, otherwise], live);
            expr(cond, live);
        }
        Stmt::While { cond, body } => {
            let mut c = cond.clone();
            expr(&mut c, live);
            loop_body(body, live);
        }
        Stmt::ForList { list, body, .. } => {
            loop_body(body, live);
            expr(list, live);
        }
        Stmt::ForRange { start, end, body, .. } => {
            loop_body(body, live);
            expr(end, live);
            expr(start, live);
        }
        Stmt::Break | Stmt::Continue => {}
        Stmt::MatchUnion { subject, arms: a } => {
            arms(a, live);
            expr(subject, live);
        }
        Stmt::MatchOptional { subject, some, none, .. } => {
            branches([some, none], live);
            expr(subject, live);
        }
        Stmt::MatchResult { call, success, arms: a, .. } => {
            let mut blocks: Vec<&mut Block> = a.iter_mut().map(|a| &mut a.body).collect();
            blocks.push(success);
            branches(blocks, live);
            expr(call, live);
        }
        Stmt::MatchLiteral { subject, arms: a, default } => {
            let mut blocks: Vec<&mut Block> = a.iter_mut().map(|a| &mut a.1).collect();
            blocks.push(default);
            branches(blocks, live);
            expr(subject, live);
        }
        // Tasks run concurrently: they only copy.
        Stmt::Parallel(tasks) => {
            for t in tasks {
                if let Some(target) = t.target {
                    live.remove(&target);
                }
                let mut probe = t.value.clone();
                expr(&mut probe, live);
            }
        }
    }
}

/// Visits reads in reverse evaluation order.
fn expr(e: &mut Expr, live: &mut Live) {
    match &mut e.kind {
        ExprKind::Local { id, moved } => *moved = live.insert(*id),
        ExprKind::Guard { value, .. } => expr(value, live),
        ExprKind::Ref(id) => {
            live.insert(*id);
        }
        ExprKind::Integer(_)
        | ExprKind::Decimal(_)
        | ExprKind::Float(_)
        | ExprKind::Boolean(_)
        | ExprKind::Text(_)
        | ExprKind::None
        | ExprKind::Constant(_) => {}
        ExprKind::Pop(p) => place(p, live),
        ExprKind::Map(entries) => {
            for (key, value) in entries.iter_mut().rev() {
                expr(value, live);
                expr(key, live);
            }
        }
        ExprKind::Some(a) | ExprKind::Not(a) | ExprKind::Negate(a) => expr(a, live),
        // Field reads borrow the base: never move it.
        ExprKind::Field { base, .. } => borrow(base, live),
        // The index is evaluated first, so the borrowed base stays alive.
        ExprKind::Index { base, index } => {
            borrow(base, live);
            expr(index, live);
        }
        ExprKind::Concat(items)
        | ExprKind::List(items)
        | ExprKind::Call { args: items, .. }
        | ExprKind::Builtin { args: items, .. }
        | ExprKind::Native { args: items, .. }
        | ExprKind::Foreign { args: items, .. }
        | ExprKind::Record { fields: items, .. }
        | ExprKind::Variant { fields: items, .. } => {
            for i in items.iter_mut().rev() {
                expr(i, live);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            expr(right, live);
            expr(left, live);
        }
        ExprKind::Match { stmt: s, .. } => stmt(s, live),
        ExprKind::Closure { captures, .. } => {
            for c in captures.iter_mut().rev() {
                expr(c, live);
            }
        }
        ExprKind::Apply { callee, args } => {
            for a in args.iter_mut().rev() {
                expr(a, live);
            }
            expr(callee, live);
        }
        ExprKind::Try { call, on_error } => {
            if let Some(h) = on_error {
                expr(&mut h.error, live);
            }
            expr(call, live);
        }
    }
}

fn borrow(e: &mut Expr, live: &mut Live) {
    match &mut e.kind {
        ExprKind::Local { id, moved } => {
            *moved = false;
            live.insert(*id);
        }
        _ => expr(e, live),
    }
}

/// Whether evaluating `e` may `break` or `continue` out of it.
fn can_jump(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Match { .. } => true,
        ExprKind::Apply { callee, args } => can_jump(callee) || args.iter().any(can_jump),
        ExprKind::Some(a) | ExprKind::Not(a) | ExprKind::Negate(a) | ExprKind::Field { base: a, .. } => can_jump(a),
        ExprKind::Index { base, index } => can_jump(base) || can_jump(index),
        ExprKind::Concat(items)
        | ExprKind::List(items)
        | ExprKind::Call { args: items, .. }
        | ExprKind::Builtin { args: items, .. }
        | ExprKind::Native { args: items, .. }
        | ExprKind::Foreign { args: items, .. }
        | ExprKind::Record { fields: items, .. }
        | ExprKind::Variant { fields: items, .. } => items.iter().any(can_jump),
        ExprKind::Binary { left, right, .. } => can_jump(left) || can_jump(right),
        ExprKind::Map(entries) => entries.iter().any(|(k, v)| can_jump(k) || can_jump(v)),
        ExprKind::Try { call, on_error } => can_jump(call) || on_error.as_ref().is_some_and(|h| can_jump(&h.error)),
        _ => false,
    }
}
