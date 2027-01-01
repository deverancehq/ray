//! `match`: exhaustiveness and bindings.
use super::context::FnContext;
use crate::env::ModuleRef;
use crate::index::{SymbolKind, CURSOR};
use crate::types::{self, repr};
use ray_hir::{Block, Expr, Stmt, Type, TypeKind, UnionArm};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast::{self, PatternKind as P};

/// Arms over the variants of a union, being collected.
#[derive(Default)]
struct Variants {
    arms: Vec<UnionArm>,
    covered: Vec<bool>,
    wildcard: bool,
}

impl FnContext<'_, '_> {
    pub fn match_stmt(&mut self, subject: &ast::Expr, arms: &[ast::Arm], span: Span) -> Option<Stmt> {
        // A fallible call is matched as it is, errors included. `try` keeps its
        // one meaning: propagate, and match what is left.
        let subject = match &subject.kind {
            ast::ExprKind::Try { value, or_fail: None } => {
                let call = self.expr_raw(value, None);
                if self.mentions_error(&call, arms) {
                    let written = Span { end: value.span.start, ..subject.span };
                    self.env.report(
                        Diagnostic::error("error", written, "`match` handles errors itself: remove `try`")
                            .help("write `match call() { ... }`")
                            .fix(written, ""),
                    );
                    return self.match_result(call, arms, span);
                }
                self.propagate(call, None, value.span, subject.span)
            }
            _ => {
                let value = self.expr_raw(subject, None);
                if value.fails.is_some() {
                    return self.match_result(value, arms, span);
                }
                value
            }
        };
        match repr(self.env, &subject.ty) {
            Type::Optional(inner) => Some(self.match_optional(subject, *inner, arms, span)),
            Type::Named(id) if matches!(self.env.program.types[id].kind, TypeKind::Union(_)) => {
                let mut variants = self.variants(id);
                for arm in arms {
                    if !self.variant_arm(&mut variants, id, arm) {
                        self.bad_arm(arm, "use `Variant(...)` or `_`");
                    }
                }
                self.exhaustive(&variants, id, span);
                Some(Stmt::MatchUnion { subject, arms: variants.arms })
            }
            Type::Integer | Type::Text | Type::Boolean => Some(self.match_literal(subject, arms, span)),
            Type::Unknown => {
                for arm in arms {
                    self.arm_block(&arm.body);
                }
                None
            }
            _ => {
                let ty = self.env.type_name(&subject.ty);
                self.error("match", subject.span, format!("`match` does not work on `{ty}`"));
                None
            }
        }
    }

    fn bad_arm(&mut self, arm: &ast::Arm, help: &str) {
        self.env.report(Diagnostic::error("match", arm.pattern.span, "invalid pattern here").help(help));
        self.arm_block(&arm.body);
    }

    pub(super) fn bound_block(&mut self, name: &str, at: Span, ty: Type, body: &ast::Block) -> (Option<usize>, Block) {
        self.open();
        let local = (name != "_").then(|| self.declare(name, at, ty, false, false));
        let mut block = self.arm_block(body);
        block.locals.extend(self.close());
        (local, block)
    }

    fn match_optional(&mut self, subject: Expr, inner: Type, arms: &[ast::Arm], span: Span) -> Stmt {
        let mut some = None;
        let mut none = None;
        for arm in arms {
            if is_cursor(&arm.pattern) {
                self.offer_optional_arms(&inner);
                continue;
            }
            match &arm.pattern.kind {
                P::None if none.is_none() => none = Some(self.arm_block(&arm.body)),
                P::Typed { name, ty } if some.is_none() => {
                    let ty = types::resolve(self.env, self.module, ty);
                    if ty != inner && ty != Type::Unknown {
                        let want = self.env.type_name(&inner);
                        self.error("match", arm.pattern.span, format!("the value here is `{want}`"));
                    }
                    some = Some(self.bound_block(name, arm.pattern.span, inner.clone(), &arm.body));
                }
                P::Wildcard if some.is_none() => some = Some((None, self.arm_block(&arm.body))),
                P::Wildcard if none.is_none() => none = Some(self.arm_block(&arm.body)),
                _ => self.bad_arm(arm, "cover a `T?` with `name: T => ...` and `none => ...`"),
            }
        }
        if some.is_none() || none.is_none() {
            let missing = if none.is_none() { "none" } else { "name: Type" };
            self.error("match", span, format!("incomplete `match`: missing `{missing}`"));
        }
        let (binding, some) = some.unwrap_or_default();
        Stmt::MatchOptional { subject, binding, some, none: none.unwrap_or_default() }
    }

    fn variants(&self, id: usize) -> Variants {
        let count = match &self.env.program.types[id].kind {
            TypeKind::Union(v) => v.len(),
            _ => 0,
        };
        Variants { covered: vec![false; count], ..Default::default() }
    }

