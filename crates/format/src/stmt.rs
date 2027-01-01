use crate::printer::Printer;
use ray_syntax::ast::*;

impl Printer<'_> {
    pub fn block(&mut self, block: &Block) {
        // The substitutes of a test are written in its header.
        let stmts: Vec<&Stmt> = block.stmts.iter().filter(|s| !matches!(s.kind, StmtKind::With(_))).collect();
        if stmts.is_empty() && !self.has_comments_before(block.span.end) {
            self.push("{}");
            return;
        }
        self.push("{");
        self.indent += 1;
        for stmt in stmts {
            self.start_line(stmt.span.start);
            self.stmt(stmt);
            self.end_line(stmt.span.end);
        }
        self.newline();
        // Comments left before the closing brace.
        self.flush(block.span.end);
        self.indent -= 1;
        self.newline();
        self.push("}");
    }

    pub(crate) fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Declare { mutable, name, ty, value, .. } => {
                if *mutable {
                    self.push("mutable ");
                }
                self.push(name);
                if let Some(ty) = ty {
                    self.push(": ");
                    self.type_expr(ty);
                }
                self.push(" = ");
                self.expr(value);
            }
            StmtKind::Assign { target, value } => {
                self.expr(target);
                self.push(" = ");
                self.expr(value);
            }
            StmtKind::Expr(e) => self.expr(e),
            StmtKind::Return(value) => {
                self.push("return");
                if let Some(value) = value {
                    self.push(" ");
                    self.expr(value);
                }
            }
            StmtKind::Fail(e) => {
                self.push("fail ");
                self.expr(e);
            }
            StmtKind::If { cond, then, otherwise } => {
                self.push("if ");
                self.expr(cond);
                self.push(" ");
                self.block(then);
                if let Some(otherwise) = otherwise {
                    self.push(" else ");
                    self.stmt(otherwise);
                }
            }
            StmtKind::Block(block) => self.block(block),
            StmtKind::For { name, value, iterable, body, .. } => {
                self.push(&format!("for {name}"));
                if let Some((value, _)) = value {
                    self.push(&format!(", {value}"));
                }
                self.push(" in ");
                self.expr(iterable);
                self.push(" ");
                self.block(body);
            }
            StmtKind::While { cond, body } => {
                self.push("while ");
                self.expr(cond);
                self.push(" ");
                self.block(body);
            }
            StmtKind::Break => self.push("break"),
            StmtKind::Continue => self.push("continue"),
            StmtKind::Match { subject, arms } => self.match_block(subject, arms, stmt.span.end),
            StmtKind::With(value) => self.expr(value),
            StmtKind::Parallel(block) => {
                self.push("parallel ");
                self.block(block);
            }
            StmtKind::Expect { expr, fails } => {
                self.push("expect ");
                self.expr(expr);
                if let Some((variant, _)) = fails {
                    self.push(&format!(" fails {variant}"));
                }
            }
        }
    }

    pub fn match_block(&mut self, subject: &Expr, arms: &[Arm], end: u32) {
        self.push("match ");
        self.expr(subject);
        self.push(" {");
        self.indent += 1;
        for arm in arms {
            self.start_line(arm.pattern.span.start);
            self.pattern(&arm.pattern);
            self.push(" => ");
            if arm.braced {
                self.block(&arm.body);
            } else if let Some(body) = arm.body.stmts.first() {
                self.stmt(body);
            }
            self.end_line(arm.body.span.end);
        }
        self.newline();
        self.flush(end);
        self.indent -= 1;
        self.newline();
        self.push("}");
    }

    fn pattern(&mut self, pattern: &Pattern) {
        match &pattern.kind {
            PatternKind::Wildcard => self.push("_"),
            PatternKind::None => self.push("none"),
            PatternKind::Typed { name, ty } => {
                self.push(&format!("{name}: "));
                self.type_expr(ty);
            }
            PatternKind::Variant { path, bindings } => {
                self.push(&path.join("."));
                if !bindings.is_empty() {
                    self.list(("(", ")"), bindings, false, |b| b.1, |p, b| p.push(&b.0));
                }
            }
            PatternKind::Literal(e) => self.expr(e),
        }
    }
}
