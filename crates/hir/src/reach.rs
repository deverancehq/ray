//! Functions reachable from the program entry points.
use crate::{Block, Expr, ExprKind, Function, Place, Program, Stmt, UnionArm};
use std::collections::VecDeque;

fn visit_expr(expr: &Expr, out: &mut Vec<usize>) {
    match &expr.kind {
        ExprKind::Call { function, args } => {
            out.push(*function);
            for arg in args {
                visit_expr(arg, out);
            }
        }
        ExprKind::Closure { function, captures } => {
            out.push(*function);
            for capture in captures {
                visit_expr(capture, out);
            }
        }
        ExprKind::Constant(function) => out.push(*function),
        ExprKind::Some(inner)
        | ExprKind::Not(inner)
        | ExprKind::Negate(inner)
        | ExprKind::Guard { value: inner, .. } => visit_expr(inner, out),
        ExprKind::Pop(place) => visit_place(place, out),
        ExprKind::Field { base, .. } => visit_expr(base, out),
        ExprKind::Index { base, index } => {
            visit_expr(base, out);
            visit_expr(index, out);
        }
        ExprKind::Concat(items)
        | ExprKind::List(items)
        | ExprKind::Record { fields: items, .. }
        | ExprKind::Variant { fields: items, .. }
        | ExprKind::Builtin { args: items, .. }
        | ExprKind::Native { args: items, .. }
        | ExprKind::Foreign { args: items, .. } => {
            for item in items {
                visit_expr(item, out);
            }
        }
        ExprKind::Map(entries) => {
            for (key, value) in entries {
                visit_expr(key, out);
                visit_expr(value, out);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            visit_expr(left, out);
            visit_expr(right, out);
        }
        ExprKind::Try { call, on_error } => {
            visit_expr(call, out);
            if let Some(handler) = on_error {
                visit_expr(&handler.error, out);
            }
        }
        ExprKind::Match { stmt, .. } => visit_stmt(stmt, out),
        ExprKind::Apply { callee, args } => {
            visit_expr(callee, out);
            for arg in args {
                visit_expr(arg, out);
            }
        }
        ExprKind::Integer(_)
        | ExprKind::Decimal(_)
        | ExprKind::Float(_)
        | ExprKind::Boolean(_)
        | ExprKind::Text(_)
        | ExprKind::None
        | ExprKind::Local { .. }
        | ExprKind::Ref(_) => {}
    }
}

fn visit_place(place: &Place, out: &mut Vec<usize>) {
    for projection in &place.path {
        if let crate::Proj::Index(expr) = projection {
            visit_expr(expr, out);
        }
    }
}

fn visit_block(block: &Block, out: &mut Vec<usize>) {
    for stmt in &block.stmts {
        visit_stmt(stmt, out);
    }
}

fn visit_arms(arms: &[UnionArm], out: &mut Vec<usize>) {
    for arm in arms {
        visit_block(&arm.body, out);
    }
}

fn visit_stmt(stmt: &Stmt, out: &mut Vec<usize>) {
    match stmt {
        Stmt::Let { value, .. } | Stmt::Expr(value) | Stmt::Fail(value) => visit_expr(value, out),
        Stmt::Assign { place, value } => {
            visit_place(place, out);
            visit_expr(value, out);
        }
        Stmt::Push { place, value } => {
            visit_place(place, out);
            visit_expr(value, out);
        }
        Stmt::Remove { place, key } => {
            visit_place(place, out);
            visit_expr(key, out);
        }
        Stmt::Return(value) => {
            if let Some(value) = value {
                visit_expr(value, out);
            }
        }
        Stmt::If { cond, then, otherwise } => {
            visit_expr(cond, out);
            visit_block(then, out);
            visit_block(otherwise, out);
        }
        Stmt::While { cond, body } => {
            visit_expr(cond, out);
            visit_block(body, out);
        }
        Stmt::ForList { list, body, .. } => {
            visit_expr(list, out);
            visit_block(body, out);
        }
        Stmt::ForRange { start, end, body, .. } => {
            visit_expr(start, out);
            visit_expr(end, out);
            visit_block(body, out);
        }
        Stmt::Break | Stmt::Continue => {}
        Stmt::MatchUnion { subject, arms } => {
            visit_expr(subject, out);
            visit_arms(arms, out);
        }
        Stmt::MatchOptional { subject, some, none, .. } => {
            visit_expr(subject, out);
            visit_block(some, out);
            visit_block(none, out);
        }
        Stmt::MatchResult { call, success, arms, .. } => {
            visit_expr(call, out);
            visit_block(success, out);
            visit_arms(arms, out);
        }
        Stmt::MatchLiteral { subject, arms, default } => {
            visit_expr(subject, out);
            for (value, body) in arms {
                visit_expr(value, out);
                visit_block(body, out);
            }
            visit_block(default, out);
        }
        Stmt::Parallel(tasks) => {
            for task in tasks {
                visit_expr(&task.value, out);
            }
        }
        Stmt::Expect { cond, .. } | Stmt::ExpectFails { call: cond, .. } => visit_expr(cond, out),
    }
}

fn collect(function: &Function, out: &mut Vec<usize>) {
    visit_block(&function.body, out);
}

/// Marks every function reachable from `roots` through calls, closures and constants.
pub fn reachable(program: &Program, roots: &[usize]) -> Vec<bool> {
    let mut seen = vec![false; program.functions.len()];
    let mut queue: VecDeque<usize> = VecDeque::new();
    for &root in roots {
        if root < seen.len() && !seen[root] {
            seen[root] = true;
            queue.push_back(root);
        }
    }
    let mut found = Vec::new();
    while let Some(index) = queue.pop_front() {
        found.clear();
        collect(&program.functions[index], &mut found);
        for &callee in &found {
            if callee < seen.len() && !seen[callee] {
                seen[callee] = true;
                queue.push_back(callee);
            }
        }
    }
    seen
}
