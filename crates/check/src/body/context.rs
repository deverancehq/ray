//! Scopes and locals of the body being checked.
use crate::env::{Env, Perm};
use crate::perms;
use ray_hir::{Expr, Local, LocalId, Type};
use ray_source::{Diagnostic, Span};
use ray_syntax::ast;
use std::collections::HashMap;

struct Usage {
    span: Span,
    read: bool,
    written: bool,
    /// Parameters and match bindings may go unused.
    must_use: bool,
    /// Offset of the statement that declares it, when `mutable` can be added
    /// or removed there.
    statement: Option<u32>,
    symbol: Option<usize>,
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
    pub function: Option<usize>,
    pub yielding: Option<Yield>,
    /// Type expected of the expression being checked, to build generic values.
    pub hint: Option<Type>,
    /// Where the name of the function being called is written.
    pub callee: Option<Span>,
    pub env: &'e mut Env<'a>,
    pub module: usize,
    pub ret: Type,
    pub fails: Option<Type>,
    pub uses: Vec<Perm>,
    frame: Frame,
    outer: Vec<Frame>,
    pub loop_depth: usize,
    signature_end: u32,
    /// Which of the arguments about to be checked are lent to be changed.
    pub lending: Vec<bool>,
    /// The lambda that changes its first parameter (`parallelChunks`).
    pub chunk_lambda: Option<Span>,
    /// For each argument about to be checked, what stands in for it when it
    /// is left out, and the module that reads it.
    pub defaults: Vec<Option<(usize, &'a ast::Expr)>>,
    /// Building a list from a block: each value written is one of its items.
    pub collecting: Option<(LocalId, Option<Type>)>,
    /// Where `fails` would be written.
    fails_at: u32,
    /// The declared result, to point at it.
    pub ret_span: Option<Span>,
    file: u32,
    missing: Vec<Perm>,
    has_uses: bool,
    /// `<...>` written at the call being checked.
    pub written: Option<Vec<ast::TypeExpr>>,
    /// While in the header of a test: whether a substitute was called.
    pub providing: Option<bool>,
    /// While in the header of a test: the substitutes already in its `with`.
    pub provided: Vec<usize>,
    /// In the body of a test with parameters, which runs once for each case.
    pub cases: bool,
}

impl<'e, 'a> FnContext<'e, 'a> {
    /// A context outside every function, to check constants.
    pub fn bare(env: &'e mut Env<'a>, module: usize) -> Self {
        FnContext {
            function: None,
            yielding: None,
            hint: None,
            callee: None,
            lending: Vec::new(),
            chunk_lambda: None,
            defaults: Vec::new(),
            collecting: None,
            env,
            module,
            ret: Type::Unit,
            fails: None,
            uses: Vec::new(),
            frame: Frame::default(),
            outer: Vec::new(),
            loop_depth: 0,
            signature_end: 0,
            fails_at: 0,
            ret_span: None,
            file: 0,
            missing: Vec::new(),
            has_uses: false,
            providing: None,
            written: None,
            provided: Vec::new(),
            cases: false,
        }
    }

    /// Runs `check` seeing only what is declared at the top of `module`.
    pub fn isolated<R>(&mut self, module: usize, check: impl FnOnce(&mut Self) -> R) -> R {
        let frame = std::mem::take(&mut self.frame);
        let outer = std::mem::take(&mut self.outer);
        let own = std::mem::replace(&mut self.module, module);
        let yielding = self.yielding.take();
        self.open();
        let result = check(self);
        self.frame = frame;
        self.outer = outer;
        self.module = own;
        self.yielding = yielding;
        result
    }

    pub fn new(
        env: &'e mut Env<'a>,
        module: usize,
        ret: Type,
        fails: Option<Type>,
        uses: Vec<Perm>,
        f: &ast::Function,
    ) -> Self {
        FnContext {
            function: None,
            yielding: None,
            hint: None,
            callee: None,
            lending: Vec::new(),
            chunk_lambda: None,
            defaults: Vec::new(),
            collecting: None,
            env,
            module,
            ret,
            fails,
            uses,
            frame: Frame::default(),
            outer: Vec::new(),
            loop_depth: 0,
            signature_end: f.signature_end,
            // `fails` goes before `uses`, which starts on its own word.
            fails_at: f.fails_at,
            ret_span: f.ret.as_ref().map(|r| r.span),
            file: f.name_span.file,
            missing: Vec::new(),
            has_uses: !f.uses.is_empty(),
            providing: None,
            written: None,
            provided: Vec::new(),
            cases: false,
        }
    }

    fn declared_at(&self, name: &str) -> Option<Span> {
        let frames = std::iter::once(&self.frame).chain(self.outer.iter().rev());
        frames.into_iter().find_map(|f| Some(f.usage[Self::lookup(f, name)?].span)).filter(|s| *s != Span::default())
    }

