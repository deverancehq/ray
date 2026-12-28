//! Calls of functions and constructors.
use super::context::FnContext;
use super::expr::{node, unknown};
use crate::env::{ModuleRef, Perm};
use crate::types::repr;
use rose_hir::{Builtin, Expr, ExprKind, Type, TypeKind};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast;

impl FnContext<'_, '_> {
    pub fn call(
        &mut self,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Arg],
        expected: Option<&Type>,
        span: Span,
    ) -> Expr {
        let generic_allowed = matches!(&callee.kind, ast::ExprKind::Field { name, .. } if name == "json");
        if !type_args.is_empty() && !generic_allowed {
            self.error("type", span, "solo `json<T>()` lleva parámetros de tipo");
        }
        match &callee.kind {
            ast::ExprKind::Name(name) if self.find(name).is_none() => self.named_call(name, args, expected, span),
            ast::ExprKind::Field { base, name, name_span } => match self.module_prefix(base) {
                Some((_, ModuleRef::Std(module))) => self.std_call(module, name, args, *name_span, span),
                Some((prefix, ModuleRef::User(_))) => {
                    let path = [prefix, name.clone()];
                    self.user_call(&path, args, *name_span, span)
                }
                None => {
                    let receiver = self.expr(base, None);
                    self.method(receiver, name, type_args, args, *name_span, span)
                }
            },
            _ => {
                self.error("type", callee.span, "esto no se puede llamar");
                unknown(span)
            }
        }
    }

    fn named_call(&mut self, name: &str, args: &[ast::Arg], expected: Option<&Type>, span: Span) -> Expr {
        match name {
            "print" => {
                self.require(Perm { name: "console".into(), host: None }, span);
                let values = args
                    .iter()
                    .map(|a| {
                        let v = self.expr(&a.value, None);
                        self.to_text(v)
                    })
                    .collect::<Vec<_>>();
                if values.len() != 1 {
                    self.error("type", span, "`print` recibe un valor");
                }
                node(ExprKind::Builtin { builtin: Builtin::Print, args: values, hosts: Vec::new() }, Type::Unit, span)
            }
            "range" => {
                let params = [("start".to_string(), Type::Integer), ("end".to_string(), Type::Integer)];
                let args = self.arguments("range", &params, args, span, false);
                let ty = Type::List(Box::new(Type::Integer));
                node(ExprKind::Builtin { builtin: Builtin::Range, args, hosts: Vec::new() }, ty, span)
            }
            "Text" | "Integer" | "Decimal" | "Float" => self.conversion(name, args, span),
            "Map" => {
                if !args.is_empty() {
                    self.error("type", span, "`Map()` se crea vacío; añade con `mapa[clave] = valor`");
                }
                match expected {
                    Some(t) if matches!(repr(self.env, t), Type::Map(..)) => node(ExprKind::Map, t.clone(), span),
                    _ => {
                        self.env.report(
                            Diagnostic::error("type", span, "no se puede saber el tipo de `Map()`")
                                .help("anótalo: `mutable m: Map<Text, Integer> = Map()`"),
                        );
                        unknown(span)
                    }
                }
            }
            _ => self.user_call(&[name.to_string()], args, span, span),
        }
    }

    fn conversion(&mut self, target: &str, args: &[ast::Arg], span: Span) -> Expr {
        let [arg] = args else {
            self.error("type", span, format!("`{target}(...)` recibe un valor"));
            return unknown(span);
        };
        let value = self.expr(&arg.value, None);
        let from = repr(self.env, &value.ty);
        let builtin = match (target, &from) {
            ("Text", Type::Text) | ("Integer", Type::Integer) | ("Decimal", Type::Decimal) | ("Float", Type::Float) => None,
            ("Text", _) => Some(Builtin::ToText),
            ("Integer", Type::Float) => Some(Builtin::FloatToInteger),
            ("Integer", Type::Decimal) => Some(Builtin::DecimalToInteger),
            ("Float", Type::Integer) => Some(Builtin::IntegerToFloat),
            ("Float", Type::Decimal) => Some(Builtin::DecimalToFloat),
            ("Decimal", Type::Integer) => Some(Builtin::IntegerToDecimal),
            (_, Type::Unknown) => None,
            _ => {
                let name = self.env.type_name(&value.ty);
                self.env.report(
                    Diagnostic::error("type", span, format!("no hay conversión de `{name}` a `{target}`"))
                        .help("un texto se convierte con `.toInteger()`, `.toDecimal()` o `.toFloat()`"),
                );
                None
            }
        };
        let ty = match target {
            "Text" => Type::Text,
            "Integer" => Type::Integer,
            "Decimal" => Type::Decimal,
            _ => Type::Float,
        };
        match builtin {
            Some(builtin) => node(ExprKind::Builtin { builtin, args: vec![value], hosts: Vec::new() }, ty, span),
            // Same representation: only the nominal type changes.
            None => Expr { ty, ..value },
        }
    }

    /// A function, record, wrapper or variant declared in Rose.
    fn user_call(&mut self, path: &[String], args: &[ast::Arg], name_span: Span, span: Span) -> Expr {
        let shown = path.join(".");
        if let Some(function) = self.env.lookup(self.module, path, |s| &s.functions) {
            let signature = self.env.signatures[function].clone();
            for need in &signature.uses {
                self.require(need.clone(), span);
            }
            let args = self.arguments(&shown, &signature.params, args, span, false);
            let mut call = node(ExprKind::Call { function, args }, signature.ret, span);
            call.fails = signature.fails;
            return call;
        }
        if let Some((ty, variant)) = self.env.lookup(self.module, path, |s| &s.variants) {
            return self.construct_variant(ty, variant, args, span);
        }
        if let Some(id) = self.env.lookup(self.module, path, |s| &s.types) {
            match self.env.program.types[id].kind.clone() {
                TypeKind::Record(fields) => {
                    let params: Vec<_> = fields.into_iter().map(|f| (f.name, f.ty)).collect();
                    let fields = self.arguments(&shown, &params, args, span, true);
                    return node(ExprKind::Record { ty: id, fields }, Type::Named(id), span);
                }
                TypeKind::Newtype(inner) => {
                    let params = [("value".to_string(), inner)];
                    let mut values = self.arguments(&shown, &params, args, span, false);
                    let value = values.pop().unwrap_or_else(|| unknown(span));
                    return Expr { ty: Type::Named(id), span, ..value };
                }
                TypeKind::Union(_) => {
                    self.error("type", name_span, format!("`{shown}` es una unión: construye una de sus variantes"));
                    return unknown(span);
                }
            }
        }
        self.env.report(
            Diagnostic::error("name", name_span, format!("`{shown}` no existe"))
                .help("comprueba el nombre; si es de otro módulo, impórtalo y márcalo `public`"),
        );
        unknown(span)
    }

    pub fn construct_variant(&mut self, ty: usize, variant: usize, args: &[ast::Arg], span: Span) -> Expr {
        let TypeKind::Union(variants) = &self.env.program.types[ty].kind else { return unknown(span) };
        let name = variants[variant].name.clone();
        let params: Vec<_> = variants[variant].fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect();
        let fields = self.arguments(&name, &params, args, span, true);
        node(ExprKind::Variant { ty, variant, fields }, Type::Named(ty), span)
    }

    /// Matches arguments with parameters. Names are required whenever two
    /// parameters share a type.
    pub fn arguments(
        &mut self,
        callee: &str,
        params: &[(String, Type)],
        args: &[ast::Arg],
        span: Span,
        is_data: bool,
    ) -> Vec<Expr> {
        let mut slots: Vec<Option<Expr>> = params.iter().map(|_| None).collect();
        let mut named_seen = false;
        for (position, arg) in args.iter().enumerate() {
            let index = match &arg.name {
                Some(name) => {
                    named_seen = true;
                    params.iter().position(|p| p.0 == *name)
                }
                None if !named_seen => (position < params.len()).then_some(position),
                None => None,
            };
            let Some(index) = index else {
                let what = if is_data { "campo" } else { "parámetro" };
                let names = params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ");
                self.env.report(
                    Diagnostic::error("type", arg.value.span, format!("`{callee}` no tiene ese {what}"))
                        .help(format!("son: ({names}); los posicionales van antes que los nombrados")),
                );
                continue;
            };
            let (name, ty) = &params[index];
            // `start, end` and `from, to` read in only one order.
            let conventional = matches!(params.first().map(|p| p.0.as_str()), Some("start" | "from" | "minimum"));
            let shared = !conventional && params.iter().filter(|p| p.1 == *ty).count() > 1;
            if arg.name.is_none() && shared {
                self.env.report(
                    Diagnostic::error("name", arg.value.span, format!("nombra el argumento `{name}`"))
                        .help("dos parámetros comparten tipo")
                        .fix(Span { end: arg.value.span.start, ..arg.value.span }, format!("{name}: ")),
                );
            }
            if slots[index].is_some() {
                self.error("type", arg.value.span, format!("`{name}` se pasa dos veces"));
            }
            slots[index] = Some(self.expr(&arg.value, Some(ty)));
        }
        let missing: Vec<&str> = params.iter().zip(&slots).filter(|(_, s)| s.is_none()).map(|(p, _)| p.0.as_str()).collect();
        if !missing.is_empty() {
            self.error("type", span, format!("a `{callee}` le falta: {}", missing.join(", ")));
        }
        slots.into_iter().map(|s| s.unwrap_or_else(|| unknown(span))).collect()
    }
}
