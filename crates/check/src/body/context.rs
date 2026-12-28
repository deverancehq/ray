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

/// The locals of one function body; lambdas stack a new one.
#[derive(Default)]
struct Frame {
    locals: Vec<Local>,
    usage: Vec<Usage>,
    scopes: Vec<(HashMap<String, LocalId>, Vec<LocalId>)>,
    /// Outer local to the local holding its copy.
    captures: Vec<(LocalId, LocalId)>,
}

/// What a lambda sets aside while its body is checked.
pub struct Saved {
    ret: Type,
    fails: Option<Type>,
    loop_depth: usize,
    yielding: Option<Yield>,
}

pub struct FnContext<'e, 'a> {
    pub yielding: Option<Yield>,
    /// Type expected of the expression being checked, to build generic values.
    pub hint: Option<Type>,
    pub env: &'e mut Env<'a>,
    pub module: usize,
    pub ret: Type,
    pub fails: Option<Type>,
    pub uses: Vec<Perm>,
    frame: Frame,
    outer: Vec<Frame>,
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
            hint: None,
            env,
            module,
            ret,
            fails,
            uses,
            frame: Frame::default(),
            outer: Vec::new(),
            loop_depth: 0,
            signature_end: f.signature_end,
            file: f.name_span.file,
            missing: Vec::new(),
            has_uses: !f.uses.is_empty(),
        }
    }

    pub fn open(&mut self) {
        self.frame.scopes.push(Default::default());
    }

    pub fn close(&mut self) -> Vec<LocalId> {
        self.frame.scopes.pop().map(|s| s.1).unwrap_or_default()
    }

    fn lookup(frame: &Frame, name: &str) -> Option<LocalId> {
        frame.scopes.iter().rev().find_map(|s| s.0.get(name).copied())
    }

    /// Whether `name` is taken here or in an enclosing function.
    fn visible(&self, name: &str) -> bool {
        Self::lookup(&self.frame, name).is_some() || self.outer.iter().any(|f| Self::lookup(f, name).is_some())
    }

    /// The local called `name`, capturing it from an enclosing function if needed.
    pub fn find(&mut self, name: &str) -> Option<LocalId> {
        if let Some(id) = Self::lookup(&self.frame, name) {
            return Some(id);
        }
        let (level, mut id) =
            self.outer.iter().enumerate().rev().find_map(|(i, f)| Some((i, Self::lookup(f, name)?)))?;
        self.outer[level].usage[id].read = true;
        let ty = self.outer[level].locals[id].ty.clone();
        // Each function in between passes the value one step inwards.
        for i in level + 1..self.outer.len() {
            id = capture(&mut self.outer[i], id, name, &ty);
        }
        Some(capture(&mut self.frame, id, name, &ty))
    }

    pub fn is_capture(&self, id: LocalId) -> bool {
        self.frame.captures.iter().any(|c| c.1 == id)
    }

    pub fn local(&self, id: LocalId) -> &Local {
        &self.frame.locals[id]
    }

    pub fn declare(&mut self, name: &str, span: Span, ty: Type, mutable: bool, must_use: bool) -> LocalId {
        if name != "_" && (self.visible(name) || self.env.imports[self.module].contains_key(name)) {
            self.env.report(
                Diagnostic::error("name", span, format!("`{name}` already exists in this scope"))
                    .help("use another name: Rose does not allow redeclaring"),
            );
        }
        let id = self.hidden(name, ty, mutable);
        self.frame.usage[id] = Usage { span, read: false, written: false, must_use: must_use && name != "_" };
        if let Some(scope) = self.frame.scopes.last_mut() {
            scope.0.insert(name.to_string(), id);
        }
        id
    }

    /// A local without a visible name.
    pub fn hidden(&mut self, name: &str, ty: Type, mutable: bool) -> LocalId {
        let id = push_local(&mut self.frame, name, ty, mutable);
        if let Some(scope) = self.frame.scopes.last_mut() {
            scope.1.push(id);
        }
        id
    }

    /// Starts the body of a lambda returning `ret`.
    pub fn enter(&mut self, ret: Type) -> Saved {
        self.outer.push(std::mem::take(&mut self.frame));
        self.open();
        Saved {
            ret: std::mem::replace(&mut self.ret, ret),
            fails: self.fails.take(),
            loop_depth: std::mem::take(&mut self.loop_depth),
            yielding: self.yielding.take(),
        }
    }

    /// Ends a lambda: its locals and the `(outer, inner)` captures.
    pub fn leave(&mut self, saved: Saved) -> (Vec<Local>, Vec<(LocalId, LocalId)>) {
        let parent = self.outer.pop().unwrap_or_default();
        let frame = std::mem::replace(&mut self.frame, parent);
        self.ret = saved.ret;
        self.fails = saved.fails;
        self.loop_depth = saved.loop_depth;
        self.yielding = saved.yielding;
        let locals = self.report_unused(frame.locals, &frame.usage);
        (locals, frame.captures)
    }

    pub fn set_type(&mut self, id: LocalId, ty: Type) {
        self.frame.locals[id].ty = ty;
    }

    pub fn mark_read(&mut self, id: LocalId) {
        self.frame.usage[id].read = true;
    }

    pub fn mark_written(&mut self, id: LocalId) {
        self.frame.usage[id].written = true;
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
        self.frame.locals
    }

    /// Reports unused variables and returns the locals.
    pub fn finish(mut self) -> Vec<Local> {
        let frame = std::mem::take(&mut self.frame);
        self.report_unused(frame.locals, &frame.usage)
    }

    fn report_unused(&mut self, locals: Vec<Local>, usage: &[Usage]) -> Vec<Local> {
        for (local, usage) in locals.iter().zip(usage) {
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
        locals
    }
}

fn push_local(frame: &mut Frame, name: &str, ty: Type, mutable: bool) -> LocalId {
    frame.locals.push(Local { name: name.to_string(), ty, mutable });
    frame.usage.push(Usage { span: Span::default(), read: false, written: false, must_use: false });
    frame.locals.len() - 1
}

/// A read-only copy of an enclosing local, visible in the whole frame.
fn capture(frame: &mut Frame, outer: LocalId, name: &str, ty: &Type) -> LocalId {
    let inner = push_local(frame, name, ty.clone(), false);
    frame.captures.push((outer, inner));
    if let Some(scope) = frame.scopes.first_mut() {
        scope.0.insert(name.to_string(), inner);
    }
    inner
}
