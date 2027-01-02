//! Methods of built-in types. `push`, `pop` and `remove` live in `assign`.
use super::context::FnContext;
use super::expr::{node, unknown};
use super::stmt::grouped;
use crate::builtins::METHODS;
use crate::types::{self, repr};
use ray_hir::{Builtin, CType, Expr, ExprKind, Field, Place, Stmt, Type, TypeKind};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast;

/// Library functions behind operators and statements, not methods to call.
const HIDDEN: [&str; 6] = ["concat", "inserted", "removed", "sumIntegers", "sumDecimals", "sumFloats"];

/// What runs, the parameters it takes after the receiver, and what it gives.
type Method = (Builtin, Vec<(&'static str, Type)>, Type);

fn signature(receiver: &Type, name: &str) -> Option<Method> {
    use Builtin as B;
    use Type::{Boolean, Integer, Text};
    let optional = |t: Type| Type::Optional(Box::new(t));
    // What is not listed does not exist, so that nothing goes undescribed.
    let base = match receiver {
        Type::Pointer(_) => "Pointer",
        Type::Integer => "Integer",
        Type::Decimal => "Decimal",
        Type::Float => "Float",
        Type::Boolean => "Boolean",
        Type::Text => "Text",
        Type::List(_) => "List",
        Type::Map(_, value) if **value == Type::Never => "Set",
        Type::Map(..) => "Map",
        _ => return None,
    };
    if !METHODS.iter().any(|(of, names)| *of == base && names.contains(&name)) {
        return None;
    }
    Some(match (receiver, name) {
        (Type::Pointer(to), _) => match (&**to, name) {
            (CType::Function(_), "release") => (B::Release, vec![], Type::Unit),
            // The number C hands back as user data.
            (CType::Function(_), "address") => (B::PointerCast, vec![], Type::Pointer(Box::new(CType::Unit))),
            (CType::Function(_), _) => return None,
            (_, "free") => (B::PointerFree, vec![], Type::Unit),
            // Nothing says how large these are, or what is in them.
            (CType::Unit | CType::Opaque(_), _) => return None,
            (to, "read") => (B::PointerRead, vec![], to.ray()),
            (to, "write") => (B::PointerWrite, vec![("value", to.ray())], Type::Unit),
            (_, "at") => (B::PointerAt, vec![("index", Integer)], receiver.clone()),
            _ => return None,
        },
        (Integer | Type::Decimal | Type::Float | Boolean, "toString") => (B::ToText, vec![], Text),
        (Text, "contains") => (B::TextContains, vec![("part", Text)], Boolean),
        (Text, "startsWith") => (B::TextStartsWith, vec![("prefix", Text)], Boolean),
        (Text, "endsWith") => (B::TextEndsWith, vec![("suffix", Text)], Boolean),
        (Text, "split") => (B::TextSplit, vec![("separator", Text)], Type::List(Box::new(Text))),
        (Text, "trim") => (B::TextTrim, vec![], Text),
        (Text, "toUpperCase") => (B::TextUpper, vec![], Text),
        (Text, "toLowerCase") => (B::TextLower, vec![], Text),
        (Text, "replace") => (B::TextReplace, vec![("from", Text), ("to", Text)], Text),
        (Text, "slice") => (B::TextSlice, vec![("from", Integer), ("to", Integer)], Text),
        (Text, "toInteger") => (B::TextToInteger, vec![], optional(Integer)),
        (Text, "toDecimal") => (B::TextToDecimal, vec![], optional(Type::Decimal)),
        (Text, "toFloat") => (B::TextToFloat, vec![], optional(Type::Float)),
        (Text, "repeat") => (B::TextRepeat, vec![("times", Integer)], Text),
        (Text, "indexOf") => (B::TextIndexOf, vec![("part", Text)], optional(Integer)),
        (Type::List(item), "get") => (B::ListGet, vec![("index", Integer)], optional((**item).clone())),
        (Type::List(item), "contains") => (B::ListContains, vec![("item", (**item).clone())], Boolean),
        (Type::List(item), "join") if **item == Text => (B::ListJoin, vec![("separator", Text)], Text),
        (Type::Map(key, value), "items") if **value == Type::Never => (B::MapKeys, vec![], Type::List(key.clone())),
        (Type::Map(key, value), "has") if **value == Type::Never => {
            (B::MapHas, vec![("item", (**key).clone())], Boolean)
        }
        (Type::Map(_, value), "get" | "keys" | "values") if **value == Type::Never => return None,
        (Type::Map(key, value), "get") => (B::MapGet, vec![("key", (**key).clone())], optional((**value).clone())),
        (Type::Map(key, _), "has") => (B::MapHas, vec![("key", (**key).clone())], Boolean),
        (Type::Map(key, _), "keys") => (B::MapKeys, vec![], Type::List(key.clone())),
        (Type::Map(_, value), "values") => (B::MapValues, vec![], Type::List(value.clone())),
        _ => return None,
    })
}

impl FnContext<'_, '_> {
    fn method_names(&self, receiver: &Type) -> Vec<String> {
        let builtin = METHODS.iter().flat_map(|(_, names)| names.iter().copied());
        let listed = builtin.map(String::from);
        match (receiver, self.env.input.prelude) {
            (Type::List(_) | Type::Map(..), Some(library)) => {
                let functions = self.env.scopes[library].functions.iter();
                let methods =
                    functions.filter(|(name, s)| !HIDDEN.contains(&name.as_str()) && self.takes(s.item, receiver));
                listed.chain(methods.map(|(name, _)| name.clone())).collect()
            }
            _ => listed.collect(),
        }
    }

    /// Whether the library function takes `receiver` first: lists, maps and
    /// sets share one module.
    fn takes(&self, function: usize, receiver: &Type) -> bool {
        match (self.env.signatures[function].params.first(), receiver) {
            (Some((_, Type::List(_))), Type::List(_)) => true,
            (Some((_, Type::Map(_, wanted))), Type::Map(_, held)) => {
                (**wanted == Type::Never) == (**held == Type::Never)
            }
            _ => false,
        }
    }

    /// `name(receiver, args)` of the list library.
    pub fn library_call(&mut self, name: &str, receiver: Expr, args: &[ast::Arg], span: Span) -> Expr {
        let library = self.env.input.prelude;
        match library.and_then(|m| self.env.scopes[m].functions.get(name)).map(|s| s.item) {
            Some(function) => self.function_call(function, name, Some(receiver), args, span),
            None => unknown(span),
        }
    }

    fn require_ordered(&mut self, ty: &Type, span: Span) {
        let base = repr(self.env, ty);
        if !self.env.is_ordered(&base) && base != Type::Unknown {
            let name = self.env.type_name(ty);
            self.error("type", span, format!("`{name}` has no order; sort by a number or a text"));
        }
    }

    fn library_type(&self, library: &str, name: &str) -> Option<Type> {
        let module = self.library(library)?;
        self.env.scopes[module].types.get(name).map(|s| Type::Named(s.item))
    }

    /// `record.with(field: value)`: a copy where the named fields change.
    fn with(&mut self, record: Expr, id: usize, fields: &[Field], args: &[ast::Arg], span: Span) -> Expr {
        let ty = record.ty.clone();
        let result = self.hidden("with", ty.clone(), true);
        self.open();
        let held = self.hidden("with record", ty.clone(), false);
        let locals = self.close();
        let mut values: Vec<Expr> = fields
            .iter()
            .enumerate()
            .map(|(index, field)| {
                let base = node(ExprKind::Local { id: held, moved: false }, ty.clone(), span);
                node(ExprKind::Field { base: Box::new(base), index }, field.ty.clone(), span)
            })
            .collect();
        let mut seen = Vec::new();
        for arg in args {
            let index = arg.name.as_ref().and_then(|n| fields.iter().position(|f| f.name == *n));
            let Some(index) = index else {
                let list = fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
                self.error("type", arg.value.span, format!("`with` takes fields by name: {list}"));
                continue;
            };
            if seen.contains(&index) {
                self.error("type", arg.value.span, format!("`{}` is passed twice", fields[index].name));
            }
            seen.push(index);
            values[index] = self.expr(&arg.value, Some(&fields[index].ty));
        }
        let built = node(ExprKind::Record { ty: id, fields: values }, ty.clone(), span);
        let place = Place { local: result, path: Vec::new(), types: Vec::new(), ty: ty.clone() };
        let stmts = vec![Stmt::Let { local: held, value: record }, Stmt::Assign { place, value: built }];
        let stmt = grouped(stmts, locals, span);
        node(ExprKind::Match { stmt: Box::new(stmt), result }, ty, span)
    }

    fn parse_json(&mut self, text: Expr, type_args: &[ast::TypeExpr], args: &[ast::Arg], span: Span) -> Expr {
        let [target] = type_args else {
            self.error("type", span, "state the type: `.json<Type>()`");
            return unknown(span);
        };
        let ty = types::resolve(self.env, self.module, target);
        if !types::readable(self.env, &ty, &mut Vec::new()) {
            let name = self.env.type_name(&ty);
            self.env.report(
                Diagnostic::error("type", target.span, format!("`{name}` cannot be read from JSON"))
                    .help("functions, resources and interfaces have no written form; map keys are texts or integers"),
            );
        }
        if !args.is_empty() {
            self.error("type", span, "`json<T>()` takes no arguments");
        }
        let kind = ExprKind::Builtin { builtin: Builtin::ParseJson, args: vec![text] };
        let mut call = node(kind, ty, span);
        call.fails = self.library_type("json", "Error");
        call
    }

    /// `pointer.cast<T>()` and `pointer.address()`, unchecked as C casts are.
    fn cast(
        &mut self,
        receiver: Expr,
        name: &str,
        type_args: &[ast::TypeExpr],
        args: &[ast::Arg],
        name_span: Span,
        span: Span,
    ) -> Expr {
        if !args.is_empty() {
            self.error("type", span, "a cast takes no arguments");
        }
        let to = match (name, type_args) {
            ("address", []) => Some(CType::Unit),
            ("cast", [target]) => crate::foreign::pointee(self.env, self.module, target),
            _ => {
                self.error("type", span, "write `.cast<Type>()` or `.address()`");
                None
            }
        };
        let Some(to) = to else { return unknown(span) };
        let ty = Type::Pointer(Box::new(to));
        if self.env.index.is_some() {
            let signature = if name == "cast" { "cast<T>()" } else { "address()" };
            let (from, to) = (self.env.type_name(&receiver.ty), self.env.type_name(&ty));
            let detail = format!("method {from}.{signature}: {to}");
            self.env.record_builtin_at(name_span, crate::index::SymbolKind::Method, &detail, None);
        }
        let kind = ExprKind::Builtin { builtin: Builtin::PointerCast, args: vec![receiver] };
        node(kind, ty, span)
    }

    pub fn method(
        &mut self,
        receiver: Expr,
        name: &str,
        type_args: &[ast::TypeExpr],
        args: &[ast::Arg],
        name_span: Span,
        span: Span,
    ) -> Expr {
        if receiver.ty == Type::Unknown {
            return unknown(span);
        }
        if name == "json" {
            // A text, or the body of a request or response.
            let response = self.library_type("http", "Response");
            let request = self.library_type("http", "Request");
            let body = match repr(self.env, &receiver.ty) {
                Type::Text => Some(receiver.clone()),
                ref ty if Some(ty) == response.as_ref() || Some(ty) == request.as_ref() => {
                    self.record_field(&receiver.ty, "body").map(|(index, ty)| {
                        node(ExprKind::Field { base: Box::new(receiver.clone()), index }, ty, receiver.span)
                    })
                }
                _ => None,
            };
            if let Some(body) = body {
                let detail = "method Text.json<T>(): T";
                self.env.record_builtin_at(name_span, crate::index::SymbolKind::Method, detail, None);
                return self.parse_json(body, type_args, args, span);
            }
        }
        if matches!(receiver.ty, Type::Pointer(ref to) if !matches!(**to, CType::Function(_)))
            && matches!(name, "cast" | "address")
        {
            return self.cast(receiver, name, type_args, args, name_span, span);
        }
        if let (Type::Pointer(to), "read") = (&receiver.ty, name) {
            if crate::foreign::holds_union(self.env, to) {
                let help = "C cannot say which member it holds: `cast` the pointer to the member's type";
                self.env.report(Diagnostic::error("ffi", span, "a C union cannot be read").help(help));
                return unknown(span);
            }
        }
        self.callee = Some(name_span);
        let receiver = match self.method_call(receiver, name, args, span) {
            Ok(call) => return call,
            Err(receiver) => receiver,
        };
        let mut receiver = receiver;
        let mut base = repr(self.env, &receiver.ty);
        // Joined or added, refined values are the built-in ones under them.
        if let Type::List(item) = &base {
            if matches!(name, "join" | "sum") {
                base = Type::List(Box::new(self.env.unrefined((**item).clone())));
                receiver.ty = base.clone();
            }
        }
        if name == "with" {
            if let Type::Named(id) = base {
                if let TypeKind::Record(fields) = self.env.program.types[id].kind.clone() {
                    let detail = format!("method {}.with(..)", self.env.type_name(&receiver.ty));
                    let explained = "A copy where the named fields change.";
                    self.env.record_builtin_at(name_span, crate::index::SymbolKind::Method, &detail, Some(explained));
                    return self.with(receiver, id, &fields, args, span);
                }
            }
        }
        if let Type::List(item) = &base {
            if name == "sort" {
                self.require_ordered(item, name_span);
                if self.env.index.is_some() {
                    let detail = format!("method {}.sort()", self.env.type_name(&receiver.ty));
                    self.env.record_builtin_at(name_span, crate::index::SymbolKind::Method, &detail, None);
                }
                let kind = ExprKind::Builtin { builtin: Builtin::ListSort, args: vec![receiver.clone()] };
                self.arguments(name, &[], args, span, false);
                return node(kind, receiver.ty, span);
            }
            if name == "sum" {
                let helper = match repr(self.env, item) {
                    Type::Integer => "sumIntegers",
                    Type::Decimal => "sumDecimals",
                    Type::Float => "sumFloats",
                    _ => {
                        self.error("type", name_span, "`sum` adds a list of numbers");
                        return unknown(span);
                    }
                };
                return self.library_call(helper, receiver, args, span);
            }
            // Only the library itself may sort by keys of any type.
            let library = self.env.input.prelude;
            if name == "sortByKeys" && library == Some(self.module) {
                let keys = args.iter().map(|a| self.expr(&a.value, None)).collect::<Vec<_>>();
                let ty = receiver.ty.clone();
                let args = std::iter::once(receiver).chain(keys).collect();
                return node(ExprKind::Builtin { builtin: Builtin::ListSortByKeys, args }, ty, span);
            }
            if name == "inParallel" && library == Some(self.module) {
                let function = args.iter().map(|a| self.expr(&a.value, None)).next();
                let Some(function) = function else { return unknown(span) };
                let Type::Function(_, result, fails) = function.ty.clone() else { return unknown(span) };
                let args = vec![receiver, function];
                let kind = ExprKind::Builtin { builtin: Builtin::ListParallelMap, args };
                let mut call = node(kind, Type::List(result), span);
                call.fails = fails.map(|f| *f);
                return call;
            }
        }
        let library = self.env.input.prelude;
        let function = library.and_then(|m| self.env.scopes[m].functions.get(name)).map(|s| s.item);
        let function =
            function.filter(|f| (!HIDDEN.contains(&name) || library == Some(self.module)) && self.takes(*f, &base));
        if let Some(function) = function {
            let call = self.generic_call(function, name, Some(receiver), args, span);
            if name == "sortBy" {
                if let ExprKind::Call { args, .. } = &call.kind {
                    if let Some(Type::Function(_, key, _)) = args.get(1).map(|a| &a.ty) {
                        self.require_ordered(key, name_span);
                    }
                }
            }
            return call;
        }
        let Some((builtin, params, ret)) = signature(&base, name) else {
            let ty = self.env.type_name(&receiver.ty);
            let mut d = Diagnostic::error("type", name_span, format!("`{ty}` has no method `{name}`"));
            let known = self.method_names(&base);
            d = d.help(match name {
                "push" | "pop" | "remove" | "add" | "insert" | "removeAt" | "clear" => {
                    "it changes a variable, so it goes on its own line"
                }
                "length" => "it is a property: no parentheses",
                "forEach" => "use `for item in list`",
                "toInteger" => "write `Integer(value)`",
                "toDecimal" => "write `Decimal(value)`",
                "toFloat" => "write `Float(value)`",
                "toString" => "only numbers and `Boolean` have it: write `\"{value}\"`",
                _ => "the reference lists the methods of each type",
            });
            d = d.did_you_mean(name_span, name, known.iter().map(String::as_str));
            if let Type::Optional(inner) = &receiver.ty {
                if signature(inner, name).is_some() {
                    d = d.help("first check with `match` that it is not `none`");
                    d = self.optional_remedies(d, receiver.span, inner);
                }
            }
            self.env.report(d);
            return unknown(span);
        };
        if matches!(base, Type::Pointer(_)) {
            self.require(crate::env::Perm { name: "ffi".into(), host: None }, span);
        }
        let params: Vec<(String, Type)> = params.into_iter().map(|(n, t)| (n.to_string(), t)).collect();
        if self.env.index.is_some() {
            let shown: Vec<String> = params.iter().map(|(n, t)| format!("{n}: {}", self.env.type_name(t))).collect();
            let detail = format!(
                "method {}.{name}({}): {}",
                self.env.type_name(&base),
                shown.join(", "),
                self.env.type_name(&ret)
            );
            let symbol = self.env.declare_symbol(&detail, crate::index::SymbolKind::Method, None, detail.clone());
            self.env.record(name_span, symbol);
        }
        let mut all = vec![receiver];
        all.extend(self.arguments(name, &params, args, span, false));
        node(ExprKind::Builtin { builtin, args: all }, ret, span)
    }
}
