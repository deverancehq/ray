//! Function values: anonymous functions, named ones and calls through them.
//!
//! Permissions are charged to the function that writes the value.
use super::context::FnContext;
use super::expr::{node, unknown};
use ray_hir::{Block, Expr, ExprKind, Function, Stmt, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::{self, StmtKind};

impl FnContext<'_, '_> {
    pub fn lambda(
        &mut self,
        params: &[ast::LambdaParam],
        body: &ast::Block,
        braced: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> Expr {
        let (wanted, result, fails) = match expected {
            Some(Type::Function(p, r, f)) => (Some(p.clone()), Some((**r).clone()), f.as_deref().cloned()),
            _ => (None, None, None),
        };
        // Which error it may fail with: the expected one, or whatever its body
        // propagates when nothing fixes it yet (`Never` until then).
        let error = match (expected, &fails) {
            (Some(Type::Function(..)), None) => None,
            (_, Some(known)) if !crate::generics::unknown_inside(known) => Some(known.clone()),
            _ => Some(Type::Never),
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
                (None, Some(known)) if !crate::generics::unknown_inside(&known) => known,
                (None, _) => {
                    let name = &p.name;
                    self.env.report(
                        Diagnostic::error("type", p.span, format!("cannot infer the type of `{name}`"))
                            .help(format!("annotate it: `({name}: Type) => ...`")),
                    );
                    Type::Unknown
                }
            })
            .collect();
        let result = result.filter(|r| !crate::generics::unknown_inside(r));
        // `Unknown` in a braced body: the first `return` decides.
        let ret = result.clone().unwrap_or(if braced { Type::Unknown } else { Type::Unit });

        let mutable_first = self.chunk_lambda.take_if(|at| *at == span).is_some();
        let saved = self.enter(ret.clone());
        self.fails = error;
        let ids: Vec<_> = params
            .iter()
            .zip(&types)
            .enumerate()
            .map(|(i, (p, t))| match i {
                0 if mutable_first => self.declare_parameter(&p.name, p.span, t.clone(), true),
                _ => self.declare(&p.name, p.span, t.clone(), false, false),
            })
            .collect();
        for (param, ty) in params.iter().zip(&types) {
            if param.ty.is_none() {
                let shown = self.env.type_name(ty);
                if let Some(index) = self.env.indexing() {
                    index.type_hints.push((param.span, shown));
                }
            }
        }
        let (mut block, ret) = self.lambda_body(body, braced, result);
        // A `mutable` parameter is the caller's to release.
        let lent = mutable_first.then(|| ids.first().copied()).flatten();
        block.locals.extend(self.close().into_iter().filter(|&id| Some(id) != lent));
        let fails = self.fails.take().filter(|f| *f != Type::Never);
        let (locals, captures) = self.leave(saved);

        let mut function = Function {
            name: "lambda".into(),
            params: ids.into_iter().chain(captures.iter().map(|c| c.1)).collect(),
            locals,
            ret: ret.clone(),
            fails: fails.clone(),
            body: block,
            span,
        };
        super::capture::check(self.env, &function.locals, &function.body);
        ray_hir::mark_moves(&mut function);
        let index = self.env.program.functions.len();
        self.env.program.functions.push(function);
        if self.env.discard {
            self.env.forget(index);
        }
        if let Some(log) = &mut self.env.log {
            log.lambda(index);
        }
        let captures = captures
            .iter()
            .map(|&(outer, _)| {
                let ty = self.local(outer).ty.clone();
                node(ExprKind::Local { id: outer, moved: false }, ty, span)
            })
            .collect();
        node(
            ExprKind::Closure { function: index, captures },
            Type::Function(types, Box::new(ret), fails.map(Box::new)),
            span,
        )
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
        let symbol = self.env.function_symbols.get(&function).copied();
        let written = Span { start: span.end.saturating_sub(name.len() as u32), ..span };
        self.env.record(written, symbol);
        let mut signature = self.env.signatures[function].clone();
        if signature.substitute {
            let message = format!("`{name}` is a substitute: it is only called in the `with` of a test");
            self.error("substitute", span, message);
            return unknown(span);
        }
        let mut target = function;
        if let Some(generic) = self.env.generics.get(&function).cloned() {
            // The expected function type says which instance is meant.
            let mut bound = Default::default();
            let params = signature.params.iter().map(|p| p.1.clone()).collect();
            let fails = signature.fails.clone().map(Box::new);
            let wanted = Type::Function(params, Box::new(signature.ret.clone()), fails);
            if let Some(expected) = self.hint.clone() {
                crate::generics::unify(self.env, &wanted, &expected, &generic.params, &mut bound);
            }
            let Some(types) = generic.params.iter().map(|p| bound.get(p).cloned()).collect::<Option<Vec<_>>>() else {
                self.error("type", span, format!("cannot infer the types of `{name}`; write `x => {name}(x)`"));
                return unknown(span);
            };
            target = crate::generics::instantiate(self.env, function, &types);
            signature = crate::generics::signature(self.env, function, &types);
        }
        if signature.mutable.contains(&true) {
            let message = format!("`{name}` changes a variable of its caller: it can only be called directly");
            self.error("mutability", span, message);
        }
        for need in &signature.uses {
            self.require(need.clone(), span);
        }
        let params = signature.params.into_iter().map(|p| p.1).collect();
        let ty = Type::Function(params, Box::new(signature.ret), signature.fails.map(Box::new));
        node(ExprKind::Closure { function: target, captures: Vec::new() }, ty, span)
    }

    pub fn apply(&mut self, callee: Expr, args: &[ast::Arg], span: Span) -> Expr {
        let Type::Function(params, result, fails) = callee.ty.clone() else {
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
        let mut call = node(ExprKind::Apply { callee: Box::new(callee), args }, *result, span);
        call.fails = fails.map(|f| *f);
        call
    }
}
