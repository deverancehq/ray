//! Top-level constants. Their value is checked where it is used, seeing only
//! what its own module declares.
use super::context::FnContext;
use super::expr::unknown;
use crate::types;
use ray_hir::{Block, Builtin, Expr, ExprKind, Function, Stmt, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast;

impl FnContext<'_, '_> {
    pub fn constant(&mut self, id: usize, used_at: Span) -> Expr {
        let constant = self.env.constants[id];
        if self.env.expanding.contains(&id) {
            self.error("type", constant.name_span, "this constant is defined with itself");
            return unknown(used_at);
        }
        self.env.expanding.push(id);
        let mut value = self.isolated(constant.module, |ctx| {
            let annotated = constant.ty.map(|t| types::resolve(ctx.env, constant.module, t));
            ctx.expr(constant.value, annotated.as_ref())
        });
        self.env.expanding.pop();
        if !plain(&value) {
            self.env.report(
                Diagnostic::error("type", constant.value.span, "a constant is a plain value")
                    .help("literals, records, variants, other constants and operators; no calls"),
            );
            return unknown(used_at);
        }
        value.span = used_at;
        // A list, a map or a record is allocated: build it once, not at each use.
        let holds_references = matches!(
            types::repr(self.env, &value.ty),
            Type::List(_) | Type::Map(..) | Type::Optional(_) | Type::Named(_)
        );
        if !holds_references {
            return value;
        }
        let function = match self.env.constant_functions.get(&id) {
            Some(&function) => function,
            None => {
                let function = self.env.program.functions.len();
                let ty = value.ty.clone();
                let mut built = Function {
                    name: "constant".into(),
                    params: Vec::new(),
                    locals: Vec::new(),
                    ret: ty.clone(),
                    fails: None,
                    body: Block { stmts: vec![Stmt::Return(Some(value))], locals: Vec::new() },
                    span: constant.value.span,
                };
                ray_hir::mark_moves(&mut built);
                self.env.program.functions.push(built);
                self.env.constant_functions.insert(id, function);
                function
            }
        };
        let ty = self.env.program.functions[function].ret.clone();
        Expr { kind: ExprKind::Constant(function), ty, fails: None, span: used_at }
    }
}

impl FnContext<'_, '_> {
    /// The default of a parameter: a plain value, read in the module of its
    /// function.
    pub fn default_value(&mut self, module: usize, value: &ast::Expr, ty: &Type, used_at: Span) -> Expr {
        if self.env.defaulting >= 32 {
            self.error("type", value.span, "this default is defined with itself");
            return unknown(used_at);
        }
        self.env.defaulting += 1;
        let mut checked = self.isolated(module, |ctx| ctx.expr(value, Some(ty)));
        self.env.defaulting -= 1;
        if !plain(&checked) {
            self.env.report(
                Diagnostic::error("type", value.span, "a default is a plain value")
                    .help("literals, records, variants, constants, lambdas and operators; no calls"),
            );
            return unknown(used_at);
        }
        checked.span = used_at;
        checked
    }
}

/// Whether evaluating it needs no function and touches nothing.
fn plain(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Integer(_)
        | ExprKind::Decimal(_)
        | ExprKind::Float(_)
        | ExprKind::Boolean(_)
        | ExprKind::Text(_)
        | ExprKind::None
        | ExprKind::Constant(_)
        // Making a function runs nothing, and it has no locals to capture.
        | ExprKind::Closure { .. } => true,
        ExprKind::Some(a) | ExprKind::Not(a) | ExprKind::Negate(a) => plain(a),
        ExprKind::Binary { left, right, .. } => plain(left) && plain(right),
        ExprKind::Concat(items)
        | ExprKind::List(items)
        | ExprKind::Record { fields: items, .. }
        | ExprKind::Variant { fields: items, .. } => items.iter().all(plain),
        ExprKind::Map(entries) => entries.iter().all(|(k, v)| plain(k) && plain(v)),
        // What interpolation and `Decimal(x)` produce; nothing that does things.
        ExprKind::Builtin { builtin, args, .. } => {
            use Builtin as B;
            matches!(
                builtin,
                B::ToText
                    | B::IntegerToFloat
                    | B::IntegerToDecimal
                    | B::FloatToInteger
                    | B::DecimalToInteger
                    | B::DecimalToFloat
            ) && args.iter().all(plain)
        }
        _ => false,
    }
}
