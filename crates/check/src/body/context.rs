//! Scopes and locals of the body being checked.
use crate::env::{Env, Perm};
use crate::perms;
use rose_hir::{Local, LocalId, Type};
use rose_source::{Diagnostic, Span};
use rose_syntax::ast;
use std::collections::HashMap;

struct Usage {
    span: Span,
    read: bool,
    written: bool,
    /// Parameters and match bindings may go unused.
    must_use: bool,
}

/// The `match` expression whose arms are being checked.
pub struct Yield {
    pub result: LocalId,
    /// Fixed by the context or by the first arm.
    pub ty: Option<Type>,
}

pub struct FnContext<'e, 'a> {
    pub yielding: Option<Yield>,
    pub env: &'e mut Env<'a>,
    pub module: usize,
    pub ret: Type,
    pub fails: Option<Type>,
    pub uses: Vec<Perm>,
    locals: Vec<Local>,
    usage: Vec<Usage>,
    scopes: Vec<(HashMap<String, LocalId>, Vec<LocalId>)>,
    pub loop_depth: usize,
    signature_end: u32,
    file: u32,
    missing: Vec<Perm>,
    has_uses: bool,
}

impl<'e, 'a> FnContext<'e, 'a> {
    pub fn new(env: &'e mut Env<'a>, module: usize, ret: Type, fails: Option<Type>, uses: Vec<Perm>, f: &ast::Function) -> Self {
        FnContext {
            yielding: None,
            env,
            module,
            ret,
            fails,
            uses,
            locals: Vec::new(),
            usage: Vec::new(),
            scopes: Vec::new(),
            loop_depth: 0,
            signature_end: f.signature_end,
            file: f.name_span.file,
            missing: Vec::new(),
            has_uses: !f.uses.is_empty(),
        }
    }

    pub fn open(&mut self) {
        self.scopes.push(Default::default());
    }

    pub fn close(&mut self) -> Vec<LocalId> {
        self.scopes.pop().map(|s| s.1).unwrap_or_default()
    }

    pub fn find(&self, name: &str) -> Option<LocalId> {
        self.scopes.iter().rev().find_map(|s| s.0.get(name).copied())
    }

    pub fn local(&self, id: LocalId) -> &Local {
        &self.locals[id]
    }

    pub fn declare(&mut self, name: &str, span: Span, ty: Type, mutable: bool, must_use: bool) -> LocalId {
        if name != "_" && (self.find(name).is_some() || self.env.imports[self.module].contains_key(name)) {
            self.env.report(
                Diagnostic::error("name", span, format!("`{name}` already exists in this scope"))
                    .help("use another name: Rose does not allow redeclaring"),
            );
        }
        let id = self.hidden(name, ty, mutable);
        self.usage[id] = Usage { span, read: false, written: false, must_use: must_use && name != "_" };
        if let Some(scope) = self.scopes.last_mut() {
            scope.0.insert(name.to_string(), id);
        }
        id
    }

    /// A local without a visible name.
    pub fn hidden(&mut self, name: &str, ty: Type, mutable: bool) -> LocalId {
        let id = self.locals.len();
        self.locals.push(Local { name: name.to_string(), ty, mutable });
        self.usage.push(Usage { span: Span::default(), read: false, written: false, must_use: false });
        if let Some(scope) = self.scopes.last_mut() {
            scope.1.push(id);
        }
        id
    }

    pub fn set_type(&mut self, id: LocalId, ty: Type) {
        self.locals[id].ty = ty;
    }

    pub fn mark_read(&mut self, id: LocalId) {
        self.usage[id].read = true;
    }

    pub fn mark_written(&mut self, id: LocalId) {
        self.usage[id].written = true;
    }

    /// Reports once per function each permission that is used but not declared.
    pub fn require(&mut self, need: Perm, span: Span) {
        if perms::covers(&self.uses, &need) || self.missing.contains(&need) {
            return;
        }
        self.missing.push(need.clone());
        let shown = perms::show(&need);
        let at = Span { file: self.file, start: self.signature_end, end: self.signature_end };
        let insert = if self.has_uses || self.missing.len() > 1 { format!(", {shown}") } else { format!("\n  uses {shown}") };
        self.env.report(
            Diagnostic::error("permission", span, format!("missing permission `{shown}`"))
                .help(format!("add `uses {shown}` to the signature"))
                .fix(at, insert),
        );
    }

    pub fn finish_lenient(self) -> Vec<Local> {
        self.locals
    }

    /// Reports unused variables and returns the locals.
    pub fn finish(self) -> Vec<Local> {
        for (local, usage) in self.locals.iter().zip(&self.usage) {
            if usage.must_use && !usage.read {
                self.env.report(
                    Diagnostic::error("unused", usage.span, format!("`{}` is never used", local.name))
                        .help("delete it, or write `_ = ...` if you only want the effect"),
                );
            } else if usage.must_use && local.mutable && !usage.written {
                self.env.report(
                    Diagnostic::error("unused", usage.span, format!("`{}` is `mutable` but never changes", local.name))
                        .help("remove `mutable`"),
                );
            }
        }
        self.locals
    }
}
