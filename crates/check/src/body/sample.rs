//! A test with parameters runs its body once for each set of generated values.
use super::FnContext;
use ray_hir::{Block, Builtin, Expr, ExprKind, Stmt, Type};
use ray_source::Diagnostic;
use ray_syntax::ast;

impl FnContext<'_, '_> {
    /// `while next() { with ...; a: A = sample(); ...; body }`, with the
    /// substitutes of the test put in place again for each case.
    pub(super) fn generated(&mut self, module: usize, f: &ast::Function) -> Block {
        let builtin = |builtin, args, ty| Expr {
            kind: ExprKind::Builtin { builtin, args },
            ty,
            fails: None,
            span: f.name_span,
        };
        let provided = f.body.stmts.iter().take_while(|s| matches!(s.kind, ast::StmtKind::With(_))).count();
        let (provided, rest) = f.body.stmts.split_at(provided);
        self.cases = true;
        self.open();
        let Block { stmts: provided, locals: provided_locals } =
            self.block(&ast::Block { stmts: provided.to_vec(), span: f.body.span });
        let mut stmts = provided;
        for param in &f.params {
            let ty = crate::types::resolve(self.env, module, &param.ty);
            if ty != Type::Unknown && !crate::types::readable(self.env, &ty, &mut Vec::new()) {
                let name = self.env.type_name(&ty);
                self.env.report(
                    Diagnostic::error("type", param.span, format!("no values can be generated for `{name}`"))
                        .help("take numbers, texts, lists, maps, records or unions of those"),
                );
            }
            if let Some(default) = &param.default {
                self.env.report(
                    Diagnostic::error("type", default.span, "a generated parameter takes no default value")
                        .help("remove `= value`: the cases are generated for it"),
                );
            }
            let local = self.declare_parameter(&param.name, param.span, ty.clone(), false);
            let name = Expr {
                kind: ExprKind::Text(param.name.clone()),
                ty: Type::Text,
                fails: None,
                span: param.span,
            };
            stmts.push(Stmt::Let { local, value: builtin(Builtin::Sample, vec![name], ty) });
        }
        let body = self.block(&ast::Block { stmts: rest.to_vec(), span: f.body.span });
        stmts.extend(body.stmts);
        let mut locals = self.close();
        locals.extend(provided_locals);
        locals.extend(body.locals);
        let cond = builtin(Builtin::SampleNext, Vec::new(), Type::Boolean);
        Block { stmts: vec![Stmt::While { cond, body: Block { stmts, locals } }], locals: Vec::new() }
    }
}
