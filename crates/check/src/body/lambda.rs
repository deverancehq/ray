//! Function values: anonymous functions, named ones and calls through them.
//!
//! Permissions are charged to the function that writes the value.
use super::context::FnContext;
use super::expr::{node, unknown};
use rose_hir::{Block, Expr, ExprKind, Function, Stmt, Type};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast::{self, StmtKind};

impl FnContext<'_, '_> {
    pub fn lambda(
        &mut self,
        params: &[ast::LambdaParam],
        body: &ast::Block,
        braced: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> Expr {
        let (wanted, result) = match expected {
            Some(Type::Function(p, r)) => (Some(p.clone()), Some((**r).clone())),
            _ => (None, None),
        };
        if wanted.as_ref().is_some_and(|w| w.len() != params.len()) {
            self.error("type", span, format!("this function takes {} parameters", wanted.map_or(0, |w| w.len())));
            return unknown(span);
        }
        let types: Vec<Type> = params
            .iter()
            .enumerate()
            .map(|(i, p)| match (&p.ty, wanted.as_ref().map(|w| w[i].clone())) {
                (Some(written), _) => crate::types::resolve(self.env, self.module, written),
                (None, Some(known)) => known,
                (None, None) => {
                    let name = &p.name;
                    self.env.report(
                        Diagnostic::error("type", p.span, format!("cannot infer the type of `{name}`"))
                            .help(format!("annotate it: `({name}: Type) => ...`")),
                    );
                    Type::Unknown
                }
            })
            .collect();
        let result = result.filter(|r| *r != Type::Unknown);
        // `Unknown` in a braced body: the first `return` decides.
        let ret = result.clone().unwrap_or(if braced { Type::Unknown } else { Type::Unit });

        let saved = self.enter(ret.clone());
        let ids: Vec<_> =
            params.iter().zip(&types).map(|(p, t)| self.declare(&p.name, p.span, t.clone(), false, false)).collect();
        let (mut block, ret) = self.lambda_body(body, braced, result);
        block.locals.extend(self.close());
        let (locals, captures) = self.leave(saved);

        let mut function = Function {
            name: "lambda".into(),
            params: ids.into_iter().chain(captures.iter().map(|c| c.1)).collect(),
            locals,
            ret: ret.clone(),
            fails: None,
            body: block,
            span,
        };
        rose_hir::mark_moves(&mut function);
        let index = self.env.program.functions.len();
        self.env.program.functions.push(function);
        let captures = captures
            .iter()
            .map(|&(outer, _)| {
                let ty = self.local(outer).ty.clone();
                node(ExprKind::Local { id: outer, moved: false }, ty, span)
            })
            .collect();
        node(ExprKind::Closure { function: index, captures }, Type::Function(types, Box::new(ret)), span)
    }

    /// The body and the type it returns.
    fn lambda_body(&mut self, body: &ast::Block, braced: bool, result: Option<Type>) -> (Block, Type) {
        let expression = match body.stmts.first() {
            Some(ast::Stmt { kind: StmtKind::Expr(e), .. }) if !braced => Some(e),
            _ => None,
        };
        let Some(e) = expression else {
            let block = self.block(body);
            let ret = match self.ret.clone() {
                Type::Unknown => Type::Unit,
                known => known,
            };
            if ret != Type::Unit && !super::stmt::diverges(&block) {
                self.error("type", body.span, "this function does not return a value on every path");
            }
            return (block, ret);
        };
        let ret = result.clone();
        let value = self.expr(e, ret.as_ref());
        let ret = ret.unwrap_or_else(|| value.ty.clone());
        let stmt = if ret == Type::Unit { Stmt::Expr(value) } else { Stmt::Return(Some(value)) };
        (Block { stmts: vec![stmt], locals: Vec::new() }, ret)
    }

    /// A named function used as a value.
    pub fn function_value(&mut self, function: usize, name: &str, span: Span) -> Expr {
        let signature = self.env.signatures[function].clone();
        if signature.fails.is_some() {
            self.error("error", span, format!("`{name}` can fail, so it cannot be used as a value"));
        }
        for need in &signature.uses {
            self.require(need.clone(), span);
        }
        let params = signature.params.into_iter().map(|p| p.1).collect();
        let ty = Type::Function(params, Box::new(signature.ret));
        node(ExprKind::Closure { function, captures: Vec::new() }, ty, span)
    }

    pub fn apply(&mut self, callee: Expr, args: &[ast::Arg], span: Span) -> Expr {
        let Type::Function(params, result) = callee.ty.clone() else {
            if callee.ty != Type::Unknown {
                self.error("type", callee.span, "this cannot be called");
            }
            return unknown(span);
        };
        if args.len() != params.len() || args.iter().any(|a| a.name.is_some()) {
            self.error("type", span, format!("pass {} arguments, without names", params.len()));
            return unknown(span);
        }
        let args = args.iter().zip(&params).map(|(a, t)| self.expr(&a.value, Some(t))).collect();
        node(ExprKind::Apply { callee: Box::new(callee), args }, *result, span)
    }
}
