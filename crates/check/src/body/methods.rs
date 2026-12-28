//! Methods of built-in types. `push`, `pop` and `remove` live in `assign`.
use super::context::FnContext;
use super::expr::{node, unknown};
use crate::prelude::{HTTP_RESPONSE, JSON_ERROR};
use crate::types::{self, repr};
use rose_hir::{Builtin, Expr, ExprKind, Type};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast;

fn signature(receiver: &Type, name: &str) -> Option<(Builtin, Vec<(&'static str, Type)>, Type)> {
    use Builtin as B;
    use Type::{Boolean, Integer, Text};
    let optional = |t: Type| Type::Optional(Box::new(t));
    Some(match (receiver, name) {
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
        (Type::List(item), "get") => (B::ListGet, vec![("index", Integer)], optional((**item).clone())),
        (Type::List(item), "contains") => (B::ListContains, vec![("item", (**item).clone())], Boolean),
        (Type::List(item), "join") if **item == Text => (B::ListJoin, vec![("separator", Text)], Text),
        (Type::Map(key, value), "get") => (B::MapGet, vec![("key", (**key).clone())], optional((**value).clone())),
        (Type::Map(key, _), "has") => (B::MapHas, vec![("key", (**key).clone())], Boolean),
        (Type::Map(key, _), "keys") => (B::MapKeys, vec![], Type::List(key.clone())),
        _ => return None,
    })
}

impl FnContext<'_, '_> {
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
        if receiver.ty == Type::Named(HTTP_RESPONSE) && name == "json" {
            let [target] = type_args else {
                self.error("type", span, "indica el tipo: `.json<Tipo>()`");
                return unknown(span);
            };
            let ty = types::resolve(self.env, self.module, target);
            if !args.is_empty() {
                self.error("type", span, "`json<T>()` no lleva argumentos");
            }
            let mut call = node(
                ExprKind::Builtin { builtin: Builtin::ResponseJson, args: vec![receiver], hosts: Vec::new() },
                ty,
                span,
            );
            call.fails = Some(Type::Named(JSON_ERROR));
            return call;
        }
        let base = repr(self.env, &receiver.ty);
        let Some((builtin, params, ret)) = signature(&base, name) else {
            let ty = self.env.type_name(&receiver.ty);
            let mut d = Diagnostic::error("type", name_span, format!("`{ty}` no tiene el método `{name}`"));
            d = d.help(match name {
                "push" | "pop" | "remove" => "cambia una variable, así que va solo en su línea",
                "length" => "es una propiedad: sin paréntesis",
                "map" | "filter" | "reduce" | "forEach" => "no hay funciones anónimas: usa `for`",
                "toString" => "usa `Text(valor)`",
                _ => "consulta `roseline doc` para ver los métodos",
            });
            self.env.report(d);
            return unknown(span);
        };
        let params: Vec<(String, Type)> = params.into_iter().map(|(n, t)| (n.to_string(), t)).collect();
        let mut all = vec![receiver];
        all.extend(self.arguments(name, &params, args, span, false));
        node(ExprKind::Builtin { builtin, args: all, hosts: Vec::new() }, ret, span)
    }
}