    /// Returns false when the pattern is not a variant or wildcard.
    fn variant_arm(&mut self, out: &mut Variants, id: usize, arm: &ast::Arm) -> bool {
        let TypeKind::Union(variants) = self.env.program.types[id].kind.clone() else { return false };
        let (variant, bindings): (Option<usize>, &[(String, Span)]) = match &arm.pattern.kind {
            P::Wildcard => (None, &[]),
            P::Variant { path, bindings } => {
                let name = path.last().map(String::as_str).unwrap_or_default();
                if name == CURSOR {
                    self.offer_arms(id);
                    return true;
                }
                let before: usize = path[..path.len().saturating_sub(1)].iter().map(|p| p.len() + 1).sum();
                let start = arm.pattern.span.start + before as u32;
                let symbol = self.env.member_symbol(id, name, SymbolKind::Variant);
                self.env.record(Span { start, end: start + name.len() as u32, ..arm.pattern.span }, symbol);
                if path.len() > 1 {
                    // `module.Variant`: the prefix counts as used.
                    self.env.used_imports.insert((self.module, path[0].clone()));
                    self.env.record_prefix(self.module, &path[0], arm.pattern.span);
                }
                let Some(index) = variants.iter().position(|v| v.name == name) else {
                    let names: Vec<&str> = variants.iter().map(|v| v.name.as_str()).collect();
                    let at = Span { end: arm.pattern.span.start + name.len() as u32, ..arm.pattern.span };
                    self.env.report(
                        Diagnostic::error("match", arm.pattern.span, format!("there is no variant `{name}`"))
                            .note(format!("the variants are: {}", names.join(", ")))
                            .did_you_mean(at, name, names.iter().copied()),
                    );
                    // Its names still exist, so the body is not reported as well.
                    self.open();
                    for (binding, at) in bindings {
                        if binding != "_" {
                            self.declare(binding, *at, Type::Unknown, false, false);
                        }
                    }
                    self.arm_block(&arm.body);
                    self.close();
                    return true;
                };
                (Some(index), bindings)
            }
            _ => return false,
        };
        if out.wildcard || variant.is_some_and(|v| out.covered[v]) {
            self.error("match", arm.pattern.span, "this case is already covered");
        }
        match variant {
            Some(v) => out.covered[v] = true,
            None => out.wildcard = true,
        }
        let fields = variant.map(|v| variants[v].fields.clone()).unwrap_or_default();
        if !bindings.is_empty() && bindings.len() != fields.len() {
            let n = fields.len();
            self.error("match", arm.pattern.span, format!("the variant has {n} fields (use `_` to ignore one)"));
        }
        self.open();
        let locals = bindings
            .iter()
            .zip(&fields)
            .map(|((name, at), f)| (name != "_").then(|| self.declare(name, *at, f.ty.clone(), false, false)))
            .collect();
        let mut body = self.arm_block(&arm.body);
        body.locals.extend(self.close());
        out.arms.push(UnionArm { variant, bindings: locals, body });
        true
    }

    fn exhaustive(&mut self, seen: &Variants, id: usize, span: Span) {
        if seen.wildcard {
            return;
        }
        let TypeKind::Union(variants) = &self.env.program.types[id].kind else { return };
        let missing: Vec<_> = variants.iter().zip(&seen.covered).filter(|(_, c)| !**c).map(|(v, _)| v).collect();
        if missing.is_empty() {
            return;
        }
        let names = missing.iter().map(|v| v.name.as_str()).collect::<Vec<_>>().join(", ");
        // The arms to write, ready to paste.
        let arms = missing.iter().map(|v| {
            let fields = v.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
            let fields = if fields.is_empty() { fields } else { format!("({fields})") };
            format!("`{}{fields} => ...`", v.name)
        });
        let help = format!("add {}, or `_ => ...` for the rest", arms.collect::<Vec<_>>().join(", "));
        let first_line = Span { end: span.start + "match".len() as u32, ..span };
        self.env.report(
            Diagnostic::error("match", first_line, format!("incomplete `match`: missing {names}"))
                .label("not every case is covered")
                .help(help),
        );
    }

