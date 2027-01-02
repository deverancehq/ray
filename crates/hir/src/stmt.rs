use crate::{Expr, Type, TypeDef};
use ray_source::Span;

pub type LocalId = usize;

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
    /// Lent or borrowed by address: no read may steal its value.
    pub pinned: bool,
    /// A `mutable` parameter: the variable belongs to the caller.
    pub reference: bool,
}

#[derive(Clone, Debug)]
pub enum Proj {
    Field(usize),
    /// List index or map key.
    Index(Expr),
}

/// An assignable location; `types[i]` is the type before applying `path[i]`.
#[derive(Clone, Debug)]
pub struct Place {
    pub local: LocalId,
    pub path: Vec<Proj>,
    pub types: Vec<Type>,
    pub ty: Type,
}

#[derive(Clone, Debug, Default)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    /// Locals that die when the block ends.
    pub locals: Vec<LocalId>,
}

#[derive(Clone, Debug)]
pub struct UnionArm {
    /// `None` is the wildcard.
    pub variant: Option<usize>,
    pub bindings: Vec<Option<LocalId>>,
    pub body: Block,
}

#[derive(Clone, Debug)]
pub struct Task {
    pub target: Option<LocalId>,
    pub value: Expr,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Let {
        local: LocalId,
        value: Expr,
    },
    Assign {
        place: Place,
        value: Expr,
    },
    /// `list.push(v)`.
    Push {
        place: Place,
        value: Expr,
    },
    /// `map.remove(k)`.
    Remove {
        place: Place,
        key: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    Fail(Expr),
    If {
        cond: Expr,
        then: Block,
        otherwise: Block,
    },
    While {
        cond: Expr,
        body: Block,
    },
    ForList {
        var: LocalId,
        list: Expr,
        body: Block,
    },
    ForRange {
        var: LocalId,
        start: Expr,
        end: Expr,
        body: Block,
    },
    Break,
    Continue,
    MatchUnion {
        subject: Expr,
        arms: Vec<UnionArm>,
    },
    MatchOptional {
        subject: Expr,
        binding: Option<LocalId>,
        some: Block,
        none: Block,
    },
    /// `match try call`.
    MatchResult {
        call: Expr,
        ok: Option<LocalId>,
        success: Block,
        arms: Vec<UnionArm>,
    },
    MatchLiteral {
        subject: Expr,
        arms: Vec<(Expr, Block)>,
        default: Block,
    },
    Parallel(Vec<Task>),
    Expect {
        cond: Expr,
        span: Span,
    },
    ExpectFails {
        call: Expr,
        variant: usize,
        span: Span,
    },
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub params: Vec<LocalId>,
    pub locals: Vec<Local>,
    pub ret: Type,
    pub fails: Option<Type>,
    pub body: Block,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Test {
    pub name: String,
    pub function: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Program {
    pub types: Vec<TypeDef>,
    pub functions: Vec<Function>,
    pub tests: Vec<Test>,
    pub main: Option<usize>,
    /// (type, variant, field) to the function that makes its default.
    pub defaults: std::collections::HashMap<(usize, usize, usize), usize>,
    /// C libraries named by `foreign function` declarations.
    pub links: Vec<String>,
    /// The C types of the fields of each `foreign type` with a layout.
    pub layouts: std::collections::BTreeMap<usize, Vec<super::types::CType>>,
    /// The layouts that are C unions: their members all start at offset zero.
    pub unions: std::collections::BTreeSet<usize>,
    /// C functions the boundary needs, by name: one per signature that passes
    /// a struct by value.
    pub shims: std::collections::BTreeMap<String, String>,
    /// Refined type to the function that says whether a value holds it.
    pub refined: std::collections::HashMap<usize, usize>,
    /// Unions written in JSON as the value alone, without `kind`.
    pub bare: std::collections::HashSet<usize>,
    /// Some function was written from the declaration of a record.
    pub reflected: bool,
    /// Runs tasks though the bodies at hand do not show it: set by a build that
    /// only has some of them (see `runs_tasks`).
    pub tasks: bool,
}
