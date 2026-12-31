//! Static copy sites: reads that keep the original owner and retain a reference.
use crate::{heap, type_name, Block, Expr, ExprKind, Function, Place, Program, Stmt, UnionArm};
use ray_source::Span;

#[derive(Clone, Debug)]
pub struct CopySite {
    pub function: String,
    pub span: Span,
    pub ty: String,
    pub reason: &'static str,
}

/// Every place where a heap value is copied instead of moved.
pub fn copies(program: &Program) -> Vec<CopySite> {
    let mut out = Vec::new();
    for function in &program.functions {
        walk_block(program, function, &function.body, &mut out);
    }
    out.sort_by_key(|c| (c.span.file, c.span.start));
    out
}

fn walk_block(program: &Program, function: &Function, block: &Block, out: &mut Vec<CopySite>) {
    for stmt in &block.stmts {
        walk_stmt(program, function, stmt, out);
    }
}

fn walk_place(program: &Program, function: &Function, place: &Place, out: &mut Vec<CopySite>) {
    for projected in &place.path {
        if let crate::Proj::Index(expr) = projected {
            walk_expr(program, function, expr, out);
        }
    }
}

fn walk_arms(program: &Program, function: &Function, arms: &[UnionArm], out: &mut Vec<CopySite>) {
    for arm in arms {
        walk_block(program, function, &arm.body, out);
    }
}

fn walk_stmt(program: &Program, function: &Function, stmt: &Stmt, out: &mut Vec<CopySite>) {
    match stmt {
        Stmt::Let { value, .. } | Stmt::Expr(value) | Stmt::Fail(value) => walk_expr(program, function, value, out),
        Stmt::Assign { place, value } => {
            walk_place(program, function, place, out);
            walk_expr(program, function, value, out);
        }
        Stmt::Push { place, value } => {
            walk_place(program, function, place, out);
            walk_expr(program, function, value, out);
        }
        Stmt::Remove { place, key } => {
            walk_place(program, function, place, out);
            walk_expr(program, function, key, out);
        }
        Stmt::Return(value) => {
            if let Some(value) = value {
                walk_expr(program, function, value, out);
            }
        }
        Stmt::If { cond, then, otherwise } => {
            walk_expr(program, function, cond, out);
            walk_block(program, function, then, out);
            walk_block(program, function, otherwise, out);
        }
        Stmt::While { cond, body } => {
            walk_expr(program, function, cond, out);
            walk_block(program, function, body, out);
        }
        Stmt::ForList { list, body, .. } => {
            walk_expr(program, function, list, out);
            walk_block(program, function, body, out);
        }
        Stmt::ForRange { start, end, body, .. } => {
            walk_expr(program, function, start, out);
            walk_expr(program, function, end, out);
            walk_block(program, function, body, out);
        }
        Stmt::Break | Stmt::Continue => {}
        Stmt::MatchUnion { subject, arms } => {
            walk_expr(program, function, subject, out);
            walk_arms(program, function, arms, out);
        }
        Stmt::MatchOptional { subject, some, none, .. } => {
            walk_expr(program, function, subject, out);
            walk_block(program, function, some, out);
            walk_block(program, function, none, out);
        }
        Stmt::MatchResult { call, success, arms, .. } => {
            walk_expr(program, function, call, out);
            walk_block(program, function, success, out);
            walk_arms(program, function, arms, out);
        }
        Stmt::MatchLiteral { subject, arms, default } => {
            walk_expr(program, function, subject, out);
            for (value, body) in arms {
                walk_expr(program, function, value, out);
                walk_block(program, function, body, out);
            }
            walk_block(program, function, default, out);
        }
        Stmt::Parallel(tasks) => {
            for task in tasks {
                walk_expr(program, function, &task.value, out);
            }
        }
        Stmt::Expect { cond, .. } | Stmt::ExpectFails { call: cond, .. } => {
            walk_expr(program, function, cond, out);
        }
    }
}

fn walk_expr(program: &Program, function: &Function, expr: &Expr, out: &mut Vec<CopySite>) {
    match &expr.kind {
        ExprKind::Local { id, moved } => {
            if !moved {
                if let Some(local) = function.locals.get(*id) {
                    if heap(program, &local.ty) {
                        out.push(CopySite {
                            function: function.name.clone(),
                            span: expr.span,
                            ty: type_name(program, &local.ty),
                            reason: "still used later, so the value is retained instead of moved",
                        });
                    }
                }
            }
        }
        ExprKind::Field { base, .. } => {
            walk_expr(program, function, base, out);
            if heap(program, &expr.ty) {
                out.push(CopySite {
                    function: function.name.clone(),
                    span: expr.span,
                    ty: type_name(program, &expr.ty),
                    reason: "field read keeps a reference of its own",
                });
            }
        }
        ExprKind::Index { base, index } => {
            walk_expr(program, function, base, out);
            walk_expr(program, function, index, out);
            if heap(program, &expr.ty) {
                out.push(CopySite {
                    function: function.name.clone(),
                    span: expr.span,
                    ty: type_name(program, &expr.ty),
                    reason: "indexed read keeps a reference of its own",
                });
            }
        }
        ExprKind::Some(inner)
        | ExprKind::Not(inner)
        | ExprKind::Negate(inner)
        | ExprKind::Guard { value: inner, .. } => walk_expr(program, function, inner, out),
        ExprKind::Pop(place) => walk_place(program, function, place, out),
        ExprKind::Concat(items)
        | ExprKind::List(items)
        | ExprKind::Record { fields: items, .. }
        | ExprKind::Variant { fields: items, .. } => {
            for item in items {
                walk_expr(program, function, item, out);
            }
        }
        ExprKind::Map(entries) => {
            for (key, value) in entries {
                walk_expr(program, function, key, out);
                walk_expr(program, function, value, out);
            }
        }
        ExprKind::Call { args, .. }
        | ExprKind::Builtin { args, .. }
        | ExprKind::Native { args, .. }
        | ExprKind::Foreign { args, .. } => {
            for arg in args {
                walk_expr(program, function, arg, out);
            }
        }
        ExprKind::Apply { callee, args } => {
            walk_expr(program, function, callee, out);
            for arg in args {
                walk_expr(program, function, arg, out);
            }
        }
        ExprKind::Binary { left, right, .. } => {
            walk_expr(program, function, left, out);
            walk_expr(program, function, right, out);
        }
        ExprKind::Try { call, on_error } => {
            walk_expr(program, function, call, out);
            if let Some(handler) = on_error {
                walk_expr(program, function, &handler.error, out);
            }
        }
        ExprKind::Match { stmt, .. } => walk_stmt(program, function, stmt, out),
        ExprKind::Closure { captures, .. } => {
            for capture in captures {
                walk_expr(program, function, capture, out);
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
}
