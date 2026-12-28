//! Functions of the `std.*` modules.
use super::context::FnContext;
use super::expr::{node, unknown};
use crate::env::Perm;
use crate::perms;
use crate::prelude::*;
use rose_hir::{Builtin, Expr, ExprKind, Type};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast;

fn entry_exists(module: &str, name: &str) -> bool {
    entry(module, name).is_some() || matches!((module, name), ("json", "encode") | ("math", "absolute" | "minimum" | "maximum"))
}

struct Entry {
    builtin: Builtin,
    params: Vec<(String, Type)>,
    ret: Type,
    fails: Option<usize>,
    permission: Option<&'static str>,
}

fn entry(module: &str, name: &str) -> Option<Entry> {
    use Builtin as B;
    use Type::{Boolean, Integer, Text, Unit};
    let list = || Type::List(Box::new(Text));
    let make = |builtin, params: &[(&str, Type)], ret, fails, permission| Entry {
        builtin,
        params: params.iter().map(|(n, t)| (n.to_string(), t.clone())).collect(),
        ret,
        fails,
        permission,
    };
    Some(match (module, name) {
        ("http", "get") => make(B::HttpGet, &[("url", Text)], Type::Named(HTTP_RESPONSE), Some(HTTP_ERROR), Some("network")),
        ("http", "post") => make(
            B::HttpPost,
            &[("url", Text), ("body", Text)],
            Type::Named(HTTP_RESPONSE),
            Some(HTTP_ERROR),
            Some("network"),
        ),
        ("http", "request") => make(
            B::HttpRequest,
            &[
                ("method", Text),
                ("url", Text),
                ("body", Text),
                ("headers", Type::Map(Box::new(Text), Box::new(Text))),
                ("timeout", Integer),
            ],
            Type::Named(HTTP_RESPONSE),
            Some(HTTP_ERROR),
            Some("network"),
        ),
        ("http", "reply") => {
            make(B::HttpReply, &[("status", Integer), ("body", Text)], Type::Named(HTTP_REPLY), None, None)
        }
        ("http", "serve") => make(
            B::HttpServe,
            &[
                ("address", Text),
                ("port", Integer),
                ("handler", Type::Function(vec![Type::Named(HTTP_REQUEST)], Box::new(Type::Named(HTTP_REPLY)), None)),
            ],
            Unit,
            Some(HTTP_ERROR),
            Some("listen"),
        ),
        ("files", "read") => make(B::FilesRead, &[("path", Text)], Text, Some(FILE_ERROR), Some("files")),
        ("files", "write") => {
            make(B::FilesWrite, &[("path", Text), ("content", Text)], Unit, Some(FILE_ERROR), Some("files"))
        }
        ("files", "exists") => make(B::FilesExists, &[("path", Text)], Boolean, None, Some("files")),
        ("files", "remove") => make(B::FilesRemove, &[("path", Text)], Unit, Some(FILE_ERROR), Some("files")),
        ("files", "list") => make(B::FilesList, &[("path", Text)], list(), Some(FILE_ERROR), Some("files")),
        ("environment", "get") => {
            make(B::EnvironmentGet, &[("name", Text)], Type::Optional(Box::new(Text)), None, Some("environment"))
        }
        ("process", "run") => make(
            B::ProcessRun,
            &[("program", Text), ("arguments", list())],
            Type::Named(PROCESS_RESULT),
            Some(PROCESS_ERROR),
            Some("process"),
        ),
        ("process", "arguments") => make(B::ProcessArguments, &[], list(), None, Some("process")),
        ("process", "readLine") => {
            make(B::ReadLine, &[], Type::Optional(Box::new(Text)), None, Some("console"))
        }
        ("math", "squareRoot") => make(B::MathSquareRoot, &[("value", Type::Float)], Type::Float, None, None),
        ("math", "power") => {
            make(B::MathPower, &[("base", Type::Float), ("exponent", Type::Float)], Type::Float, None, None)
        }
        ("math", "floor") => make(B::MathFloor, &[("value", Type::Float)], Integer, None, None),
        ("math", "ceiling") => make(B::MathCeiling, &[("value", Type::Float)], Integer, None, None),
        ("math", "round") => make(B::MathRound, &[("value", Type::Float)], Integer, None, None),
        ("process", "exit") => make(B::ProcessExit, &[("status", Integer)], Unit, None, Some("process")),
        ("clock", "now") => make(B::ClockNow, &[], Integer, None, Some("clock")),
        ("clock", "sleep") => make(B::ClockSleep, &[("milliseconds", Integer)], Unit, None, Some("clock")),
        ("random", "integer") => {
            make(B::RandomInteger, &[("minimum", Integer), ("maximum", Integer)], Integer, None, Some("random"))
        }
        _ => return None,
    })
}