    /// Where a local of this function was declared.
    pub fn declaration(&self, id: LocalId) -> Option<(Span, Option<u32>)> {
        let usage = &self.frame.usage[id];
        (usage.span != Span::default()).then_some((usage.span, usage.statement))
    }

    pub fn declared_by(&mut self, id: LocalId, statement: u32) {
        self.frame.usage[id].statement = Some(statement);
    }

    /// Every name that can be written here, to guess what was meant.
    pub fn known_names(&self) -> Vec<String> {
        let frames = std::iter::once(&self.frame).chain(&self.outer);
        let locals = frames.flat_map(|f| f.scopes.iter().flat_map(|s| s.0.keys().cloned()));
        let scope = &self.env.scopes[self.module];
        let globals = scope.functions.keys().chain(scope.variants.keys()).chain(scope.types.keys()).cloned();
        let imports = self.env.imports[self.module].keys().cloned();
        let builtins = ["range", "true", "false", "none"].map(String::from);
        locals.chain(globals).chain(imports).chain(builtins).collect()
    }

    pub fn fails_position(&self) -> Span {
        Span { file: self.file, start: self.fails_at, end: self.fails_at }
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
        let symbol = self.outer[level].usage[id].symbol;
        // Each function in between passes the value one step inwards.
        for i in level + 1..self.outer.len() {
            id = capture(&mut self.outer[i], id, name, &ty);
            self.outer[i].usage[id].symbol = symbol;
        }
        let inner = capture(&mut self.frame, id, name, &ty);
        self.frame.usage[inner].symbol = symbol;
        Some(inner)
    }

    fn index_local(&mut self, id: LocalId, name: &str, span: Span, kind: crate::index::SymbolKind) {
        let ty = self.frame.locals[id].ty.clone();
        let mutable = if self.frame.locals[id].mutable { "mutable " } else { "" };
        let detail = format!("{mutable}{name}: {}", self.env.type_name(&ty));
        let definition = self.env.type_definition(&ty);
        let parameter = self.env.index.as_ref().and_then(|i| i.find(span, crate::index::SymbolKind::Parameter));
        let symbol = match parameter.filter(|_| self.env.indexing().is_some()) {
            Some(declared) => Some(declared),
            None => self.env.declare_symbol(name, kind, Some(span), detail),
        };
        if let (Some(symbol), Some(index)) = (symbol, self.env.indexing()) {
            index.symbols[symbol].type_definition = definition;
        }
        self.frame.usage[id].symbol = symbol;
    }

    /// Like `declare`, for a parameter of a function.
    pub fn declare_parameter(&mut self, name: &str, span: Span, ty: Type, mutable: bool) -> LocalId {
        let id = self.declare(name, span, ty, mutable, false);
        self.frame.locals[id].pinned = mutable;
        self.frame.locals[id].reference = mutable;
        // `declare` recorded a local: the same place is a parameter.
        if let (Some(symbol), Some(index)) = (self.frame.usage[id].symbol, self.env.indexing()) {
            index.symbols[symbol].kind = crate::index::SymbolKind::Parameter;
        }
        id
    }

    /// Records a use of the local at `span`.
    pub fn record_local(&mut self, id: LocalId, span: Span) {
        let symbol = self.frame.usage[id].symbol;
        self.env.record(span, symbol);
    }

    pub fn visible_locals(&self) -> Vec<(String, Type)> {
        let frames = std::iter::once(&self.frame).chain(&self.outer);
        frames
            .flat_map(|f| {
                f.scopes.iter().flat_map(move |s| s.0.iter().map(move |(n, id)| (n.clone(), f.locals[*id].ty.clone())))
            })
            .collect()
    }

    pub fn is_capture(&self, id: LocalId) -> bool {
        self.frame.captures.iter().any(|c| c.1 == id)
    }

    pub fn local(&self, id: LocalId) -> &Local {
        &self.frame.locals[id]
    }

