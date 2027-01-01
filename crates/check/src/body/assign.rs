//! Declarations, assignments and in-place mutation.
use super::context::FnContext;
use super::expr::{node, unknown};
use crate::types::repr;
use ray_hir::{Expr, ExprKind, Place, Proj, Stmt, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast;

impl FnContext<'_, '_> {
    pub fn declare_stmt(
        &mut self,
        name: &str,
        name_span: Span,
        mutable: bool,
        ty: Option<&ast::TypeExpr>,
        value: &ast::Expr,
    ) -> Stmt {
        let annotated = ty.map(|t| crate::types::resolve(self.env, self.module, t));
        let written = annotated.is_some();
        let value = self.expr(value, annotated.as_ref());
        let ty = annotated.unwrap_or_else(|| value.ty.clone());
        if !written && ty != Type::Unknown && name != "_" {
            let shown = self.env.type_name(&ty);
            if let Some(index) = self.env.indexing() {
                index.type_hints.push((name_span, shown));
            }
        }
        if ty == Type::Unit {
            self.error("type", value.span, "this returns no value");
        }
        let local = self.declare(name, name_span, ty, mutable, true);
        Stmt::Let { local, value }
    }

    pub fn assign_stmt(&mut self, target: &ast::Expr, value: &ast::Expr) -> Stmt {
        if let ast::ExprKind::Name(name) = &target.kind {
            if name == "_" {
                return Stmt::Expr(self.expr(value, None));
            }
            if self.find(name).is_none() {
                return self.declare_stmt(name, target.span, false, None, value);
            }
        }
        let Some(place) = self.place(target) else {
            return Stmt::Expr(self.expr(value, None));
        };
        let value = self.expr(value, Some(&place.ty));
        Stmt::Assign { place, value }
    }

    /// A location rooted at a mutable variable.
    pub fn place(&mut self, e: &ast::Expr) -> Option<Place> {
        match &e.kind {
            ast::ExprKind::Name(name) => {
                let Some(local) = self.find(name) else {
                    let known = self.known_names();
                    self.env.report(
                        Diagnostic::error("name", e.span, format!("`{name}` does not exist")).did_you_mean(
                            e.span,
                            name,
                            known.iter().map(String::as_str),
                        ),
                    );
                    return None;
                };
                let info = self.local(local).clone();
                if self.is_capture(local) {
                    self.env.report(
                        Diagnostic::error("mutability", e.span, format!("`{name}` is captured and read-only here"))
                            .help("return the new value from the anonymous function instead"),
                    );
                } else if !info.mutable {
                    let mut d = Diagnostic::error("mutability", e.span, format!("`{name}` is not mutable"))
                        .label("changed here");
                    match self.declaration(local) {
                        Some((at, Some(statement))) => {
                            d = d
                                .secondary(at, "declared here without `mutable`")
                                .help(format!("declare it with `mutable {name} = ...`"))
                                .suggest(Span { start: statement, end: statement, ..at }, "mutable ");
                        }
                        Some((at, None)) => {
                            d = d
                                .secondary(at, "parameters and loop variables never change")
                                .help(format!("work on a copy: `mutable copy = {name}`"));
                        }
                        None => {}
                    }
                    self.env.report(d);
                }
                self.mark_written(local);
                self.record_local(local, e.span);
                Some(Place { local, path: Vec::new(), types: Vec::new(), ty: info.ty })
            }
            ast::ExprKind::Field { base, name, name_span } => {
                let mut place = self.place(base)?;
                let Some((index, ty)) = self.record_field(&place.ty, name) else {
                    self.error("type", *name_span, format!("there is no field `{name}`"));
                    return None;
                };
                place.types.push(std::mem::replace(&mut place.ty, ty));
                place.path.push(Proj::Field(index));
                Some(place)
            }
            ast::ExprKind::Index { base, index } => {
                let mut place = self.place(base)?;
                let (key, value) = match repr(self.env, &place.ty) {
                    Type::List(item) => (Type::Integer, *item),
                    Type::Map(key, value) => (*key, *value),
                    _ => {
                        self.error("type", e.span, "only `List` and `Map` support `[...]`");
                        return None;
                    }
                };
                let index = self.expr(index, Some(&key));
                place.types.push(std::mem::replace(&mut place.ty, value));
                place.path.push(Proj::Index(index));
                Some(place)
            }
            _ => {
                self.error("syntax", e.span, "the left side of `=` must be a variable, field or element");
                None
            }
        }
    }

    /// `list.pop()` used as a value.
    pub fn pop(&mut self, base: &ast::Expr, span: Span) -> Expr {
        let Some(place) = self.place(base) else { return unknown(span) };
        let Type::List(item) = repr(self.env, &place.ty) else {
            self.error("type", span, "`pop` belongs to lists");
            return unknown(span);
        };
        // The list is changed, so reading it here counts as a use.
        self.mark_read(place.local);
        node(ExprKind::Pop(Box::new(place)), Type::Optional(item), span)
    }

    /// The type of a name, a field or an element, without checking anything.
    fn written_type(&mut self, e: &ast::Expr) -> Option<Type> {
        match &e.kind {
            ast::ExprKind::Name(name) => self.find(name).map(|id| self.local(id).ty.clone()),
            ast::ExprKind::Field { base, name, .. } => {
                let ty = self.written_type(base)?;
                self.record_field(&ty, name).map(|f| f.1)
            }
            ast::ExprKind::Index { base, .. } => {
                let ty = self.written_type(base)?;
                match repr(self.env, &ty) {
                    Type::List(item) => Some(*item),
                    Type::Map(_, value) => Some(*value),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether `push`, `pop`, `remove` and `add` mean the built-in ones here: a
    /// type of the user may have methods with those names.
    pub fn may_be_collection(&mut self, base: &ast::Expr) -> bool {
        let Some(ty) = self.written_type(base) else { return true };
        matches!(repr(self.env, &ty), Type::List(_) | Type::Map(..) | Type::Unknown)
    }

    /// `place.push(x)`, `place.pop()` or `place.remove(k)`.
    pub fn mutation(&mut self, e: &ast::Expr) -> Option<Stmt> {
        let ast::ExprKind::Call { callee, args, .. } = &e.kind else { return None };
        let ast::ExprKind::Field { base, name, .. } = &callee.kind else { return None };
        if !matches!(name.as_str(), "push" | "pop" | "remove" | "add" | "insert" | "removeAt" | "clear")
            || self.module_prefix(base).is_some()
        {
            return None;
        }
        if !self.may_be_collection(base) {
            return None;
        }
        let place = self.place(base)?;
        if let ast::ExprKind::Field { name_span, .. } = &callee.kind {
            let detail = format!("method {}.{name}(..)", self.env.type_name(&place.ty));
            self.env.record_builtin_at(*name_span, crate::index::SymbolKind::Method, &detail, None);
        }
        let stmt = match (repr(self.env, &place.ty), name.as_str(), args.as_slice()) {
            (Type::List(item), "push", [arg]) => Stmt::Push { value: self.expr(&arg.value, Some(&item)), place },
            (Type::List(item), "pop", []) => {
                Stmt::Expr(node(ExprKind::Pop(Box::new(place)), Type::Optional(item), e.span))
            }
            (Type::Map(key, value), "add", [arg]) if *value == Type::Never => {
                let item = self.expr(&arg.value, Some(&key));
                let mut place = place;
                place.types.push(std::mem::replace(&mut place.ty, Type::Never));
                place.path.push(Proj::Index(item));
                Stmt::Assign { place, value: node(ExprKind::Integer(0), Type::Never, e.span) }
            }
            (Type::Map(key, _), "remove", [arg]) => Stmt::Remove { key: self.expr(&arg.value, Some(&key)), place },
            // These store a new list over the old one. The base is evaluated
            // again to read it.
            (Type::List(_), "insert" | "removeAt", args_given) => {
                let list = self.expr(base, None);
                let helper = if name == "insert" { "inserted" } else { "removed" };
                let value = self.library_call(helper, list, args_given, e.span);
                Stmt::Assign { place, value }
            }
            (ty @ (Type::List(_) | Type::Map(..)), "clear", []) => {
                let empty = match ty {
                    Type::List(_) => ExprKind::List(Vec::new()),
                    _ => ExprKind::Map(Vec::new()),
                };
                let value = node(empty, place.ty.clone(), e.span);
                Stmt::Assign { place, value }
            }
            _ => {
                self.error("type", e.span, "invalid use: `list.push(x)`, `list.pop()` or `map.remove(key)`");
                return None;
            }
        };
        Some(stmt)
    }
}
