//! The tree of Rayline, written as `selfhost/source/dump.ray` writes its own.
use ray_source::Span;
use ray_syntax::ast::*;

struct Dump<'a> {
    source: &'a str,
}

pub fn dump(source: &str) -> String {
    let parsed = ray_syntax::parse(0, source);
    assert!(parsed.diagnostics.is_empty(), "a file that parses");
    let d = Dump { source };
    let mut out = String::new();
    for import in &parsed.module.imports {
        out += &format!("(import {} {} {})\n", d.at(import.span), import.path.join("."), d.names(&import.names));
    }
    for item in &parsed.module.items {
        out += &d.item(item);
        out.push('\n');
    }
    out
}

fn quote(value: &str) -> String {
    let value = value.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t");
    format!("<{value}>")
}

fn all<T>(items: &[T], text: impl Fn(&T) -> String, between: &str) -> String {
    items.iter().map(text).collect::<Vec<_>>().join(between)
}

impl Dump<'_> {
    /// The Ray parser counts characters; Rayline counts bytes.
    fn offset(&self, byte: u32) -> usize {
        self.source[..byte as usize].chars().count()
    }

    fn at(&self, span: Span) -> String {
        format!("{}:{}", self.offset(span.start), self.offset(span.end))
    }

    fn named(&self, (name, span): &(String, Span)) -> String {
        format!("{name}@{}", self.at(*span))
    }

    fn names(&self, names: &[(String, Span)]) -> String {
        format!("[{}]", all(names, |n| self.named(n), " "))
    }

    fn maybe_named(&self, value: &Option<(String, Span)>) -> String {
        value.as_ref().map_or("-".into(), |v| self.named(v))
    }

    fn ty(&self, t: &TypeExpr) -> String {
        let raised = t.fails.as_ref().map_or("-".into(), |f| self.ty(f));
        let optional = if t.optional { "?" } else { "." };
        let args = all(&t.args, |a| self.ty(a), " ");
        format!("(type {} {} [{args}] {raised} {optional})", self.at(t.span), t.path.join("."))
    }

    fn maybe_type(&self, t: &Option<TypeExpr>) -> String {
        t.as_ref().map_or("-".into(), |t| self.ty(t))
    }

    fn maybe_value(&self, e: &Option<Expr>) -> String {
        e.as_ref().map_or("-".into(), |e| self.expr(e))
    }

    fn expr(&self, e: &Expr) -> String {
        let body = match &e.kind {
            ExprKind::Integer(digits) => format!("int {digits}"),
            ExprKind::Number(digits) => format!("num {digits}"),
            ExprKind::Text(parts) => {
                let parts = all(
                    parts,
                    |p| match p {
                        TextSegment::Literal(value) => quote(value),
                        TextSegment::Expr(inner) => self.expr(inner),
                    },
                    " ",
                );
                format!("text {parts}")
            }
            ExprKind::Boolean(value) => format!("bool {value}"),
            ExprKind::None => "none".into(),
            ExprKind::Name(name) => format!("name {name}"),
            ExprKind::Field { base, name, .. } => format!("field {} {name}", self.expr(base)),
            ExprKind::Call { callee, type_args, args } => {
                let types = all(type_args, |t| self.ty(t), " ");
                let args = all(
                    args,
                    |a| {
                        let lent = if a.mutable { "&" } else { "" };
                        format!("{}={lent}{}", a.name.as_deref().unwrap_or("-"), self.expr(&a.value))
                    },
                    " ",
                );
                format!("call {} [{types}] {args}", self.expr(callee))
            }
            ExprKind::Index { base, index } => format!("index {} {}", self.expr(base), self.expr(index)),
            ExprKind::List(items) => format!("list {}", all(items, |i| self.expr(i), " ")),
            ExprKind::Map(entries) => {
                format!("map {}", all(entries, |(k, v)| format!("{}:{}", self.expr(k), self.expr(v)), " "))
            }
            ExprKind::Set(items) => format!("set {}", all(items, |i| self.expr(i), " ")),
            ExprKind::Recover { call, binding, body, braced, tried } => {
                let binding = self.maybe_named(&Some(binding.clone()));
                format!("recover {} {binding} {braced} {tried} {}", self.expr(call), self.block(body))
            }
            ExprKind::Unary { op: UnaryOp::Not, value } => format!("not {}", self.expr(value)),
            ExprKind::Unary { op: UnaryOp::Negate, value } => format!("neg {}", self.expr(value)),
            ExprKind::Binary { op, left, right } => {
                format!("bin {} {} {}", op.symbol(), self.expr(left), self.expr(right))
            }
            ExprKind::Try { value, or_fail: None } => format!("try {}", self.expr(value)),
            ExprKind::Try { value, or_fail: Some(or) } => {
                format!("try {} {} {}", self.expr(value), self.maybe_named(&or.binding), self.expr(&or.error))
            }
            ExprKind::If(inner) => format!("if {}", self.stmt(inner)),
            ExprKind::Element(inner) => format!("element {}", self.stmt(inner)),
            ExprKind::Children(inner) => format!("children {}", self.block(inner)),
            ExprKind::Exit(inner) => format!("exit {}", self.stmt(inner)),
            ExprKind::Group(inner) => format!("group {}", self.expr(inner)),
            ExprKind::Match { subject, arms } => {
                format!("match {} {}", self.expr(subject), all(arms, |a| self.arm(a), " "))
            }
            ExprKind::Lambda { params, body, braced } => {
                let params = all(params, |p| format!("{}@{}:{}", p.name, self.at(p.span), self.maybe_type(&p.ty)), " ");
                format!("lambda [{params}] {} {braced}", self.block(body))
            }
        };
        format!("({} {body})", self.at(e.span))
    }

    fn block(&self, b: &Block) -> String {
        format!("(block {} {})", self.at(b.span), all(&b.stmts, |s| self.stmt(s), " "))
    }

    fn stmt(&self, s: &Stmt) -> String {
        let body = match &s.kind {
            StmtKind::Declare { mutable, name, ty, value, .. } => {
                format!("declare {mutable} {name} {} {}", self.maybe_type(ty), self.expr(value))
            }
            StmtKind::Assign { target, value } => format!("assign {} {}", self.expr(target), self.expr(value)),
            StmtKind::Expr(e) => format!("eval {}", self.expr(e)),
            StmtKind::Return(e) => format!("return {}", self.maybe_value(e)),
            StmtKind::Fail(e) => format!("fail {}", self.expr(e)),
            StmtKind::If { cond, then, otherwise } => {
                let otherwise = otherwise.as_ref().map_or("-".into(), |o| self.stmt(o));
                format!("when {} {} {otherwise}", self.expr(cond), self.block(then))
            }
            StmtKind::Block(b) => format!("nested {}", self.block(b)),
            StmtKind::For { name, value, iterable, body, .. } => {
                format!("for {name} {} {} {}", self.maybe_named(value), self.expr(iterable), self.block(body))
            }
            StmtKind::While { cond, body } => format!("while {} {}", self.expr(cond), self.block(body)),
            StmtKind::Break => "break".into(),
            StmtKind::Continue => "continue".into(),
            StmtKind::Match { subject, arms } => {
                format!("choose {} {}", self.expr(subject), all(arms, |a| self.arm(a), " "))
            }
            StmtKind::Parallel(b) => format!("parallel {}", self.block(b)),
            StmtKind::With(value) => format!("with {}", self.expr(value)),
            StmtKind::Expect { expr, fails } => format!("expect {} {}", self.expr(expr), self.maybe_named(fails)),
        };
        format!("({} {body})", self.at(s.span))
    }

    fn arm(&self, a: &Arm) -> String {
        format!("(arm {} {} {})", self.pattern(&a.pattern), self.block(&a.body), a.braced)
    }

    fn pattern(&self, p: &Pattern) -> String {
        let body = match &p.kind {
            PatternKind::Wildcard => "_".into(),
            PatternKind::None => "none".into(),
            PatternKind::Typed { name, ty } => format!("typed {name} {}", self.ty(ty)),
            PatternKind::Variant { path, bindings } => format!("case {} {}", path.join("."), self.names(bindings)),
            PatternKind::Literal(e) => format!("literal {}", self.expr(e)),
        };
        format!("({} {body})", self.at(p.span))
    }

    fn permission(&self, p: &Permission) -> String {
        let host = p.host.as_deref().map_or("-".into(), quote);
        format!("{}({host})@{}", p.name, self.at(p.span))
    }

    fn param(&self, p: &Param) -> String {
        format!(
            "(param {} {}@{} {} {} {})",
            p.doc.as_deref().map_or("-".into(), quote),
            p.name,
            self.at(p.span),
            self.ty(&p.ty),
            self.maybe_value(&p.default),
            p.mutable
        )
    }

    fn field(&self, f: &Field) -> String {
        format!(
            "(field {} {}@{} {} {})",
            f.doc.as_deref().map_or("-".into(), quote),
            f.name,
            self.at(f.span),
            self.ty(&f.ty),
            self.maybe_value(&f.default)
        )
    }

    fn variant(&self, v: &Variant) -> String {
        let doc = v.doc.as_deref().map_or("-".into(), quote);
        format!("(variant {doc} {}@{} {})", v.name, self.at(v.span), all(&v.fields, |f| self.field(f), " "))
    }

    fn method(&self, m: &MethodSig) -> String {
        format!(
            "(method {} {}@{} {} {} {} {})",
            m.doc.as_deref().map_or("-".into(), quote),
            m.name,
            self.at(m.span),
            all(&m.params, |p| self.param(p), " "),
            self.maybe_type(&m.ret),
            self.maybe_type(&m.fails),
            all(&m.uses, |p| self.permission(p), " ")
        )
    }

    fn type_decl(&self, t: &TypeDecl) -> String {
        let definition = match &t.def {
            TypeDef::Alias(ty) => format!("alias {}", self.ty(ty)),
            TypeDef::Native => "native".into(),
            TypeDef::Record(fields) => format!("record {}", all(fields, |f| self.field(f), " ")),
            TypeDef::Union(variants) => format!("union {}", all(variants, |v| self.variant(v), " ")),
            TypeDef::Interface(methods) => format!("interface {}", all(methods, |m| self.method(m), " ")),
        };
        let implements = all(&t.implements, |i| self.ty(i), " ");
        format!("{} {} {definition} is {implements}", t.name, self.names(&t.type_params))
    }

    fn function(&self, f: &Function) -> String {
        format!(
            "{} {} [{}] {} {} {} {} {} {} {} {}",
            quote(&f.name),
            self.names(&f.type_params),
            all(&f.bounds, |(n, b)| format!("{n}:{b}"), " "),
            all(&f.params, |p| self.param(p), " "),
            self.maybe_type(&f.ret),
            self.maybe_type(&f.fails),
            all(&f.uses, |p| self.permission(p), " "),
            self.offset(f.fails_at),
            self.offset(f.signature_end),
            f.native,
            self.block(&f.body)
        )
    }

    fn item(&self, i: &Item) -> String {
        let body = match &i.kind {
            ItemKind::Constant { name, ty, value, .. } => {
                format!("const {name} {} {}", self.maybe_type(ty), self.expr(value))
            }
            ItemKind::Type(t) => format!("type {}", self.type_decl(t)),
            ItemKind::Function(f) => format!("function {}", self.function(f)),
            ItemKind::Test(f) => format!("test {}", self.function(f)),
        };
        let doc = i.doc.as_deref().map_or("-".into(), quote);
        format!("({} {} {doc} {body})", self.at(i.span), i.public)
    }
}
