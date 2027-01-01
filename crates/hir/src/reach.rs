//! Functions reachable from the program entry points.
use crate::{Block, Function, Program};
use std::collections::VecDeque;

/// Named by a body that runs tasks. No function has this number.
const TASKS: usize = usize::MAX;

/// The same walk, to read the function ids or to change them.
macro_rules! walk {
    ($module:ident, [$($mutable:tt)?], $iterate:ident) => {
        mod $module {
            use super::TASKS;
            use crate::{Block, Builtin, Expr, ExprKind, Place, Stmt, UnionArm};

            macro_rules! refer {
                ($t:ty) => {
                    &$($mutable)? $t
                };
            }
            macro_rules! borrow {
                ($e:expr) => {
                    &$($mutable)? $e
                };
            }
            macro_rules! iterate {
                ($e:expr) => {
                    $e.$iterate()
                };
            }

            fn visit_expr(expr: refer!(Expr), out: &mut dyn FnMut(refer!(usize))) {
                match borrow!(expr.kind) {
                    ExprKind::Call { function, args } => {
                        out(function);
                        for arg in args {
                            visit_expr(arg, out);
                        }
                    }
                    ExprKind::Closure { function, captures } => {
                        out(function);
                        for capture in captures {
                            visit_expr(capture, out);
                        }
                    }
                    ExprKind::Constant(function) => out(function),
                    ExprKind::Builtin { builtin: Builtin::ListParallelMap, args } => {
                        out(borrow!({ TASKS }));
                        for arg in args {
                            visit_expr(arg, out);
                        }
                    }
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
                            visit_expr(borrow!(handler.error), out);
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

            fn visit_place(place: refer!(Place), out: &mut dyn FnMut(refer!(usize))) {
                for projection in iterate!(place.path) {
                    if let crate::Proj::Index(expr) = projection {
                        visit_expr(expr, out);
                    }
                }
            }

            pub fn visit_block(block: refer!(Block), out: &mut dyn FnMut(refer!(usize))) {
                for stmt in iterate!(block.stmts) {
                    visit_stmt(stmt, out);
                }
            }

            fn visit_arms(arms: refer!([UnionArm]), out: &mut dyn FnMut(refer!(usize))) {
                for arm in iterate!(*arms) {
                    visit_block(borrow!(arm.body), out);
                }
            }

            fn visit_stmt(stmt: refer!(Stmt), out: &mut dyn FnMut(refer!(usize))) {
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
                        out(borrow!({ TASKS }));
                        for task in tasks {
                            visit_expr(borrow!(task.value), out);
                        }
                    }
                    Stmt::Expect { cond, .. } | Stmt::ExpectFails { call: cond, .. } => visit_expr(cond, out),
                }
            }
        }
    };
}

walk!(read, [], iter);
walk!(write, [mut], iter_mut);

/// Rewrites the id of every function the body names.
pub fn renumber(body: &mut Block, change: impl Fn(usize) -> usize) {
    write::visit_block(body, &mut |id| {
        if *id != TASKS {
            *id = change(*id);
        }
    });
}

fn collect(function: &Function, out: &mut Vec<usize>) {
    read::visit_block(&function.body, &mut |id| out.push(*id));
}

/// Whether the body of `function`, which is number `id`, names itself.
pub fn calls_itself(function: &Function, id: usize) -> bool {
    let mut found = Vec::new();
    collect(function, &mut found);
    found.contains(&id)
}

/// Whether the body of `function` has a `parallel` or a `parallelMap`.
pub fn runs_tasks(function: &Function) -> bool {
    let mut found = Vec::new();
    collect(function, &mut found);
    found.contains(&TASKS)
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
