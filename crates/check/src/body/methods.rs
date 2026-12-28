//! Methods of built-in types. `push`, `pop` and `remove` live in `assign`.
use super::context::FnContext;
use super::expr::{node, unknown};
use crate::types::{self, repr};
use rose_hir::{Builtin, Expr, ExprKind, Type};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast;

/// What runs, the parameters it takes after the receiver, and what it gives.
type Method = (Builtin, Vec<(&'static str, Type)>, Type);

fn signature(receiver: &Type, name: &str) -> Option<Method> {
    use Builtin as B;
    use Type::{Boolean, Integer, Text};
    let optional = |t: Type| Type::Optional(Box::new(t));
    Some(match (receiver, name) {
        (Integer | Type::Decimal | Type::Float | Boolean, "toString") => (B::ToText, vec![], Text),
        (Integer, "toDecimal") => (B::IntegerToDecimal, vec![], Type::Decimal),
        (Integer, "toFloat") => (B::IntegerToFloat, vec![], Type::Float),
        (Type::Decimal, "toInteger") => (B::DecimalToInteger, vec![], Integer),
        (Type::Decimal, "toFloat") => (B::DecimalToFloat, vec![], Type::Float),
        (Type::Float, "toInteger") => (B::FloatToInteger, vec![], Integer),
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
        let builtin = [
            "contains",
            "startsWith",
            "endsWith",
            "split",
            "trim",
            "toUpperCase",
            "toLowerCase",
            "replace",
            "slice",
            "toInteger",
            "toDecimal",
            "toFloat",
            "repeat",
            "indexOf",
            "get",
            "join",
            "sort",
            "push",
            "pop",
            "has",
            "keys",
            "values",
            "remove",
            "length",
            "toString",
            "add",
            "items",
        ];
        let listed = builtin.into_iter().map(String::from);
        match (receiver, self.env.input.prelude) {
            (Type::List(_), Some(library)) => {
                listed.chain(self.env.scopes[library].functions.keys().cloned()).collect()
            }
            _ => listed.collect(),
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
                return self.parse_json(body, type_args, args, span);
            }
        }
        self.callee = Some(name_span);
        let receiver = match self.method_call(receiver, name, args, span) {
            Ok(call) => return call,
            Err(receiver) => receiver,
        };
        let base = repr(self.env, &receiver.ty);
        if let Type::List(item) = &base {
            if name == "sort" {
                self.require_ordered(item, name_span);
                let kind = ExprKind::Builtin { builtin: Builtin::ListSort, args: vec![receiver.clone()] };
                self.arguments(name, &[], args, span, false);
                return node(kind, receiver.ty, span);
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
            let function = library.and_then(|m| self.env.scopes[m].functions.get(name)).map(|s| s.item);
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
        }
        let Some((builtin, params, ret)) = signature(&base, name) else {
            let ty = self.env.type_name(&receiver.ty);
            let mut d = Diagnostic::error("type", name_span, format!("`{ty}` has no method `{name}`"));
            let known = self.method_names(&base);
            d = d.help(match name {
                "push" | "pop" | "remove" | "add" => "it changes a variable, so it goes on its own line",
                "length" => "it is a property: no parentheses",
                "forEach" => "use `for item in list`",
                "toString" => "only numbers and `Boolean` have it: write `\"{value}\"`",
                _ => "the reference lists the methods of each type",
            });
            d = d.did_you_mean(name_span, name, known.iter().map(String::as_str));
            self.env.report(d);
            return unknown(span);
        };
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
