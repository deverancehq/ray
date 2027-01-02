//! Calls of functions and constructors.
use super::context::FnContext;
use super::expr::{node, unknown};
use crate::env::{Bound, ModuleRef, Native, Perm, Signature};
use crate::generics::{self, Bindings};
use crate::index::{Call, Item, SymbolKind, CURSOR};
use crate::perms;
use crate::types::repr;
use ray_hir::{Builtin, CType, Expr, ExprKind, Type, TypeKind};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast;

/// `start, end`, `from, to`, `minimum, maximum` and `first, second` read in only
/// one order, so those two may be written without names.
fn in_conventional_pair(params: &[(String, Type)], index: usize) -> bool {
    const PAIRS: [(&str, &str); 4] = [("start", "end"), ("from", "to"), ("minimum", "maximum"), ("first", "second")];
    let name = |i: usize| params.get(i).map(|p| p.0.as_str());
    PAIRS.iter().any(|&(one, other)| {
        (name(index) == Some(one) && name(index + 1) == Some(other))
            || (name(index) == Some(other) && index > 0 && name(index - 1) == Some(one))
    })
}

impl<'a> FnContext<'_, 'a> {
    pub fn call(
        &mut self,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Arg],
        expected: Option<&Type>,
        span: Span,
    ) -> Expr {
        // A name being typed before its parentheses still needs the list of
        // what fits there.
        if matches!(&callee.kind, ast::ExprKind::Name(n) | ast::ExprKind::Field { name: n, .. } if n == CURSOR) {
            for arg in args {
                self.expr(&arg.value, None);
            }
            return self.expr(callee, None);
        }
        // `json<T>` reads them itself; a generic function takes them when no
        // parameter says what they are.
        let json = matches!(&callee.kind, ast::ExprKind::Field { name, .. } if name == "json" || name == "cast");
        let outer = std::mem::replace(&mut self.written, (!json && !type_args.is_empty()).then(|| type_args.to_vec()));
        let call = self.dispatch(callee, type_args, args, expected, span);
        // Nothing took them: they were written where they mean nothing.
        if std::mem::replace(&mut self.written, outer).is_some() {
            self.unwanted_types(span);
        }
        call
    }

    fn dispatch(
        &mut self,
        callee: &ast::Expr,
        type_args: &[ast::TypeExpr],
        args: &[ast::Arg],
        expected: Option<&Type>,
        span: Span,
    ) -> Expr {
        self.callee = match &callee.kind {
            ast::ExprKind::Field { name_span, .. } => Some(*name_span),
            _ => Some(callee.span),
        };
        match &callee.kind {
            ast::ExprKind::Name(name) if self.find(name).is_none() => self.named_call(name, args, expected, span),
            ast::ExprKind::Field { base, name, name_span } => match self.module_prefix(base) {
                Some((prefix, ModuleRef::User(_))) => {
                    let path = [prefix, name.clone()];
                    self.user_call(&path, args, *name_span, span)
                }
                None if name == "pop" && args.is_empty() && self.may_be_collection(base) => {
                    let popped = self.pop(base, span);
                    if let (true, Type::Optional(item)) = (self.env.index.is_some(), &popped.ty) {
                        let item = self.env.type_name(item);
                        let detail = format!("method List<{item}>.pop(): {item}?");
                        self.env.record_builtin_at(*name_span, SymbolKind::Method, &detail, None);
                    }
                    popped
                }
                None => {
                    let receiver = self.receiver(base);
                    // A record field holding a function.
                    if let Some((index, ty @ Type::Function(..))) = self.record_field(&receiver.ty, name) {
                        let field = node(ExprKind::Field { base: Box::new(receiver), index }, ty, *name_span);
                        return self.apply(field, args, span);
                    }
                    // Checking the receiver set aside what the call is expected to give.
                    self.hint = expected.cloned();
                    self.method(receiver, name, type_args, args, *name_span, span)
                }
            },
            _ => {
                let callee = self.expr(callee, None);
                self.apply(callee, args, span)
            }
        }
    }

    /// Built-ins have no declaration, but they still explain themselves.
    fn record_builtin(&mut self, detail: &str, parameters: &[&str], args: &[ast::Arg], span: Span) {
        let Some(at) = self.callee else { return };
        self.env.record_builtin_at(at, SymbolKind::Function, detail, None);
        let parameters: Vec<String> = parameters.iter().map(|p| p.to_string()).collect();
        let arguments =
            args.iter().enumerate().take(parameters.len()).map(|(i, a)| (a.value.span, i, a.name.is_some())).collect();
        let name = detail.trim_start_matches("function ").split('(').next().unwrap_or_default();
        let label = format!("{name}({})", parameters.join(", "));
        self.env.record_call(Call { span, label, parameters, arguments, documentation: None });
    }

    fn named_call(&mut self, name: &str, args: &[ast::Arg], expected: Option<&Type>, span: Span) -> Expr {
        if name == "range" {
            self.record_builtin(
                "function range(start: Integer, end: Integer): List<Integer>",
                &["start: Integer", "end: Integer"],
                args,
                span,
            );
        }
        match name {
            "range" => {
                let params = [("start".to_string(), Type::Integer), ("end".to_string(), Type::Integer)];
                let args = self.arguments("range", &params, args, span, false);
                let ty = Type::List(Box::new(Type::Integer));
                node(ExprKind::Builtin { builtin: Builtin::Range, args }, ty, span)
            }
            "Text" | "Integer" | "Decimal" | "Float" => self.conversion(name, args, span),
            "Map" => {
                self.env.report(
                    Diagnostic::error("syntax", span, "an empty map is written `{}`")
                        .help("write `{}`")
                        .fix(span, "{}"),
                );
                match expected {
                    Some(t) => node(ExprKind::Map(Vec::new()), t.clone(), span),
                    None => unknown(span),
                }
            }
            _ => self.user_call(&[name.to_string()], args, span, span),
        }
    }

    fn conversion(&mut self, target: &str, args: &[ast::Arg], span: Span) -> Expr {
        let [arg] = args else {
            self.error("type", span, format!("`{target}(...)` takes one value"));
            return unknown(span);
        };
        let value = self.expr(&arg.value, None);
        let from = repr(self.env, &value.ty);
        let builtin = match (target, &from) {
            ("Text", Type::Text) | ("Integer", Type::Integer) | ("Decimal", Type::Decimal) | ("Float", Type::Float) => {
                None
            }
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
                    Diagnostic::error("type", span, format!("there is no conversion from `{name}` to `{target}`"))
                        .help("convert a text with `.toInteger()`, `.toDecimal()` or `.toFloat()`"),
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
            Some(builtin) => node(ExprKind::Builtin { builtin, args: vec![value] }, ty, span),
            // Same representation: only the nominal type changes.
            None => Expr { ty, ..value },
        }
    }

    /// `receiver` is the value before the dot of a method call.
    pub fn function_call(
        &mut self,
        function: usize,
        name: &str,
        receiver: Option<Expr>,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        if self.env.generics.contains_key(&function) {
            return self.generic_call(function, name, receiver, args, span);
        }
        let signature = self.env.signatures[function].clone();
        self.record_function(function, args);
        if let Some(native) = signature.native.clone().filter(|n| n.host.is_some()) {
            self.defaults = self.parameter_defaults(function, usize::from(receiver.is_some()));
            return self.host_call(native, &signature, receiver, name, args, span);
        }
        if signature.substitute {
            self.substitute(function, &signature.uses, span);
        }
        let guards = self.guards(&signature);
        for need in signature.uses.iter().filter(|_| !signature.substitute) {
            if !guards.iter().any(|g| g.0 == need.name) {
                self.require(need.clone(), span);
            }
        }
        let skipped = usize::from(receiver.is_some());
        let receiver = receiver.map(|r| if signature.mutable.first() == Some(&true) { self.lend(r) } else { r });
        self.lending = signature.mutable[skipped.min(signature.mutable.len())..].to_vec();
        self.defaults = self.parameter_defaults(function, skipped);
        // The one lambda whose first parameter is `mutable`: it has to be
        // written here, as no function type says so.
        if signature.native.as_ref().is_some_and(|n| n.symbol == "ray_bytes_parallelChunks") {
            let change = args.iter().find(|a| a.name.as_deref() == Some("change")).or_else(|| args.last());
            self.chunk_lambda =
                change.filter(|a| matches!(a.value.kind, ast::ExprKind::Lambda { .. })).map(|a| a.value.span);
            if self.chunk_lambda.is_none() {
                let message = format!("`{name}` takes its function written here: `(chunk, index) => ...`");
                self.error("mutability", span, message);
            }
        }
        let mut values = self.arguments(name, &signature.params[skipped..], args, span, false);
        self.chunk_lambda = None;
        values.splice(0..0, receiver);
        self.guard(&guards, &signature, &mut values, span);
        // Called here, not through the wrapper, so that a panic names this place.
        let kind = match signature.native.filter(|n| ray_hir::takes_location(&n.symbol)) {
            Some(native) => ExprKind::Native { symbol: native.symbol, args: values, describe: Vec::new(), hosts: None },
            None => ExprKind::Call { function, args: values },
        };
        let mut call = node(kind, signature.ret, span);
        call.fails = signature.fails;
        call
    }

    /// The name of a called function and the parameters named at the call.
    fn record_function(&mut self, function: usize, args: &[ast::Arg]) {
        let symbol = self.env.function_symbols.get(&function).copied();
        if let Some(at) = self.callee {
            self.env.record(at, symbol);
        }
        let signature = &self.env.signatures[function];
        let named: Vec<(Span, Span, String, String)> = args
            .iter()
            .filter_map(|a| {
                let (name, at) = (a.name.as_ref()?, a.name_span?);
                let i = signature.params.iter().position(|p| p.0 == *name)?;
                let detail = format!("{name}: {}", self.env.type_name(&signature.params[i].1));
                Some((at, signature.param_spans[i], name.clone(), detail))
            })
            .collect();
        for (at, definition, name, detail) in named {
            let symbol = self.env.declare_symbol(&name, SymbolKind::Parameter, Some(definition), detail);
            self.env.record(at, symbol);
        }
    }

    /// The field names written when a record is built.
    fn record_fields(&mut self, ty: usize, args: &[ast::Arg]) {
        for arg in args {
            let (Some(name), Some(at)) = (&arg.name, arg.name_span) else { continue };
            let symbol = self.env.member_symbol(ty, name, SymbolKind::Field);
            self.env.record(at, symbol);
        }
    }

    /// A native that reaches a host: it may be limited to the declared ones,
    /// so it is lowered here rather than through its wrapper.
    fn host_call(
        &mut self,
        native: Native,
        signature: &Signature,
        receiver: Option<Expr>,
        name: &str,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let position = native.host.unwrap_or(0);
        let wanted = signature.params[position].0.clone();
        let skipped = usize::from(receiver.is_some());
        let named = args.iter().find(|a| a.name.as_deref() == Some(&wanted));
        let written = named.or_else(|| args.get(position - skipped).filter(|a| a.name.is_none()));
        let hosts = self.require_network(written, &wanted, span);
        let mut values = self.arguments(name, &signature.params[skipped..], args, span, false);
        values.splice(0..0, receiver);
        let kind = ExprKind::Native { symbol: native.symbol, args: values, describe: Vec::new(), hosts: Some(hosts) };
        let mut call = node(kind, signature.ret.clone(), span);
        call.fails = signature.fails.clone();
        call
    }

    /// Checks a literal host now; returns the ones to enforce when it runs,
    /// empty when any is allowed.
    fn require_network(&mut self, written: Option<&ast::Arg>, param: &str, span: Span) -> Vec<String> {
        let allowed: Vec<String> = if self.uses.iter().any(|p| p.name == "network" && p.host.is_none()) {
            Vec::new()
        } else {
            self.uses.iter().filter(|p| p.name == "network").filter_map(|p| p.host.clone()).collect()
        };
        let host = written.and_then(|a| match &a.value.kind {
            ast::ExprKind::Text(segments) => match segments.first() {
                Some(ast::TextSegment::Literal(s)) if param == "url" => perms::literal_host(s, segments.len() == 1),
                Some(ast::TextSegment::Literal(s)) if segments.len() == 1 && param == "path" => {
                    Some(format!("unix:{s}"))
                }
                Some(ast::TextSegment::Literal(s)) if segments.len() == 1 => Some(s.to_lowercase()),
                _ => None,
            },
            _ => None,
        });
        match host {
            Some(host) => self.require(Perm { name: "network".into(), host: Some(host) }, span),
            // Unknown host: any declared host will do, enforced when it runs.
            None if allowed.is_empty() => self.require(Perm { name: "network".into(), host: None }, span),
            None => {
                self.env.record_used(self.function, &Perm { name: "network".into(), host: None });
                self.dynamic("network", written.map_or(span, |a| a.value.span));
            }
        }
        allowed
    }

    /// The module of a bundled library.
    pub fn library(&self, name: &str) -> Option<usize> {
        let input = self.env.input;
        input.modules.iter().position(|m| Some(m.package) == input.library_package && m.path == [name])
    }

    /// `value.name(...)` for a function of the module that declares the type
    /// of `value` and takes it first. Gives the receiver back otherwise.
    pub fn method_call(&mut self, receiver: Expr, name: &str, args: &[ast::Arg], span: Span) -> Result<Expr, Expr> {
        // Built-in types find their methods in the library named after them.
        if matches!(receiver.ty, Type::Bytes | Type::Text) {
            let library = if receiver.ty == Type::Bytes { "bytes" } else { "text" };
            let Some(module) = self.library(library) else { return Err(receiver) };
            let Some(symbol) = self.env.scopes[module].functions.get(name).copied() else { return Err(receiver) };
            if !symbol.public && module != self.module {
                return Err(receiver);
            }
            return Ok(self.function_call(symbol.item, name, Some(receiver), args, span));
        }
        // Through an interface, or a type parameter bounded by one.
        if let Type::Named(id) = receiver.ty {
            let bounded = match self.env.bounds.get(&id) {
                Some(Bound::Interface(interface)) => Some(*interface),
                _ => None,
            };
            let interface = bounded.unwrap_or(id);
            let method = self.env.interfaces.get(&interface).and_then(|i| i.methods.iter().find(|m| m.name == name));
            if let Some(dispatcher) = method.map(|m| m.dispatcher) {
                let receiver = Expr { ty: Type::Named(interface), ..receiver };
                return Ok(self.function_call(dispatcher, name, Some(receiver), args, span));
            }
        }
        // Numbers find theirs in `math`: those that take a number first.
        if matches!(receiver.ty, Type::Integer | Type::Decimal | Type::Float) {
            let Some(module) = self.library("math") else { return Err(receiver) };
            let Some(symbol) = self.env.scopes[module].functions.get(name).copied() else { return Err(receiver) };
            if !self.takes_first(symbol.item, &receiver.ty) || (!symbol.public && module != self.module) {
                return Err(receiver);
            }
            return Ok(self.function_call(symbol.item, name, Some(receiver), args, span));
        }
        let Type::Named(id) = receiver.ty else { return Err(receiver) };
        let declared = self.env.instance_of.get(&id).map_or(id, |(template, _)| *template);
        let Some(&module) = self.env.type_module.get(&declared) else { return Err(receiver) };
        let Some(symbol) = self.env.scopes[module].functions.get(name).copied() else { return Err(receiver) };
        let Some(function) = self.env.overload_for(symbol.item, declared) else { return Err(receiver) };
        let own = module == self.module || self.env.parents.get(&self.module) == Some(&module);
        if !symbol.public && !own && !self.env.in_instance {
            return Err(receiver);
        }
        Ok(self.function_call(function, name, Some(receiver), args, span))
    }

    /// `area(value)` where several functions are `area`: the first argument
    /// says which.
    fn overloaded_call(&mut self, function: usize, name: &str, args: &[ast::Arg], span: Span) -> Expr {
        let Some((first, rest)) = args.split_first() else {
            self.error("type", span, format!("`{name}` needs the value it works on"));
            return unknown(span);
        };
        let value = self.expr(&first.value, None);
        let chosen = match value.ty {
            Type::Named(ty) => self.env.overload_for(function, ty),
            _ => None,
        };
        let Some(chosen) = chosen else {
            if value.ty != Type::Unknown {
                let found = self.env.type_name(&value.ty);
                self.error("type", first.value.span, format!("there is no `{name}` for `{found}`"));
            }
            for arg in rest {
                self.expr(&arg.value, None);
            }
            return unknown(span);
        };
        self.function_call(chosen, name, Some(value), rest, span)
    }

    /// Whether `value.function()` can pass a `ty` as the first argument.
    pub fn takes_first(&self, function: usize, ty: &Type) -> bool {
        match self.env.signatures[function].params.first() {
            Some((_, Type::Named(parameter))) => self.env.bounds.contains_key(parameter),
            Some((_, parameter)) => parameter == ty,
            None => false,
        }
    }

    /// A function, record, wrapper or variant declared in Ray.
    fn user_call(&mut self, path: &[String], args: &[ast::Arg], name_span: Span, span: Span) -> Expr {
        let shown = path.join(".");
        if let Some(function) = self.env.lookup(self.module, path, |s| &s.functions) {
            if self.env.overloads.contains_key(&function) {
                return self.overloaded_call(function, &shown, args, span);
            }
            return self.function_call(function, &shown, None, args, span);
        }
        if let Some((ty, variant)) = self.env.lookup(self.module, path, |s| &s.variants) {
            return self.construct_variant(ty, variant, args, span);
        }
        if let Some(id) = self.env.lookup(self.module, path, |s| &s.types) {
            let symbol = self.env.type_symbol(id);
            if let Some(at) = self.callee {
                self.env.record(at, symbol);
            }
            self.record_fields(id, args);
            self.defaults = self.field_defaults(id, None);
            match self.env.program.types[id].kind.clone() {
                TypeKind::Record(fields) if self.env.generic_types.contains_key(&id) => {
                    let params: Vec<_> = fields.into_iter().map(|f| (f.name, f.ty)).collect();
                    let (ty, fields) = self.generic_data(id, &shown, &params, args, span);
                    return node(ExprKind::Record { ty, fields }, Type::Named(ty), span);
                }
                TypeKind::Record(fields) => {
                    let params: Vec<_> = fields.into_iter().map(|f| (f.name, f.ty)).collect();
                    let fields = self.arguments(&shown, &params, args, span, true);
                    return node(ExprKind::Record { ty: id, fields }, Type::Named(id), span);
                }
                TypeKind::Newtype(inner) => {
                    let params = [("value".to_string(), inner)];
                    let mut values = self.arguments(&shown, &params, args, span, false);
                    let value = values.pop().unwrap_or_else(|| unknown(span));
                    // A literal was judged when it took this type.
                    if let Some(refinement) = self.env.refined.get(&id) {
                        let made = Type::Optional(Box::new(Type::Named(id)));
                        let call = ExprKind::Call { function: refinement.make, args: vec![value] };
                        return node(call, made, span);
                    }
                    return Expr { ty: Type::Named(id), span, ..value };
                }
                TypeKind::Handle => {
                    self.error(
                        "type",
                        name_span,
                        format!("`{shown}` cannot be built: a function of its library opens it"),
                    );
                    return unknown(span);
                }
                TypeKind::Union(_) => {
                    self.error("type", name_span, format!("`{shown}` is a union: build one of its variants"));
                    return unknown(span);
                }
            }
        }
        let known = self.known_names();
        let mut d = Diagnostic::error("name", name_span, format!("`{shown}` does not exist")).label("not found").help(
            match self.env.exporter(self.module, &shown) {
                Some(help) => help,
                None => "check the name; if it lives in another module, import it and mark it `public`".into(),
            },
        );
        if path.len() == 1 && name_span.end - name_span.start > shown.len() as u32 {
            let at = Span { end: name_span.start + shown.len() as u32, ..name_span };
            d = d.did_you_mean(at, &shown, known.iter().map(String::as_str));
            d.span = at;
        }
        self.env.report(d);
        unknown(span)
    }

    pub fn construct_variant(&mut self, ty: usize, variant: usize, args: &[ast::Arg], span: Span) -> Expr {
        let TypeKind::Union(variants) = &self.env.program.types[ty].kind else { return unknown(span) };
        let name = variants[variant].name.clone();
        let params: Vec<_> = variants[variant].fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect();
        let symbol = self.env.member_symbol(ty, &name, SymbolKind::Variant);
        // Written alone, or before the arguments.
        // `f(Empty)` leaves `f` as the last callee: only one inside counts.
        let callee = self.callee.filter(|c| c.start >= span.start && c.end <= span.end);
        let end = callee.map_or(span.end, |c| c.end);
        let written = Span { start: end.saturating_sub(name.len() as u32), end, ..span };
        self.env.record(written, symbol);
        for arg in args {
            let (Some(field), Some(at)) = (&arg.name, arg.name_span) else { continue };
            let symbol = self.env.member_symbol(ty, &format!("{name}.{field}"), SymbolKind::Field);
            self.env.record(at, symbol);
        }
        self.defaults = self.field_defaults(ty, Some(variant));
        let (ty, fields) = if self.env.generic_types.contains_key(&ty) {
            self.generic_data(ty, &name, &params, args, span)
        } else {
            (ty, self.arguments(&name, &params, args, span, true))
        };
        node(ExprKind::Variant { ty, variant, fields }, Type::Named(ty), span)
    }

    /// Builds a value of a generic type: the concrete type and its fields.
    fn generic_data(
        &mut self,
        template: usize,
        name: &str,
        params: &[(String, Type)],
        args: &[ast::Arg],
        span: Span,
    ) -> (usize, Vec<Expr>) {
        let variables = self.env.generic_types[&template].clone();
        let mut bound = Bindings::new();
        // What the context expects fixes the types first.
        let hint = match self.hint.clone() {
            Some(Type::Optional(inner)) => Some(*inner),
            other => other,
        };
        if let Some(Type::Named(wanted)) = hint {
            if let Some((generic, types)) = self.env.instance_of.get(&wanted) {
                if *generic == template {
                    bound.extend(variables.iter().copied().zip(types.clone()));
                }
            }
        }
        let fields = self.inferred(name, params, &variables, &mut bound, args, span, true);
        let types = variables.iter().map(|v| bound.get(v).cloned().unwrap_or(Type::Unknown)).collect();
        (generics::instance(self.env, template, types), fields)
    }

    /// `receiver` is the already checked first argument of a method call.
    fn unwanted_types(&mut self, span: Span) {
        self.env.report(
            Diagnostic::error("type", span, "type arguments are inferred, not written")
                .note("`<...>` is only written when no parameter says what the type is")
                .help("remove `<...>`; annotate the variable if a type is still unknown"),
        );
    }

    pub fn generic_call(
        &mut self,
        function: usize,
        name: &str,
        receiver: Option<Expr>,
        args: &[ast::Arg],
        span: Span,
    ) -> Expr {
        let Some(generic) = self.env.generics.get(&function).cloned() else { return unknown(span) };
        self.record_function(function, args);
        let signature = self.env.signatures[function].clone();
        for need in &signature.uses {
            self.require(need.clone(), span);
        }
        // These two are about types that no signature can write.
        match signature.native.as_ref().map(|n| n.symbol.as_str()) {
            Some("ray_ffi_allocate") => return self.ffi_allocate(&signature, args, span),
            Some("ray_ffi_retain") => return self.ffi_retain(args, span),
            Some("ray_ffi_callback") => return self.ffi_callback(args, span),
            _ => {}
        }
        let mut bound = Bindings::new();
        if let Some(written) = self.written.take() {
            let said = signature.params.iter().any(|(_, ty)| generics::mentions(self.env, ty, &generic.params));
            if said || written.len() != generic.params.len() {
                self.unwanted_types(span);
            } else {
                for (param, written) in generic.params.iter().zip(&written) {
                    let ty = crate::types::resolve(self.env, self.module, written);
                    bound.insert(*param, ty);
                }
            }
        }
        if let Some(expected) = self.hint.clone() {
            generics::unify(self.env, &signature.ret, &expected, &generic.params, &mut bound);
        }
        let mut params = signature.params.clone();
        if let Some(receiver) = &receiver {
            let first = params.remove(0).1;
            generics::unify(self.env, &first, &receiver.ty, &generic.params, &mut bound);
        }
        let skipped = usize::from(receiver.is_some());
        let receiver = receiver.map(|r| if signature.mutable.first() == Some(&true) { self.lend(r) } else { r });
        self.lending = signature.mutable[skipped..].to_vec();
        self.defaults = self.parameter_defaults(function, skipped);
        let mut args = self.inferred(name, &params, &generic.params, &mut bound, args, span, false);
        if signature.native.as_ref().is_some_and(|n| n.symbol == "ray_state_of") {
            if let Some(held) = args.first().filter(|held| !crate::types::is_data(self.env, &held.ty)) {
                let message = format!("a `State` holds data only, not `{}`", self.env.type_name(&held.ty));
                let help = "keep functions, channels and other states outside it";
                self.env.report(Diagnostic::error("type", held.span, message).help(help));
            }
        }
        args.splice(0..0, receiver);
        let types: Vec<Type> = generic.params.iter().map(|p| bound.get(p).cloned().unwrap_or(Type::Unknown)).collect();
        if types.contains(&Type::Unknown) {
            return unknown(span);
        }
        for (variable, ty) in generic.params.iter().zip(&types) {
            let base = repr(self.env, ty);
            let (ok, wanted) = match self.env.bounds.get(variable) {
                Some(Bound::Number) => (self.env.is_number(&base) && self.env.unrefined(ty.clone()) == *ty, "a number"),
                Some(Bound::Ordered) => (self.env.is_ordered(&base), "a number or a text"),
                Some(Bound::Interface(interface)) => {
                    (crate::interfaces::satisfies(self.env, ty, *interface), "a type of that interface")
                }
                None => (true, ""),
            };
            if !ok {
                let found = self.env.type_name(ty);
                self.error("type", span, format!("`{name}` needs {wanted}, not `{found}`"));
                return unknown(span);
            }
        }
        if signature.native.as_ref().is_some_and(|n| n.symbol == super::reflect::FIELDS) {
            let record = matches!(types.first(), Some(Type::Named(id))
                if matches!(self.env.program.types[*id].kind, TypeKind::Record(_)));
            let open = types.iter().any(|t| generics::mentions(self.env, t, &self.env.opaques));
            if !record && !open {
                let found = types.first().map(|t| self.env.type_name(t)).unwrap_or_default();
                self.error("type", span, format!("`reflect.fields` describes a record, not `{found}`"));
            }
        }
        let function_instance = generics::instantiate(self.env, function, &types);
        let instance = generics::signature(self.env, function, &types);
        let mut call = node(ExprKind::Call { function: function_instance, args }, instance.ret, span);
        call.fails = instance.fails;
        call
    }

    pub fn arguments(
        &mut self,
        callee: &str,
        params: &[(String, Type)],
        args: &[ast::Arg],
        span: Span,
        is_data: bool,
    ) -> Vec<Expr> {
        self.inferred(callee, params, &[], &mut Bindings::new(), args, span, is_data)
    }

    /// Matches arguments with parameters, filling in the type `variables`.
    /// Names are required whenever two parameters share a type.
    #[allow(clippy::too_many_arguments)]
    fn inferred(
        &mut self,
        callee: &str,
        params: &[(String, Type)],
        variables: &[usize],
        bound: &mut Bindings,
        args: &[ast::Arg],
        span: Span,
        is_data: bool,
    ) -> Vec<Expr> {
        // Taken at once: the arguments may hold calls of their own.
        let lending = std::mem::take(&mut self.lending);
        let defaults = std::mem::take(&mut self.defaults);
        let default = |i: usize| defaults.get(i).copied().flatten();
        let mut slots: Vec<Option<&ast::Arg>> = params.iter().map(|_| None).collect();
        let mut named_seen = false;
        let positional = args.iter().filter(|a| a.name.is_none()).count();
        let mut counted = false;
        // Once one positional argument gets a name, those after it need theirs.
        let mut naming = false;
        for (position, arg) in args.iter().enumerate() {
            if arg.name.is_none() && positional > params.len() && position >= params.len() {
                if !std::mem::replace(&mut counted, true) {
                    let what = if is_data { "field" } else { "argument" };
                    let plural = if params.len() == 1 { "" } else { "s" };
                    let message =
                        format!("`{callee}` takes {} {what}{plural}, but {} were given", params.len(), args.len());
                    let list = params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ");
                    self.env.report(
                        Diagnostic::error("type", arg.value.span, message)
                            .label("one too many")
                            .help(format!("it takes: ({list})")),
                    );
                }
                continue;
            }
            let index = match &arg.name {
                Some(name) => {
                    named_seen = true;
                    params.iter().position(|p| p.0 == *name)
                }
                None if !named_seen => (position < params.len()).then_some(position),
                None => None,
            };
            let Some(index) = index else {
                if matches!(arg.value.kind, ast::ExprKind::Children(_)) {
                    let message = format!("`{callee}` takes no block: it has no `children`");
                    self.error("type", arg.value.span, message);
                    continue;
                }
                let what = if is_data { "field" } else { "parameter" };
                let names = params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ");
                self.env.report(
                    Diagnostic::error("type", arg.value.span, format!("`{callee}` has no such {what}"))
                        .help(format!("they are: ({names}); positional arguments go before named ones")),
                );
                continue;
            };
            let (name, ty) = &params[index];
            let conventional = in_conventional_pair(params, index);
            // A bare type parameter says nothing about which value is which.
            let generic = !is_data && matches!(ty, Type::Named(id) if variables.contains(id));
            let shared = !conventional && !generic && params.iter().filter(|p| p.1 == *ty).count() > 1;
            if arg.name.is_none() && (shared || naming) {
                naming = true;
                let why =
                    if shared { "two parameters share a type" } else { "positional arguments go before named ones" };
                self.env.report(
                    Diagnostic::error("name", arg.value.span, format!("name the argument `{name}`"))
                        .help(why)
                        .fix(Span { end: arg.value.span.start, ..arg.value.span }, format!("{name}: ")),
                );
            }
            if slots[index].is_some() {
                self.error("type", arg.value.span, format!("`{name}` is passed twice"));
            }
            slots[index] = Some(arg);
        }
        let missing: Vec<&str> = (params.iter().zip(&slots).enumerate())
            .filter(|(i, (_, s))| s.is_none() && default(*i).is_none())
            .map(|(_, (p, _))| p.0.as_str())
            .collect();
        if !missing.is_empty() {
            self.error("type", span, format!("`{callee}` is missing: {}", missing.join(", ")));
        }

        self.describe_call(callee, params, args, &slots, span);
        let mut values: Vec<Option<Expr>> = params.iter().map(|_| None).collect();
        // Other arguments type the parameters of anonymous functions, and
        // those can tell what an empty `[]`, `Map()` or `none` holds.
        for pass in 0..3 {
            for (i, arg) in slots.iter().enumerate() {
                let Some(arg) = arg else { continue };
                if turn(&arg.value) != pass {
                    continue;
                }
                values[i] = Some(self.argument(&arg.value, &params[i].1, variables, bound));
            }
        }
        if let Some(unbound) = variables.iter().find(|v| !bound.contains_key(v)) {
            // Something unknown was already reported: this would only repeat it.
            let reported = !self.env.diagnostics.is_empty()
                && (values.iter().flatten().any(|v| generics::unknown_inside(&v.ty))
                    || self.hint.as_ref().is_some_and(generics::unknown_inside));
            if missing.is_empty() && !reported {
                let name = self.env.program.types[*unbound].name.clone();
                self.env.report(
                    Diagnostic::error("type", span, format!("cannot infer the type parameter `{name}`"))
                        .help("annotate the variable that receives the result"),
                );
            }
        }
        for (i, value) in values.iter_mut().enumerate() {
            if let (None, Some((module, written))) = (slots[i], default(i)) {
                *value = Some(self.default_value(module, written, &params[i].1, span));
            }
        }
        let mut values: Vec<Expr> = values.into_iter().map(|v| v.unwrap_or_else(|| unknown(span))).collect();
        let mut lent = Vec::new();
        for (i, arg) in slots.iter().enumerate() {
            let Some(arg) = arg else { continue };
            let wanted = lending.get(i) == Some(&true);
            let at = arg.value.span;
            if wanted && !arg.mutable {
                self.env.report(
                    Diagnostic::error("mutability", at, format!("`{callee}` changes `{}`", params[i].0))
                        .help("write `mutable` before the variable")
                        .fix(Span { end: at.start, ..at }, "mutable "),
                );
            } else if !wanted && arg.mutable {
                self.error("mutability", at, format!("`{callee}` does not change `{}`: remove `mutable`", params[i].0));
            }
            if wanted {
                let value = std::mem::replace(&mut values[i], unknown(at));
                values[i] = self.lend(value);
                if let ExprKind::Ref(id) = values[i].kind {
                    if lent.contains(&id) {
                        self.error("mutability", at, "the same variable cannot be lent twice to one call");
                    }
                    lent.push(id);
                }
            }
        }
        values
    }

    /// `ffi.allocate<T>(count)`: `T` is a C type, and the result points at it.
    fn ffi_allocate(&mut self, signature: &Signature, args: &[ast::Arg], span: Span) -> Expr {
        let written = self.written.take().unwrap_or_default();
        let [written] = written.as_slice() else {
            self.error("ffi", span, "write what to allocate, as in `ffi.allocate<Signed32>()`");
            return unknown(span);
        };
        let to = crate::foreign::pointee(self.env, self.module, written);
        let values = match args {
            [] => vec![node(ExprKind::Integer(1), Type::Integer, span)],
            _ => self.inferred("allocate", &signature.params, &[], &mut Bindings::new(), args, span, false),
        };
        let Some(to) = to else { return unknown(span) };
        if matches!(to, CType::Opaque(_) | CType::Unit) {
            self.error("ffi", written.span, "only C knows how large this is: it cannot be allocated from Ray");
            return unknown(span);
        }
        let kind = ExprKind::Builtin { builtin: Builtin::PointerAllocate, args: values };
        node(kind, Type::Pointer(Box::new(to)), span)
    }

    /// `ffi.retain(function)`: the function outlives the call that hands it to C.
    fn ffi_retain(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        let [arg] = args else {
            self.error("ffi", span, "`ffi.retain` takes one function");
            return unknown(span);
        };
        let expected = match self.hint.take() {
            Some(Type::Pointer(to)) => match *to {
                CType::Function(function) => Some(*function),
                _ => None,
            },
            _ => None,
        };
        let function = self.expr(&arg.value, expected.as_ref());
        match &function.ty {
            Type::Function(_, _, None) => {}
            Type::Unknown => return unknown(span),
            _ => {
                let found = self.env.type_name(&function.ty);
                self.error("ffi", function.span, format!("C can only call a function that cannot fail, not `{found}`"));
                return unknown(span);
            }
        }
        let ty = Type::Pointer(Box::new(CType::Function(Box::new(function.ty.clone()))));
        let kind = ExprKind::Builtin { builtin: Builtin::Retain, args: vec![function] };
        node(kind, ty, span)
    }

    /// `ffi.callback<F>()` and `ffi.callback<F>(function)`: the address C calls.
    fn ffi_callback(&mut self, args: &[ast::Arg], span: Span) -> Expr {
        let written = self.written.take().unwrap_or_default();
        let [written] = written.as_slice() else {
            self.error("ffi", span, "write the C signature, as in `ffi.callback<(Signed32, UserData) => Unit>()`");
            return unknown(span);
        };
        if !written.path.is_empty() {
            self.error("ffi", written.span, "a C signature is written as `(Signed32) => Unit`");
            return unknown(span);
        }
        let Some((params, result)) = crate::foreign::callback(self.env, self.module, written) else {
            return unknown(span);
        };
        let data = params.iter().filter(|p| **p == CType::UserData).count();
        if data > 1 || args.len() != 1 - data.min(1) {
            let message = "give a function when the signature has no `UserData`, and none when it has one";
            self.error("ffi", span, message);
            return unknown(span);
        }
        let signature = CType::Callback(params, result);
        let marker = node(ExprKind::Integer(0), Type::Pointer(Box::new(signature.clone())), span);
        let mut values = vec![marker];
        if let [arg] = args {
            let expected = signature.ray();
            let function = self.expr(&arg.value, Some(&expected));
            let lone = matches!(&function.kind, ExprKind::Closure { captures, .. } if captures.is_empty());
            if !lone || !matches!(function.ty, Type::Function(_, _, None)) {
                let message = "give a function that captures nothing and cannot fail: use `ffi.retain` otherwise";
                self.error("ffi", function.span, message);
                return unknown(span);
            }
            values.push(self.coerce(function, &expected));
        }
        let kind = ExprKind::Builtin { builtin: Builtin::CCallback, args: values };
        node(kind, Type::Pointer(Box::new(CType::Unit)), span)
    }

    fn parameter_defaults(&self, function: usize, skipped: usize) -> Vec<Option<(usize, &'a ast::Expr)>> {
        let Some(&(module, f)) = self.env.defaults.get(&function) else { return Vec::new() };
        let visible = f.params.iter().filter(|p| f.foreign.is_none() || !crate::foreign::hidden(p));
        visible.skip(skipped).map(|p| p.default.as_ref().map(|d| (module, d))).collect()
    }

    fn field_defaults(&self, ty: usize, variant: Option<usize>) -> Vec<Option<(usize, &'a ast::Expr)>> {
        let Some(&(module, fields)) = self.env.field_defaults.get(&(ty, variant)) else { return Vec::new() };
        fields.iter().map(|f| f.default.as_ref().map(|d| (module, d))).collect()
    }

    /// The permissions of a library function that this caller has only in
    /// part: the permission, the check to run and what it allows.
    fn guards(&self, signature: &Signature) -> Vec<(&'static str, &'static str, Vec<String>)> {
        let mut out = Vec::new();
        if Some(signature.package) != self.env.input.library_package {
            return out;
        }
        for (name, check, params) in [
            ("files", "ray_guard_path", &["path", "from", "to", "certificate", "key"][..]),
            ("process", "ray_guard_program", &["program"][..]),
        ] {
            let needed = signature.uses.iter().any(|p| p.name == name);
            let free = self.uses.iter().any(|p| p.name == name && p.host.is_none());
            let allowed: Vec<String> =
                self.uses.iter().filter(|p| p.name == name).filter_map(|p| p.host.clone()).collect();
            // A function that names no path could reach any file.
            let checkable = name == "process" || signature.params.iter().any(|p| params.contains(&p.0.as_str()));
            if needed && !free && !allowed.is_empty() && checkable {
                out.push((name, check, allowed));
            }
        }
        out
    }

    /// Wraps the arguments that say what is reached in their run time check.
    fn guard(
        &mut self,
        guards: &[(&'static str, &'static str, Vec<String>)],
        signature: &Signature,
        values: &mut [Expr],
        span: Span,
    ) {
        for (permission, check, allowed) in guards {
            let params: &[&str] =
                if *permission == "files" { &["path", "from", "to", "certificate", "key"] } else { &["program"] };
            for (value, (name, _)) in values.iter_mut().zip(&signature.params) {
                if !params.contains(&name.as_str()) {
                    continue;
                }
                // What is written here is checked now.
                if let ExprKind::Text(text) = &value.kind {
                    self.require(Perm { name: (*permission).into(), host: Some(text.clone()) }, value.span);
                } else {
                    self.env.record_used(self.function, &Perm { name: (*permission).into(), host: None });
                    self.dynamic(permission, value.span);
                }
                let inner = std::mem::replace(value, unknown(span));
                let ty = inner.ty.clone();
                let at = inner.span;
                let kind = ExprKind::Guard { value: Box::new(inner), check, allowed: allowed.clone() };
                *value = node(kind, ty, at);
            }
        }
    }

    /// The variable itself, for a parameter that changes it.
    fn lend(&mut self, value: Expr) -> Expr {
        if value.ty == Type::Unknown {
            return value;
        }
        match value.kind {
            ExprKind::Local { id, .. } if self.local(id).mutable => {
                self.pin(id);
                node(ExprKind::Ref(id), Type::Integer, value.span)
            }
            _ => {
                self.error("mutability", value.span, "only a `mutable` variable of the same type can be changed here");
                value
            }
        }
    }

    /// For signature help, parameter hints and the names that can be written
    /// at the cursor.
    fn describe_call(
        &mut self,
        callee: &str,
        params: &[(String, Type)],
        args: &[ast::Arg],
        slots: &[Option<&ast::Arg>],
        span: Span,
    ) {
        if self.env.index.is_none() {
            return;
        }
        let shown: Vec<String> = params.iter().map(|(n, t)| format!("{n}: {}", self.env.type_name(t))).collect();
        let arguments =
            slots.iter().enumerate().filter_map(|(i, arg)| arg.map(|a| (a.value.span, i, a.name.is_some()))).collect();
        let label = format!("{callee}({})", shown.join(", "));
        self.env.record_call(Call { span, label, parameters: shown.clone(), arguments, documentation: None });
        let typing = args.iter().any(|a| {
            a.name.as_deref() == Some(CURSOR) || matches!(&a.value.kind, ast::ExprKind::Name(n) if n == CURSOR)
        });
        if typing {
            for (i, (name, _)) in params.iter().enumerate() {
                if slots[i].is_some_and(|a| a.name.is_some()) {
                    continue;
                }
                self.env.offer(Item {
                    label: format!("{name}:"),
                    kind: SymbolKind::Field,
                    detail: shown[i].clone(),
                    documentation: None,
                    insert: Some(format!("{name}: $0")),
                    import: None,
                });
            }
        }
    }

    fn argument(&mut self, value: &ast::Expr, pattern: &Type, variables: &[usize], bound: &mut Bindings) -> Expr {
        if variables.is_empty() {
            return self.expr(value, Some(pattern));
        }
        let known = generics::substitute(self.env, pattern, bound);
        if !generics::mentions(self.env, &known, variables) {
            return self.expr(value, Some(&known));
        }
        // Only an anonymous function can use a partly known type.
        let partial = matches!(value.kind, ast::ExprKind::Lambda { .. }).then(|| {
            let unknown = variables.iter().map(|v| (*v, Type::Unknown)).collect();
            generics::substitute(self.env, &known, &unknown)
        });
        // Not coerced: the expected type is incomplete. Lambdas cannot fail.
        let checked = match &partial {
            Some(partial) => self.expr_raw(value, Some(partial)),
            None => self.expr(value, None),
        };
        generics::unify(self.env, pattern, &checked.ty, variables, bound);
        let known = generics::substitute(self.env, pattern, bound);
        if generics::mentions(self.env, &known, variables) {
            checked
        } else {
            self.coerce(checked, &known)
        }
    }
}

/// When an argument is checked, so that types flow to where they are missing.
fn turn(value: &ast::Expr) -> usize {
    match &value.kind {
        ast::ExprKind::Lambda { .. } => 1,
        ast::ExprKind::None => 2,
        ast::ExprKind::List(items) if items.is_empty() => 2,
        ast::ExprKind::Map(entries) if entries.is_empty() => 2,
        _ => 0,
    }
}
