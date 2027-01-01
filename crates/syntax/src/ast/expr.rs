use super::{Arm, Block, TypeExpr};
use ray_source::Span;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct LambdaParam {
    pub name: String,
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Arg {
    pub name: Option<String>,
    pub name_span: Option<Span>,
    pub value: Expr,
    /// `mutable value`: the variable is lent to be changed.
    pub mutable: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum TextSegment {
    Literal(String),
    Expr(Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum UnaryOp {
    Not,
    Negate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    And,
    Or,
}

impl BinaryOp {
    pub fn symbol(self) -> &'static str {
        use BinaryOp::*;
        match self {
            Add => "+",
            Subtract => "-",
            Multiply => "*",
            Divide => "/",
            Remainder => "%",
            Equal => "==",
            NotEqual => "!=",
            Less => "<",
            LessEqual => "<=",
            Greater => ">",
            GreaterEqual => ">=",
            And => "and",
            Or => "or",
        }
    }

    pub fn precedence(self) -> u8 {
        use BinaryOp::*;
        match self {
            Or => 1,
            And => 2,
            Equal | NotEqual => 3,
            Less | LessEqual | Greater | GreaterEqual => 4,
            Add | Subtract => 5,
            Multiply | Divide | Remainder => 6,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct OrFail {
    /// Name bound to the original error in `or name => fail ...`.
    pub binding: Option<(String, Span)>,
    pub error: Box<Expr>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ExprKind {
    Integer(String),
    Number(String),
    Text(Vec<TextSegment>),
    Boolean(bool),
    None,
    Name(String),
    Field {
        base: Box<Expr>,
        name: String,
        name_span: Span,
    },
    Call {
        callee: Box<Expr>,
        type_args: Vec<TypeExpr>,
        args: Vec<Arg>,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    List(Vec<Expr>),
    /// `{key: value, ...}`; also the empty map `{}`.
    Map(Vec<(Expr, Expr)>),
    /// `{a, b}`, a `Set` with something in it.
    Set(Vec<Expr>),
    Unary {
        op: UnaryOp,
        value: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Try {
        value: Box<Expr>,
        or_fail: Option<OrFail>,
    },
    /// `call() or name => ...`: what to do, or give, when the call fails.
    Recover {
        call: Box<Expr>,
        binding: (String, Span),
        body: super::Block,
        braced: bool,
        /// `try` was written, which changes nothing here.
        tried: bool,
    },
    /// An `if` used as a value.
    If(Box<super::Stmt>),
    /// An `if` or a `for` that gives the items of a list.
    Element(Box<super::Stmt>),
    /// The block after a call: its `children`.
    Children(Box<super::Block>),
    /// The `return`, `fail`, `break` or `continue` after `value or`.
    Exit(Box<super::Stmt>),
    Group(Box<Expr>),
    Match {
        subject: Box<Expr>,
        arms: Vec<Arm>,
    },
    /// `x => value` or `(a, b) => { ... }`.
    Lambda {
        params: Vec<LambdaParam>,
        body: Block,
        braced: bool,
    },
}