impl FnContext<'_, '_> {
    pub fn std_call(&mut self, module: &str, name: &str, args: &[ast::Arg], name_span: Span, span: Span) -> Expr {
        if (module, name) == ("json", "encode") {
            let [arg] = args else {
                self.error("type", span, "`json.encode` takes one value");
                return unknown(span);
            };
            let value = self.expr(&arg.value, None);
            let kind = ExprKind::Builtin { builtin: Builtin::JsonEncode, args: vec![value], hosts: Vec::new() };
            return node(kind, Type::Text, span);
        }
        if module == "math" && matches!(name, "absolute" | "minimum" | "maximum") {
            return self.numeric(name, args, span);
        }
        let Some(entry) = entry(module, name) else {
            let known = [
                "get", "post", "request", "reply", "serve", "encode", "read", "write", "exists", "remove", "list",
                "run", "arguments", "exit", "readLine", "now", "sleep", "integer", "absolute", "minimum", "maximum",
                "squareRoot", "power", "floor", "ceiling", "round",
            ];
            let exists = known.into_iter().filter(|n| entry_exists(module, n));
            self.env.report(
                Diagnostic::error("name", name_span, format!("`std.{module}` has no `{name}`"))
                    .did_you_mean(name_span, name, exists),
            );
            return unknown(span);
        };
        let mut hosts = Vec::new();
        if let Some(permission) = entry.permission {
            if permission == "network" {
                // `request(method, url, ...)`; the others take the URL first.
                let position = usize::from(name == "request");
                let url = args.iter().find(|a| a.name.as_deref() == Some("url")).or_else(|| args.get(position));
                hosts = self.require_network(url, span);
            } else {
                self.require(Perm { name: permission.into(), host: None }, span);
            }
        }
        let args = self.arguments(name, &entry.params, args, span, false);
        let mut call = node(ExprKind::Builtin { builtin: entry.builtin, args, hosts }, entry.ret, span);
        call.fails = entry.fails.map(Type::Named);
        call
    }

    /// `math` functions that keep the type of their numbers.
    fn numeric(&mut self, name: &str, args: &[ast::Arg], span: Span) -> Expr {
        let (builtin, count) = match name {
            "absolute" => (Builtin::MathAbsolute, 1),
            "minimum" => (Builtin::MathMinimum, 2),
            _ => (Builtin::MathMaximum, 2),
        };
        if args.len() != count {
            self.error("type", span, format!("`math.{name}` takes {count} numbers"));
            return unknown(span);
        }
        let first = self.expr(&args[0].value, None);
        let ty = first.ty.clone();
        if !matches!(crate::types::repr(self.env, &ty), Type::Integer | Type::Decimal | Type::Float | Type::Unknown) {
            self.error("type", span, format!("`math.{name}` works on numbers"));
        }
        let mut values = vec![first];
        values.extend(args[1..].iter().map(|a| self.expr(&a.value, Some(&ty))));
        node(ExprKind::Builtin { builtin, args: values, hosts: Vec::new() }, ty, span)
    }

    /// Checks a literal URL now; returns the hosts to enforce when it runs.
    fn require_network(&mut self, url: Option<&ast::Arg>, span: Span) -> Vec<String> {
        let allowed: Vec<String> = if self.uses.iter().any(|p| p.name == "network" && p.host.is_none()) {
            Vec::new()
        } else {
            self.uses.iter().filter(|p| p.name == "network").filter_map(|p| p.host.clone()).collect()
        };
        let url = url.and_then(|a| match &a.value.kind {
            ast::ExprKind::Text(segments) => match segments.first() {
                Some(ast::TextSegment::Literal(s)) => perms::literal_host(s, segments.len() == 1),
                _ => None,
            },
            _ => None,
        });
        match url {
            Some(host) => self.require(Perm { name: "network".into(), host: Some(host) }, span),
            // Unknown host: any declared host will do, enforced when it runs.
            None if allowed.is_empty() => self.require(Perm { name: "network".into(), host: None }, span),
            None => {}
        }
        allowed
    }
}