    pub fn declare(&mut self, name: &str, span: Span, ty: Type, mutable: bool, must_use: bool) -> LocalId {
        let constant = self.env.scopes[self.module].constants.contains_key(name);
        if name != "_" && (self.visible(name) || constant || self.env.imports[self.module].contains_key(name)) {
            let mut d = Diagnostic::error("name", span, format!("`{name}` already exists in this scope"))
                .label("declared again")
                .note("a name always means one thing: Ray does not allow shadowing")
                .help("use another name");
            if let Some(first) = self.declared_at(name) {
                d = d.secondary(first, "first declared here");
            }
            self.env.report(d);
        }
        let id = self.hidden(name, ty, mutable);
        self.frame.usage[id] = Usage {
            span,
            read: false,
            written: false,
            must_use: must_use && name != "_",
            statement: None,
            symbol: None,
        };
        if name != "_" {
            self.index_local(id, name, span, crate::index::SymbolKind::Local);
        }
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

    /// Whether a `return` here leaves the test itself, and so ends every case.
    pub fn ends_cases(&self) -> bool {
        self.cases && self.outer.is_empty()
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

    /// The variable is passed to a `mutable` parameter.
    pub fn pin(&mut self, id: LocalId) {
        self.frame.locals[id].pinned = true;
        self.mark_written(id);
    }

    pub fn mark_written(&mut self, id: LocalId) {
        self.frame.usage[id].written = true;
    }

    /// Records a target that is only known when the program runs.
    pub fn dynamic(&mut self, permission: &str, span: Span) {
        self.env.record_dynamic(self.function, permission, span);
    }

    /// One entry of `with`: what it stands in for is allowed to the whole test.
    pub fn provide(&mut self, value: &ast::Expr) -> Expr {
        self.providing = Some(false);
        let expr = self.expr(value, None);
        if self.providing.take() != Some(true) {
            self.env.report(
                Diagnostic::error("substitute", value.span, "`with` takes substitutes")
                    .help("such as `with time.fixed(time.Instant(0))` or `with http.fake([])`"),
            );
        }
        expr
    }

    /// A call to a substitute, which only `with` may make.
    pub fn substitute(&mut self, function: usize, uses: &[Perm], span: Span) {
        if self.providing.is_none() {
            self.env.report(
                Diagnostic::error("substitute", span, "a substitute is only used in the `with` of a test")
                    .help("write `test \"name\" with ... { }`"),
            );
            return;
        }
        if self.provided.contains(&function) {
            self.env.report(
                Diagnostic::error("substitute", span, "this substitute is already in the `with` of the test")
                    .help("a second one would overwrite the first: keep one"),
            );
            return;
        }
        self.provided.push(function);
        self.providing = Some(true);
        self.uses.extend_from_slice(uses);
    }

    /// Reports once per function each permission that is used but not declared.
    pub fn require(&mut self, need: Perm, span: Span) {
        self.env.record_used(self.function, &need);
        if perms::covers(&self.uses, &need) || self.missing.contains(&need) {
            return;
        }
        self.missing.push(need.clone());
        let shown = perms::show(&need);
        let at = Span { file: self.file, start: self.signature_end, end: self.signature_end };
        let insert =
            if self.has_uses || self.missing.len() > 1 { format!(", {shown}") } else { format!("\n  uses {shown}") };
        self.env.report(
            Diagnostic::error("permission", span, format!("missing permission `{shown}`"))
                .label(format!("this needs `{shown}`"))
                .note("a function declares everything it can touch")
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
            if self.env.strict
                && !usage.read
                && !local.name.starts_with('_')
                && !usage.must_use
                && usage.span != Span::default()
            {
                self.env.report(
                    Diagnostic::warning("unused", usage.span, format!("`{}` is never used", local.name))
                        .label("unused parameter or binding")
                        .help("use it, or start its name with `_`"),
                );
            } else if self.env.strict
                && !usage.read
                && local.name.starts_with('_')
                && local.name != "_"
                && usage.span != Span::default()
            {
                self.env.report(
                    Diagnostic::warning("unused", usage.span, format!("`{}` is never used", local.name))
                        .help("remove it or use it"),
                );
            }
            // `_name` says it is kept on purpose.
            if usage.must_use && !usage.read && !local.name.starts_with('_') {
                let mut d = Diagnostic::error("unused", usage.span, format!("`{}` is never used", local.name))
                    .label("declared and never read")
                    .help("delete it, start its name with `_`, or write `_ = ...` if you only want the effect");
                if usage.statement == Some(usage.span.start) {
                    d = d.suggest(usage.span, "_");
                }
                self.env.report(d);
            } else if usage.must_use && local.mutable && !usage.written {
                let mut d =
                    Diagnostic::error("unused", usage.span, format!("`{}` is `mutable` but never changes", local.name))
                        .help("remove `mutable`");
                if let Some(start) = usage.statement.filter(|s| *s < usage.span.start) {
                    d = d.fix(Span { start, end: usage.span.start, ..usage.span }, "");
                }
                self.env.report(d);
            }
        }
        locals
    }
}

fn push_local(frame: &mut Frame, name: &str, ty: Type, mutable: bool) -> LocalId {
    frame.locals.push(Local { name: name.to_string(), ty, mutable, pinned: false, reference: false });
    frame.usage.push(Usage {
        span: Span::default(),
        read: false,
        written: false,
        must_use: false,
        statement: None,
        symbol: None,
    });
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
