use super::Block;
use ray_source::Span;

/// The path of a type that was not written where one goes.
pub const MISSING: &str = "?";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Module {
    /// The `///` lines at the top of the file, set apart by a blank line.
    pub doc: Option<String>,
    pub imports: Vec<Import>,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Import {
    pub path: Vec<String>,
    /// `import a.b { One, two }`: written alone; empty for `import a.b`.
    pub names: Vec<(String, Span)>,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Item {
    pub public: bool,
    /// Text of the `///` lines above the item.
    pub doc: Option<String>,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ItemKind {
    /// `name = value` outside every function.
    Constant {
        name: String,
        name_span: Span,
        ty: Option<TypeExpr>,
        value: super::Expr,
    },
    Type(TypeDecl),
    Function(Function),
    Test(Function),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TypeDecl {
    pub name: String,
    pub name_span: Span,
    pub type_params: Vec<(String, Span)>,
    pub def: TypeDef,
    /// The interfaces named after `is`.
    pub implements: Vec<TypeExpr>,
    /// `where ...` after an alias: what every value holds.
    pub condition: Option<Box<super::Expr>>,
    /// `foreign type`: laid out as C does, or opaque when it has no fields.
    pub foreign: bool,
}

/// One method an interface asks for. `self` is not in `params`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MethodSig {
    /// Text of the `///` lines above it.
    pub doc: Option<String>,
    pub name: String,
    pub name_span: Span,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub fails: Option<TypeExpr>,
    pub uses: Vec<Permission>,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum TypeDef {
    Alias(TypeExpr),
    /// `native type`: a resource only the runtime can look into.
    Native,
    Record(Vec<Field>),
    Union(Vec<Variant>),
    Interface(Vec<MethodSig>),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Field {
    /// Text of the `///` lines above it.
    pub doc: Option<String>,
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
    /// `name: T = value`, for a construction that leaves it out.
    pub default: Option<super::Expr>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Variant {
    pub doc: Option<String>,
    pub name: String,
    pub fields: Vec<Field>,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct TypeExpr {
    pub path: Vec<String>,
    pub args: Vec<TypeExpr>,
    /// The error of a function type, `(A) => B fails E`.
    pub fails: Option<Box<TypeExpr>>,
    pub optional: bool,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Permission {
    pub name: String,
    pub host: Option<String>,
    pub span: Span,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Param {
    /// Text of the `///` lines above it.
    pub doc: Option<String>,
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
    /// `name: T = value`, for a call that leaves it out.
    pub default: Option<super::Expr>,
    /// `mutable name: T`: the function changes the caller's variable.
    pub mutable: bool,
}

/// Where a `foreign function` comes from and the C symbol it names.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Foreign {
    /// `None` for `from address`.
    pub library: Option<String>,
    pub symbol: Option<String>,
}

/// A function, or a `test` (whose name is its description).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Function {
    pub name: String,
    pub name_span: Span,
    pub type_params: Vec<(String, Span)>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub fails: Option<TypeExpr>,
    pub uses: Vec<Permission>,
    /// End of the parameters and result, where a missing `fails` can be inserted.
    pub fails_at: u32,
    /// End of the signature, where a missing `uses` can be inserted.
    pub signature_end: u32,
    /// `(T, Number)` for every bounded type parameter.
    pub bounds: Vec<(String, String)>,
    /// Declared without a body: the runtime implements it.
    pub native: bool,
    /// A library function that stands in for a permission in a test.
    pub substitute: bool,
    /// A function implemented by a C library through FFI.
    pub foreign: Option<Foreign>,
    pub body: Block,
    /// The `suite` a test is written in.
    pub suite: Option<Box<Suite>>,
}

/// `suite "name" with ... uses ... { test ... }`. Each of its tests holds its
/// name, substitutes and permissions, so that nothing else has to know suites.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Suite {
    pub name_span: Span,
    pub span: Span,
    /// How many leading substitutes and permissions of a test are the suite's.
    pub with: usize,
    pub uses: usize,
}
