//! Expressions and implicit conversions.
use super::context::FnContext;
use crate::env::ModuleRef;
use crate::index::{SymbolKind, CURSOR};
use crate::refine::Value;
use crate::types::repr;
use ray_hir::{Builtin, Expr, ExprKind, OnError, Type, TypeKind};
use ray_source::{Diagnostic, Remedy, Span};
use ray_syntax::ast;

pub fn node(kind: ExprKind, ty: Type, span: Span) -> Expr {
    Expr { kind, ty, fails: None, span }
}

pub fn unknown(span: Span) -> Expr {
    node(ExprKind::None, Type::Unknown, span)
}

impl FnContext<'_, '_> {
    pub fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.env.report(Diagnostic::error(code, span, message));
    }

    /// An expression that cannot fail, converted to `expected` when given.
    pub fn expr(&mut self, e: &ast::Expr, expected: Option<&Type>) -> Expr {
        let value = self.expr_raw(e, expected);
        if value.fails.is_some() {
            let ty = value.fails.clone().map_or_else(String::new, |t| self.env.type_name(&t));
            let mut d = Diagnostic::error("error", e.span, "this call can fail")
                .label(format!("can fail with `{ty}`"))
                .note("errors are never ignored silently");
            d = if self.fails.is_some() {
                d.help("propagate it with `try`, or handle it with `match`")
                    .fix(Span { end: e.span.start, ..e.span }, "try ")
            } else {
                d.help(format!("handle it with `match`, or declare `fails {ty}` and use `try`"))
            };
            self.env.report(d);
        }
        match expected {
            Some(expected) => self.coerce(value, expected),
            None => value,
        }
    }

    /// What a method or a field is read from. A `try` written before it would
    /// apply to the whole chain, so one that can fail goes in parentheses.
    pub fn receiver(&mut self, e: &ast::Expr) -> Expr {
        let value = self.expr_raw(e, None);
        if let Some(error) = &value.fails {
            let ty = self.env.type_name(error);
            self.env.report(
                Diagnostic::error("error", e.span, "this call can fail")
                    .label(format!("can fail with `{ty}`"))
                    .note("`try` applies to one call, not to what comes after it")
                    .help("write `(try call()).next()`, or keep the value in a variable first")
                    .remedy(Remedy::Wrap { span: e.span, before: "(try ", after: ")" }),
            );
        }
        value
    }

    pub fn coerce(&mut self, value: Expr, expected: &Type) -> Expr {
        if value.ty == *expected || value.ty == Type::Unknown || *expected == Type::Unknown {
            return value;
        }
        if value.ty == Type::Never {
            return self.never(value, expected);
        }
        if let Type::Optional(inner) = expected {
            if value.ty == **inner {
                let span = value.span;
                return node(ExprKind::Some(Box::new(value)), expected.clone(), span);
            }
            if let Type::Named(interface) = &**inner {
                if crate::interfaces::satisfies(self.env, &value.ty, *interface) {
                    let span = value.span;
                    let value = self.coerce(value, inner);
                    return node(ExprKind::Some(Box::new(value)), expected.clone(), span);
                }
            }
        }
        if let Type::Named(interface) = expected {
            if let Some(found) = self.env.interfaces.get(interface) {
                if let Type::Named(id) = value.ty {
                    if let Some(variant) = found.implementers.iter().position(|i| *i == id) {
                        let span = value.span;
                        let kind = ExprKind::Variant { ty: *interface, variant, fields: vec![value] };
                        return node(kind, expected.clone(), span);
                    }
                }
                // In a template, a bounded parameter stands for such a type.
                if crate::interfaces::satisfies(self.env, &value.ty, *interface) {
                    return Expr { ty: expected.clone(), ..value };
                }
            }
        }
        // Every value of a refined type is a value of the built-in type under it.
        if !matches!(expected, Type::Named(_))
            && ray_hir::refined_id(&self.env.program, &value.ty).is_some()
            && repr(self.env, &value.ty) == *expected
        {
            return Expr { ty: expected.clone(), ..value };
        }
        let want = self.env.type_name(expected);
        let got = self.env.type_name(&value.ty);
        let mut d = Diagnostic::error("type", value.span, format!("expected `{want}`, found `{got}`"));
        if let Type::Optional(inner) = &value.ty {
            if **inner == *expected {
                d = d.help(
                    "check it with `match value { x: Type => ... none => ... }`, or leave: `x = value or return`",
                );
                d = self.optional_remedies(d, value.span, expected);
            }
        } else if *expected == Type::Text && matches!(value.ty, Type::Integer | Type::Decimal | Type::Float) {
            d = d.help("write it inside a text: `\"{value}\"`");
            d = d.remedy(Remedy::Wrap { span: value.span, before: "\"{", after: "}\"" });
        } else if repr(self.env, expected) == repr(self.env, &value.ty) {
            d = d.help(format!("convert with `{want}(...)`"));
        } else if *expected == Type::Boolean {
            d = d.note("only a `Boolean` is true or false");
            let end = Span { start: value.span.end, ..value.span };
            d = match repr(self.env, &value.ty) {
                Type::Integer => d.help("compare it: `!= 0`").suggest(end, " != 0"),
                Type::Text => d.help("compare it: `!= \"\"`").suggest(end, " != \"\""),
                Type::List(_) | Type::Map(..) => d.help("ask for its size: `.length > 0`").suggest(end, ".length > 0"),
                Type::Optional(_) => d.help("`match value { found: Type => ... none => ... }`"),
                _ => d,
            };
        } else if is_number(&repr(self.env, expected)) && is_number(&repr(self.env, &value.ty)) {
            d = d.note("numbers never convert by themselves");
            d = if repr(self.env, expected) == Type::Integer {
                // Never suggest only the conversion that throws decimals away.
                d.help(format!(
                    "make the other side `{got}` with `{got}(...)`; `Integer(...)` here would drop the decimals"
                ))
            } else {
                d.help(format!("write `{want}(...)` around it"))
            };
        }
        self.env.report(d);
        unknown(value.span)
    }

    /// A call that never comes back stands for a value of any type: it is run,
    /// and the result that would follow is never read.
    fn never(&mut self, call: Expr, expected: &Type) -> Expr {
        let span = call.span;
        if *expected == Type::Unit {
            return call;
        }
        let result = self.hidden("never", expected.clone(), true);
        let stmt = ray_hir::Stmt::Expr(call);
        node(ExprKind::Match { stmt: Box::new(stmt), result }, expected.clone(), span)
    }

    /// An expression that may be a fallible call; only `try` and `match` use it directly.
    pub fn expr_raw(&mut self, e: &ast::Expr, expected: Option<&Type>) -> Expr {
        use ast::ExprKind as A;
        let span = e.span;
        self.hint = expected.cloned();
        match &e.kind {
            A::Exit(_) => unknown(span),
            A::If(stmt) => self.if_expr(stmt, expected, span),
            A::Children(_) => self.built_list(std::slice::from_ref(e), expected, span),
            A::Element(_) => self.built_list(std::slice::from_ref(e), expected, span),
            A::List(items) if items.iter().any(|i| matches!(i.kind, A::Element(_))) => {
                self.built_list(items, expected, span)
            }
            A::Integer(digits) => self.integer(digits, expected, span),
            A::Number(digits) => self.number(digits, expected, span),
            A::Boolean(v) => self.literal(ExprKind::Boolean(*v), Type::Boolean, expected, span),
            A::Text(segments) => self.text(segments, expected, span),
            A::None => match expected {
                Some(t @ Type::Optional(_)) => node(ExprKind::None, t.clone(), span),
                Some(Type::Unknown) => unknown(span),
                _ => {
                    self.error("type", span, "`none` is only valid where a `T?` is expected");
                    unknown(span)
                }
            },
            A::Group(inner) => self.expr_raw(inner, expected),
            A::Name(name) => self.name(name, span),
            A::Field { base, name, name_span } => self.field(base, name, *name_span, span),
            A::Call { callee, type_args, args } => self.call(callee, type_args, args, expected, span),
            A::Index { base, index } => self.index(base, index, span),
            A::List(items) => self.list(items, expected, span),
            A::Map(entries) => self.map(entries, expected, span),
            A::Set(items) => self.set(items, expected, span),
            A::Recover { call, binding, body, .. } => self.recover(call, binding, body, expected, span),
            A::Unary { op, value } => self.unary(*op, value, expected, span),
            A::Binary { op, left, right } => self.binary(*op, left, right, expected, span),
            A::Try { value, or_fail } => self.try_expr(value, or_fail.as_ref(), expected, span),
            A::Match { subject, arms } => self.match_expr(subject, arms, expected, span),
            A::Lambda { params, body, braced } => self.lambda(params, body, *braced, expected, span),
        }
    }

    /// Literals also adapt to nominal wrappers of their type.
    pub fn literal(&mut self, kind: ExprKind, base: Type, expected: Option<&Type>, span: Span) -> Expr {
        let target = match expected {
            Some(Type::Optional(inner)) => Some(&**inner),
            other => other,
        };
        match target {
            Some(t @ Type::Named(id)) if repr(self.env, t) == base => {
                self.judge(*id, &kind, span);
                node(kind, t.clone(), span)
            }
            _ => node(kind, base, span),
        }
    }

    /// Whether a literal holds the condition of the refined type it takes.
    fn judge(&mut self, id: usize, kind: &ExprKind, span: Span) {
        let Some(refined) = ray_hir::refined_id(&self.env.program, &Type::Named(id)) else { return };
        let Some(refinement) = self.env.refined.get(&refined).copied() else { return };
        let known = match kind {
            ExprKind::Integer(v) => Some((Value::Integer(i128::from(*v)), 1)),
            ExprKind::Decimal(v) => Some((Value::Integer(*v), 10i128.pow(18))),
            ExprKind::Float(v) => Some((Value::Float(*v), 1)),
            ExprKind::Text(v) => Some((Value::Text(v.clone()), 1)),
            _ => None,
        };
        let name = self.env.type_name(&Type::Named(id));
        match known.and_then(|(value, scale)| crate::refine::evaluate(refinement.condition, &value, scale)) {
            Some(Value::Boolean(true)) => {}
            Some(_) => self.error("type", span, format!("this value is not a `{name}`")),
            None => self.env.report(
                Diagnostic::error("type", span, format!("whether this is a `{name}` is only known at run time"))
                    .help(format!("write `{name}(value) or ...`")),
            ),
        }
    }

    fn numeric_target(&self, expected: Option<&Type>) -> Option<Type> {
        let target = match expected? {
            Type::Optional(inner) => &**inner,
            other => other,
        };
        Some(repr(self.env, target))
    }

    fn integer(&mut self, digits: &str, expected: Option<&Type>, span: Span) -> Expr {
        if let Some(Type::Decimal | Type::Float) = self.numeric_target(expected) {
            return self.number(digits, expected, span);
        }
        let value = digits.parse().unwrap_or_else(|_| {
            self.error("type", span, "the number does not fit in `Integer`");
            0
        });
        self.literal(ExprKind::Integer(value), Type::Integer, expected, span)
    }

    fn number(&mut self, digits: &str, expected: Option<&Type>, span: Span) -> Expr {
        if self.numeric_target(expected) == Some(Type::Float) {
            let value = digits.parse().unwrap_or(0.0);
            return self.literal(ExprKind::Float(value), Type::Float, expected, span);
        }
        let value = parse_decimal(digits).unwrap_or_else(|| {
            self.error("type", span, "`Decimal` holds 18 decimal places and values up to 170 quintillion");
            0
        });
        self.literal(ExprKind::Decimal(value), Type::Decimal, expected, span)
    }

    fn text(&mut self, segments: &[ast::TextSegment], expected: Option<&Type>, span: Span) -> Expr {
        let mut parts = Vec::new();
        for segment in segments {
            parts.push(match segment {
                ast::TextSegment::Literal(s) => node(ExprKind::Text(s.clone()), Type::Text, span),
                ast::TextSegment::Expr(e) => {
                    let value = self.expr(e, None);
                    self.as_text(value)
                }
            });
        }
        let kind = match parts.as_slice() {
            [Expr { kind: ExprKind::Text(s), .. }] => ExprKind::Text(s.clone()),
            _ => ExprKind::Concat(parts),
        };
        self.literal(kind, Type::Text, expected, span)
    }

    pub fn as_text(&mut self, value: Expr) -> Expr {
        if value.ty == Type::Text {
            return value;
        }
        if value.ty == Type::Unit {
            self.error("type", value.span, "this returns no value");
        }
        let span = value.span;
        node(ExprKind::Builtin { builtin: Builtin::ToText, args: vec![value] }, Type::Text, span)
    }

    fn name(&mut self, name: &str, span: Span) -> Expr {
        if name == CURSOR {
            self.offer_names();
            return unknown(span);
        }
        // Not written yet, as the parser already said.
        if name == ray_syntax::ast::MISSING {
            return unknown(span);
        }
        if let Some(id) = self.find(name) {
            self.mark_read(id);
            self.record_local(id, span);
            let ty = self.local(id).ty.clone();
            return node(ExprKind::Local { id, moved: false }, ty, span);
        }
        if let Some(id) = self.env.lookup(self.module, &[name.to_string()], |s| &s.constants) {
            self.record_constant(id, span);
            return self.constant(id, span);
        }
        if let Some((ty, variant)) = self.env.lookup(self.module, &[name.to_string()], |s| &s.variants) {
            return self.construct_variant(ty, variant, &[], span);
        }
        if let Some(function) = self.env.lookup(self.module, &[name.to_string()], |s| &s.functions) {
            return self.named_function(function, name, span);
        }
        let mut d = Diagnostic::error("name", span, format!("`{name}` does not exist")).label("not found here");
        if let Some(help) = self.env.exporter(self.module, name) {
            d = d.help(help);
            self.env.report(d);
            return unknown(span);
        }
        let d = match name {
            "null" | "undefined" | "nil" => {
                d.note("Ray has no `null`").help("use `none` and a `T?` type").suggest(span, "none")
            }
            "this" | "self" => d.help("there are no objects: pass the value as a parameter"),
            _ => {
                let known = self.known_names();
                let d = d.help("declare it first with `name = value`");
                d.did_you_mean(span, name, known.iter().map(String::as_str))
            }
        };
        self.env.report(d);
        unknown(span)
    }

    /// The import prefix `base` refers to, unless a local hides it.
    pub fn module_prefix(&mut self, base: &ast::Expr) -> Option<(String, ModuleRef)> {
        let ast::ExprKind::Name(prefix) = &base.kind else { return None };
        if self.find(prefix).is_some() {
            return None;
        }
        let (target, _) = *self.env.imports[self.module].get(prefix)?;
        self.env.used_imports.insert((self.module, prefix.clone()));
        let ModuleRef::User(found) = target;
        let top = Span { file: self.env.input.modules[found].file, start: 0, end: 0 };
        let symbol = self.env.index.as_ref().and_then(|i| i.find(top, SymbolKind::Module));
        self.env.record(base.span, symbol);
        Some((prefix.clone(), target))
    }

    /// A function used as a value, which needs a single one under its name.
    fn named_function(&mut self, function: usize, name: &str, span: Span) -> Expr {
        if self.env.overloads.contains_key(&function) {
            let help = format!("say which one: `value => {name}(value)`");
            self.env.report(Diagnostic::error("type", span, format!("several functions are `{name}`")).help(help));
            return unknown(span);
        }
        self.function_value(function, name, span)
    }

    fn field(&mut self, base: &ast::Expr, name: &str, name_span: Span, span: Span) -> Expr {
        // `value.` with the name still to write: the value keeps its meaning.
        if name == ray_syntax::ast::MISSING {
            if self.module_prefix(base).is_none() {
                self.expr(base, None);
            }
            return unknown(span);
        }
        if let Some((prefix, ModuleRef::User(target))) = self.module_prefix(base) {
            if name == CURSOR {
                self.offer_exports(target, None);
                return unknown(span);
            }
            let path = [prefix.clone(), name.to_string()];
            if let Some(id) = self.env.lookup(self.module, &path, |s| &s.constants) {
                self.record_constant(id, name_span);
                return self.constant(id, span);
            }
            if let Some((ty, variant)) = self.env.lookup(self.module, &path, |s| &s.variants) {
                return self.construct_variant(ty, variant, &[], span);
            }
            if let Some(function) = self.env.lookup(self.module, &path, |s| &s.functions) {
                return self.named_function(function, name, span);
            }
            self.error("name", name_span, format!("`{prefix}.{name}` is not a public value"));
            return unknown(span);
        }
        // A library used before its `import` still offers its names.
        if name == CURSOR {
            if let ast::ExprKind::Name(prefix) = &base.kind {
                if self.find(prefix).is_none() {
                    if let Some(module) = self.library(prefix) {
                        self.offer_exports(module, Some(prefix));
                        return unknown(span);
                    }
                }
            }
        }
        let base = self.receiver(base);
        if name == CURSOR {
            self.offer_members(&base.ty);
            return unknown(span);
        }
        if name == "length" && base.ty != Type::Unknown && self.record_field(&base.ty, name).is_none() {
            let detail = format!("property {}.length: Integer", self.env.type_name(&base.ty));
            self.env.record_builtin_at(name_span, SymbolKind::Field, &detail, None);
        }
        if name == "length" && base.ty == Type::Bytes {
            return match self.method_call(base, "length", &[], span) {
                Ok(call) => call,
                Err(_) => unknown(span),
            };
        }
        if name == "length" {
            let builtin = match repr(self.env, &base.ty) {
                Type::Text => Some(Builtin::TextLength),
                Type::List(_) => Some(Builtin::ListLength),
                Type::Map(..) => Some(Builtin::MapLength),
                _ => None,
            };
            if let Some(builtin) = builtin {
                return node(ExprKind::Builtin { builtin, args: vec![base] }, Type::Integer, span);
            }
        }
        if name == "empty" {
            let builtin = match repr(self.env, &base.ty) {
                Type::List(_) => Some(Builtin::ListLength),
                Type::Map(..) => Some(Builtin::MapLength),
                _ => None,
            };
            if let Some(builtin) = builtin {
                let detail = format!("property {}.empty: Boolean", self.env.type_name(&base.ty));
                self.env.record_builtin_at(name_span, SymbolKind::Field, &detail, None);
                let length = node(ExprKind::Builtin { builtin, args: vec![base] }, Type::Integer, span);
                let none = node(ExprKind::Integer(0), Type::Integer, span);
                let kind =
                    ExprKind::Binary { op: ray_hir::BinaryOp::Equal, left: Box::new(length), right: Box::new(none) };
                return node(kind, Type::Boolean, span);
            }
        }
        if let Type::Named(id) = crate::types::repr(self.env, &base.ty) {
            let symbol = self.env.member_symbol(id, name, SymbolKind::Field);
            self.env.record(name_span, symbol);
        }
        match self.record_field(&base.ty, name) {
            Some((index, ty)) => node(ExprKind::Field { base: Box::new(base), index }, ty, span),
            None => {
                if base.ty != Type::Unknown {
                    let ty = self.env.type_name(&base.ty);
                    let mut d = Diagnostic::error("type", name_span, format!("`{ty}` has no field `{name}`"));
                    let fields = self.field_names(&base.ty);
                    if !fields.is_empty() {
                        d = d.note(format!("its fields are: {}", fields.join(", ")));
                        d = d.did_you_mean(name_span, name, fields.iter().map(String::as_str));
                    }
                    if matches!(base.ty, Type::Optional(_)) {
                        d = d.help("first check with `match` that it is not `none`");
                        if let Type::Optional(inner) = &base.ty {
                            d = self.optional_remedies(d, base.span, inner);
                        }
                    } else if matches!(&base.ty, Type::Named(id) if matches!(self.env.program.types[*id].kind, TypeKind::Union(_)))
                    {
                        d = d.help("it is a union: use `match` to see which variant it is");
                    }
                    self.env.report(d);
                }
                unknown(span)
            }
        }
    }

    /// What an editor can do where a `ty?` stands for a `ty`.
    pub(super) fn optional_remedies(&self, mut d: Diagnostic, span: Span, ty: &Type) -> Diagnostic {
        let value = match ty {
            Type::Text => Some("\"\""),
            Type::Integer => Some("0"),
            Type::Boolean => Some("false"),
            Type::List(_) => Some("[]"),
            Type::Map(..) => Some("{}"),
            _ => None,
        };
        if let Some(value) = value {
            d = d.remedy(Remedy::Default { span, value });
        }
        d.remedy(Remedy::Match { span, ty: self.env.type_name(ty) })
    }

    fn field_names(&self, ty: &Type) -> Vec<String> {
        let Type::Named(id) = repr(self.env, ty) else { return Vec::new() };
        match &self.env.program.types[id].kind {
            TypeKind::Record(fields) => fields.iter().map(|f| f.name.clone()).collect(),
            _ => Vec::new(),
        }
    }

    fn record_constant(&mut self, id: usize, span: Span) {
        let at = self.env.constants[id].name_span;
        let symbol = self.env.index.as_ref().and_then(|i| i.find(at, SymbolKind::Constant));
        self.env.record(span, symbol);
    }

    pub fn record_field(&self, ty: &Type, name: &str) -> Option<(usize, Type)> {
        let Type::Named(id) = repr(self.env, ty) else { return None };
        let TypeKind::Record(fields) = &self.env.program.types[id].kind else { return None };
        fields.iter().position(|f| f.name == name).map(|i| (i, fields[i].ty.clone()))
    }

    fn index(&mut self, base: &ast::Expr, index: &ast::Expr, span: Span) -> Expr {
        let base = self.receiver(base);
        let (key, value) = match repr(self.env, &base.ty) {
            Type::List(item) => (Type::Integer, *item),
            Type::Map(key, value) => (*key, *value),
            Type::Unknown => (Type::Unknown, Type::Unknown),
            _ => {
                self.error("type", span, "only `List` and `Map` support `[...]`");
                (Type::Unknown, Type::Unknown)
            }
        };
        let index = self.expr(index, Some(&key));
        node(ExprKind::Index { base: Box::new(base), index: Box::new(index) }, value, span)
    }

    fn list(&mut self, items: &[ast::Expr], expected: Option<&Type>, span: Span) -> Expr {
        let mut item_type = match expected.map(|t| repr(self.env, t)) {
            Some(Type::List(item)) => Some(*item),
            Some(Type::Optional(inner)) => match *inner {
                Type::List(item) => Some(*item),
                _ => None,
            },
            _ => None,
        };
        let inferred = item_type.is_none();
        let mut values: Vec<Expr> = Vec::new();
        for item in items {
            // `[slug, url]` is a list of what both are: a refined type gives way
            // to the type under it. A literal still has to meet the condition.
            let refined = inferred
                && !matches!(item.kind, ast::ExprKind::Text(_) | ast::ExprKind::Integer(_))
                && item_type.as_ref().is_some_and(|t| ray_hir::refined_id(&self.env.program, t).is_some());
            let value = if refined {
                let value = self.expr(item, None);
                let base = item_type.as_ref().map(|t| repr(self.env, t));
                if base.as_ref() == Some(&value.ty) {
                    values = values.into_iter().map(|v| self.coerce(v, &value.ty)).collect();
                    item_type = base;
                    value
                } else {
                    let wanted = item_type.clone().unwrap_or(Type::Unknown);
                    self.coerce(value, &wanted)
                }
            } else {
                self.expr(item, item_type.as_ref())
            };
            item_type.get_or_insert_with(|| value.ty.clone());
            values.push(value);
        }
        let item_type = item_type.unwrap_or_else(|| {
            self.env.report(
                Diagnostic::error("type", span, "cannot infer the type of `[]`")
                    .help("annotate it: `name: List<Type> = []`"),
            );
            Type::Unknown
        });
        let ty = match expected {
            Some(t @ Type::Named(_)) if matches!(repr(self.env, t), Type::List(_)) => t.clone(),
            _ => Type::List(Box::new(item_type)),
        };
        node(ExprKind::List(values), ty, span)
    }

    fn map(&mut self, entries: &[(ast::Expr, ast::Expr)], expected: Option<&Type>, span: Span) -> Expr {
        let wanted = match expected {
            Some(Type::Optional(inner)) => Some(&**inner),
            other => other,
        };
        let mut types = match wanted.map(|t| repr(self.env, t)) {
            Some(Type::Map(key, value)) => Some((*key, *value)),
            _ => None,
        };
        if let Some(error) = self.object_literal(entries, wanted, span) {
            self.env.report(error);
            return unknown(span);
        }
        let mut values = Vec::new();
        for (key, value) in entries {
            let key = self.expr(key, types.as_ref().map(|t| &t.0));
            let value = self.expr(value, types.as_ref().map(|t| &t.1));
            types.get_or_insert_with(|| (key.ty.clone(), value.ty.clone()));
            values.push((key, value));
        }
        let Some((key, value)) = types else {
            self.env.report(
                Diagnostic::error("type", span, "cannot infer the type of `{}`")
                    .help("annotate it: `mutable ages: Map<Text, Integer> = {}`"),
            );
            return unknown(span);
        };
        // An annotated map was already asked about its keys.
        if wanted.is_none() {
            crate::types::require_key(self.env, &key, span);
        }
        let ty = match wanted {
            Some(t @ Type::Named(_)) if matches!(repr(self.env, t), Type::Map(..)) => t.clone(),
            _ => Type::Map(Box::new(key), Box::new(value)),
        };
        node(ExprKind::Map(values), ty, span)
    }

    /// `{a, b}`: a `Map` whose values hold nothing.
    fn set(&mut self, items: &[ast::Expr], expected: Option<&Type>, span: Span) -> Expr {
        let wanted = match expected {
            Some(Type::Optional(inner)) => Some(&**inner),
            other => other,
        };
        let mut item_type = match wanted.map(|t| repr(self.env, t)) {
            Some(Type::Map(key, value)) if *value == Type::Never => Some(*key),
            Some(Type::Unknown) | None => None,
            Some(_) => {
                let want = wanted.map_or_else(String::new, |t| self.env.type_name(t));
                self.error("type", span, format!("expected `{want}`, found a `Set`"));
                return unknown(span);
            }
        };
        let mut entries = Vec::new();
        for item in items {
            let key = self.expr(item, item_type.as_ref());
            item_type.get_or_insert_with(|| key.ty.clone());
            let nothing = node(ExprKind::Integer(0), Type::Never, key.span);
            entries.push((key, nothing));
        }
        let key = item_type.unwrap_or(Type::Unknown);
        // An annotated set was already asked about its items.
        if wanted.is_none() {
            crate::types::require_key(self.env, &key, span);
        }
        let ty = match wanted {
            Some(t @ Type::Named(_)) => t.clone(),
            _ => Type::Map(Box::new(key), Box::new(Type::Never)),
        };
        node(ExprKind::Map(entries), ty, span)
    }

    /// `{ name: value }` with names that are not variables is a TypeScript object.
    fn object_literal(
        &mut self,
        entries: &[(ast::Expr, ast::Expr)],
        wanted: Option<&Type>,
        span: Span,
    ) -> Option<Diagnostic> {
        let names: Vec<String> = entries
            .iter()
            .filter_map(|(key, _)| match &key.kind {
                ast::ExprKind::Name(name) => Some(name.clone()),
                _ => None,
            })
            .collect();
        // Bare names that are values, or a `Map` being expected, are keys.
        let value = |n: &String| {
            let path = std::slice::from_ref(n);
            self.find(n).is_some()
                || self.env.lookup(self.module, path, |s| &s.constants).is_some()
                || self.env.lookup(self.module, path, |s| &s.variants).is_some()
        };
        if names.len() != entries.len()
            || names.is_empty()
            || matches!(wanted, Some(Type::Map(..)))
            || names.iter().any(value)
        {
            return None;
        }
        // The expected type, or a record with exactly these fields.
        let fits = |ty: &usize| {
            let fields = self.field_names(&Type::Named(*ty));
            fields.len() == names.len() && names.iter().all(|n| fields.contains(n))
        };
        let expected = match wanted {
            Some(Type::Named(id)) => Some(*id),
            _ => self.env.scopes[self.module].types.values().map(|s| s.item).filter(fits).min(),
        };
        let record = expected.map_or_else(|| "Type".to_string(), |id| self.env.type_name(&Type::Named(id)));
        let fields = names.iter().map(|n| format!("{n}: ...")).collect::<Vec<_>>().join(", ");
        Some(
            Diagnostic::error("type", span, "Ray has no object literals")
                .note("braces write a `Map`, whose keys are values: `{\"name\": value}`")
                .help(format!("build the record: `{record}({fields})`")),
        )
    }

    fn try_expr(
        &mut self,
        value: &ast::Expr,
        or_fail: Option<&ast::OrFail>,
        expected: Option<&Type>,
        span: Span,
    ) -> Expr {
        let reported = self.env.diagnostics.len();
        let call = self.expr_raw(value, expected);
        // `try a().b()`: what is wrong is `a`, already said.
        if call.fails.is_none() && self.env.diagnostics[reported..].iter().any(|d| d.span.start == value.span.start) {
            return call;
        }
        self.propagate(call, or_fail, value.span, span)
    }

    /// `try` applied to an already checked call.
    pub fn propagate(&mut self, call: Expr, or_fail: Option<&ast::OrFail>, value_span: Span, span: Span) -> Expr {
        let Some(error_type) = call.fails.clone() else {
            // In an instance whose error is `Never`, the template's `try` is moot.
            if call.ty != Type::Unknown && !self.env.in_instance {
                self.env.report(
                    Diagnostic::error("error", span, "`try` is not needed: this cannot fail")
                        .fix(Span { end: value_span.start, ..span }, ""),
                );
            }
            return call;
        };
        let Some(own) = self.fails.clone() else {
            let name = self.env.type_name(&error_type);
            let at = self.fails_position();
            self.env.report(
                Diagnostic::error("error", span, format!("this function does not declare that it fails with `{name}`"))
                    .label("`try` would send the error to the caller")
                    .help(format!("add `fails {name}` to the signature, or handle it with `match` without `try`"))
                    .suggest(at, format!(" fails {name}")),
            );
            return unknown(span);
        };
        // A lambda takes the error type of the first thing it propagates.
        let mut own = own;
        if own == Type::Never && or_fail.is_none() {
            own = error_type.clone();
            self.fails = Some(own.clone());
        }
        let ty = call.ty.clone();
        let on_error = match or_fail {
            None => {
                if own != Type::Unknown && own != error_type {
                    let have = self.env.type_name(&error_type);
                    let want = self.env.type_name(&own);
                    self.env.report(
                        Diagnostic::error(
                            "error",
                            span,
                            format!("the error is `{have}` but the function fails with `{want}`"),
                        )
                        .help("convert it: `try ... or fail Variant(...)`"),
                    );
                }
                None
            }
            Some(or_fail) => {
                self.open();
                let binding =
                    or_fail.binding.as_ref().map(|(name, at)| self.declare(name, *at, error_type.clone(), false, true));
                let expected = (!matches!(own, Type::Unknown | Type::Never)).then_some(&own);
                let error = self.expr(&or_fail.error, expected);
                if own == Type::Never {
                    self.fails = Some(error.ty.clone());
                }
                self.close();
                Some(OnError { binding, error: Box::new(error) })
            }
        };
        node(ExprKind::Try { call: Box::new(call), on_error }, ty, span)
    }
}

fn is_number(ty: &Type) -> bool {
    matches!(ty, Type::Integer | Type::Decimal | Type::Float)
}

/// Eighteen decimal places, scaled into an `i128`.
pub(crate) fn parse_decimal(digits: &str) -> Option<i128> {
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if fraction.len() > 18 {
        return None;
    }
    let fraction: i128 = format!("{fraction:0<18}").parse().ok()?;
    whole.parse::<i128>().ok()?.checked_mul(10i128.pow(18))?.checked_add(fraction)
}