    /// Whether some arm is about the error of `call`.
    fn mentions_error(&mut self, call: &Expr, arms: &[ast::Arm]) -> bool {
        let Some(error) = call.fails.clone() else { return false };
        let variants: Vec<String> = match &error {
            Type::Named(id) => match &self.env.program.types[*id].kind {
                TypeKind::Union(v) => v.iter().map(|v| v.name.clone()).collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        arms.iter().any(|arm| match &arm.pattern.kind {
            P::Variant { path, .. } => path.last().is_some_and(|name| variants.contains(name)),
            // Binding the success value by its own type only makes sense here too.
            P::Typed { ty, .. } => {
                let ty = types::resolve(self.env, self.module, ty);
                ty == error || ty == call.ty
            }
            _ => false,
        })
    }

    fn match_result(&mut self, call: Expr, arms: &[ast::Arm], span: Span) -> Option<Stmt> {
        let error_type = call.fails.clone()?;
        let error_id = match &error_type {
            Type::Named(id) if matches!(self.env.program.types[*id].kind, TypeKind::Union(_)) => Some(*id),
            _ => None,
        };
        let mut variants = error_id.map(|id| self.variants(id)).unwrap_or_default();
        let mut success = None;
        let mut errors_handled = false;
        for arm in arms {
            if is_cursor(&arm.pattern) {
                if let Some(id) = error_id {
                    self.offer_arms(id);
                }
                continue;
            }
            if let P::Typed { name, ty } = &arm.pattern.kind {
                let ty = types::resolve(self.env, self.module, ty);
                if ty == call.ty && success.is_none() {
                    success = Some(self.bound_block(name, arm.pattern.span, ty, &arm.body));
                } else if ty == error_type && !errors_handled {
                    let (local, body) = self.bound_block(name, arm.pattern.span, ty, &arm.body);
                    variants.arms.push(UnionArm { variant: None, bindings: vec![local], body });
                    variants.wildcard = true;
                    errors_handled = true;
                } else {
                    self.bad_arm(arm, "the type must be that of the result or of the error");
                }
                continue;
            }
            if matches!(arm.pattern.kind, P::Wildcard) {
                if success.is_none() && call.ty == Type::Unit {
                    success = Some((None, self.arm_block(&arm.body)));
                    continue;
                }
                if success.is_none() && (variants.wildcard || all_covered(&variants)) {
                    success = Some((None, self.arm_block(&arm.body)));
                    continue;
                }
                let body = self.arm_block(&arm.body);
                variants.arms.push(UnionArm { variant: None, bindings: Vec::new(), body });
                variants.wildcard = true;
                errors_handled = true;
                continue;
            }
            match error_id {
                Some(id) if self.variant_arm(&mut variants, id, arm) => {}
                _ => self.bad_arm(
                    arm,
                    "use `name: Type`, a variant of the error or `_`; to match the value itself, write `match try ...`",
                ),
            }
        }
        if success.is_none() {
            let help = if call.ty == Type::Unit {
                "add `_ => ...`".to_string()
            } else {
                let (ty, import) = self.writable(&call.ty);
                format!("{import}add `name: {ty} => ...`")
            };
            self.env.report(Diagnostic::error("match", span, "missing the success case").help(help));
        }
        match error_id {
            Some(id) => self.exhaustive(&variants, id, span),
            None if !variants.wildcard => {
                let (ty, import) = self.writable(&error_type);
                self.env.report(
                    Diagnostic::error("match", span, "missing the error case")
                        .help(format!("{import}add `error: {ty} => ...`, or write `match try ...` to propagate it")),
                );
            }
            None => {}
        }
        let (ok, success) = success.unwrap_or_default();
        Some(Stmt::MatchResult { call, ok, success, arms: variants.arms })
    }

    /// The name of `ty` as this module can write it, and what to do first if
    /// it cannot yet.
    fn writable(&mut self, ty: &Type) -> (String, String) {
        let full = self.env.type_name(ty);
        let Type::Named(id) = *ty else { return (full, String::new()) };
        let short = full.rsplit('.').next().unwrap_or(&full).to_string();
        let named = self.env.lookup(self.module, std::slice::from_ref(&short), |s| &s.types);
        if named == Some(id) {
            return (short, String::new());
        }
        let declares = |target: usize| self.env.scopes[target].types.get(&short).is_some_and(|s| s.item == id);
        let prefixed = self.env.imports[self.module].iter().find(|(_, &(ModuleRef::User(target), _))| declares(target));
        if let Some((prefix, _)) = prefixed {
            return (format!("{prefix}.{short}"), String::new());
        }
        let input = self.env.input;
        let module = &input.modules[self.module];
        let from = module.ast.imports.iter().find(|import| {
            let target = crate::collect::resolve_import(input, module.package, &import.path);
            matches!(target, Some(ModuleRef::User(target)) if declares(target))
        });
        let Some(from) = from else { return (full, String::new()) };
        let path = from.path.join(".");
        match from.path.last() {
            // Another type goes by that name here: only the prefix tells them apart.
            Some(prefix) if named.is_some() => (format!("{prefix}.{short}"), format!("add `import {path}`, then ")),
            _ => (short.clone(), format!("add `{short}` to the braces of `import {path}`, then ")),
        }
    }

    fn match_literal(&mut self, subject: Expr, arms: &[ast::Arm], span: Span) -> Stmt {
        let mut cases = Vec::new();
        let mut default = None;
        for arm in arms {
            match &arm.pattern.kind {
                P::Literal(e) => {
                    let value = self.expr(e, Some(&subject.ty));
                    cases.push((value, self.arm_block(&arm.body)));
                }
                P::Wildcard if default.is_none() => default = Some(self.arm_block(&arm.body)),
                _ => self.bad_arm(arm, "use a literal or `_`"),
            }
        }
        if default.is_none() {
            self.env.report(Diagnostic::error("match", span, "incomplete `match`").help("add `_ => ...`"));
        }
        Stmt::MatchLiteral { subject, arms: cases, default: default.unwrap_or_default() }
    }
}

fn is_cursor(pattern: &ast::Pattern) -> bool {
    matches!(&pattern.kind, P::Variant { path, .. } if path == &[CURSOR])
}

fn all_covered(v: &Variants) -> bool {
    !v.covered.is_empty() && v.covered.iter().all(|c| *c)
}
