use super::{Expr, TypeExpr};
use ray_source::Span;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum StmtKind {
    /// `mutable x = v`, or `x: T = v`.
    Declare {
        mutable: bool,
        name: String,
        name_span: Span,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    /// `target = value`; the checker decides if it declares a new name.
    Assign {
        target: Expr,
        value: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    Fail(Expr),
    If {
        cond: Expr,
        then: Block,
        otherwise: Option<Box<Stmt>>,
    },
    /// Only used as the `else` branch of an `if`.
    Block(Block),
    For {
        name: String,
        name_span: Span,
        /// The value in `for key, value in map`.
        value: Option<(String, Span)>,
        iterable: Expr,
        body: Block,
    },
    While {
        cond: Expr,
        body: Block,
    },
    Break,
    Continue,
    Match {
        subject: Expr,
        arms: Vec<Arm>,
    },
    /// A substitute named in the header of a test.
    With(Expr),
    Parallel(Block),
    /// `expect cond` or `expect call fails Variant`.
    Expect {
        expr: Expr,
        fails: Option<(String, Span)>,
    },
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Arm {
    pub pattern: Pattern,
    pub body: Block,
    /// The body was written with braces.
    pub braced: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PatternKind {
    Wildcard,
    None,
    /// `name: Type` binds the whole value.
    Typed {
        name: String,
        ty: TypeExpr,
    },
    /// `Variant` or `Variant(a, _)`.
    Variant {
        path: Vec<String>,
        bindings: Vec<(String, Span)>,
    },
    Literal(Expr),
}
