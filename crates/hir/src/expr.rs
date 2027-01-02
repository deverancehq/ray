use crate::{CType, LocalId, Place, Stmt, Type, TypeId};
use ray_source::Span;

/// Operations implemented by the runtime. They borrow their arguments,
/// except where a value is stored in a collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    TextLength,
    TextContains,
    TextStartsWith,
    TextEndsWith,
    TextSplit,
    TextTrim,
    TextUpper,
    TextLower,
    TextReplace,
    TextSlice,
    TextToInteger,
    TextToDecimal,
    /// Whether a test with parameters has another case to run.
    SampleNext,
    /// A generated value of the type of the expression; the argument names it.
    Sample,
    TextToFloat,
    ToText,
    ListLength,
    ListGet,
    ListContains,
    ListJoin,
    ListSort,
    ListSortByKeys,
    ListParallelMap,
    MapValues,
    TextRepeat,
    TextIndexOf,
    MapLength,
    MapGet,
    MapHas,
    MapKeys,
    IntegerToFloat,
    IntegerToDecimal,
    FloatToInteger,
    DecimalToInteger,
    DecimalToFloat,
    Range,
    ParseJson,
    /// `pointer.read()`, `.write(value)`, `.at(index)` and `.free()`.
    PointerRead,
    PointerWrite,
    PointerAt,
    PointerFree,
    /// `ffi.allocate<T>(count)`.
    PointerAllocate,
    /// `cast<T>()` and `address()`: the same number, seen as another type.
    PointerCast,
    /// `ffi.retain(function)` and `registration.release()`.
    Retain,
    Release,
    /// `ffi.callback<F>(f)`: the first argument only carries `F` in its type.
    CCallback,
}

/// Where the value of a C parameter comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CSource {
    /// The argument at that position.
    Value(usize),
    /// A `mutable` argument: C gets its address and may change it.
    Out(usize),
    /// The number of items of the list or bytes at that position.
    Length(usize),
    /// The number that names the callback of this call to the runtime.
    UserData,
}

#[derive(Clone, Debug)]
pub struct CParam {
    pub ty: CType,
    pub source: CSource,
}

#[derive(Clone, Debug)]
pub struct OnError {
    pub binding: Option<LocalId>,
    pub error: Box<Expr>,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Integer(i64),
    /// Scaled by 10^18.
    Decimal(i128),
    Float(f64),
    Boolean(bool),
    Text(String),
    /// Every part is already a `Text`.
    Concat(Vec<Expr>),
    None,
    Some(Box<Expr>),
    /// The address of a variable lent to a `mutable` parameter.
    Ref(LocalId),
    /// `moved` marks the last use: ownership transfers without a copy.
    Local {
        id: LocalId,
        moved: bool,
    },
    Field {
        base: Box<Expr>,
        index: usize,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Call {
        function: usize,
        args: Vec<Expr>,
    },
    Builtin {
        builtin: Builtin,
        args: Vec<Expr>,
    },
    /// A constant that holds references: built once by its function.
    Constant(usize),
    /// A path or program that a limited permission must allow.
    Guard {
        value: Box<Expr>,
        check: &'static str,
        allowed: Vec<String>,
    },
    /// A function of a bundled library, implemented by the runtime.
    Native {
        symbol: String,
        args: Vec<Expr>,
        /// Types of the generic parameters, passed as descriptors.
        describe: Vec<Type>,
        /// For functions that reach a host: the ones allowed, empty for any.
        hosts: Option<Vec<String>>,
    },
    /// A C symbol called through `foreign function`.
    Foreign {
        /// The C function that makes the call, for structs by value.
        shim: Option<Box<str>>,
        /// How many parameters come before C's `...`, when it has one.
        variadic: Option<u32>,
        symbol: String,
        /// `from address`: the first argument is the function called.
        address: bool,
        args: Vec<Expr>,
        /// The C parameters, in order, and where each comes from.
        params: Vec<CParam>,
        result: Box<CType>,
    },
    Record {
        ty: TypeId,
        fields: Vec<Expr>,
    },
    Variant {
        ty: TypeId,
        variant: usize,
        fields: Vec<Expr>,
    },
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    /// Removes the last item of a list and returns it, or `none`.
    Pop(Box<Place>),
    Not(Box<Expr>),
    Negate(Box<Expr>),
    /// Operands share one type, given by `left.ty`.
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// `call` is a fallible call; on error run `on_error`, or propagate.
    Try {
        call: Box<Expr>,
        on_error: Option<OnError>,
    },
    /// A `match` used as a value: every arm stores into `result`.
    Match {
        stmt: Box<Stmt>,
        result: LocalId,
    },
    /// A function value: `captures` become its trailing parameters.
    Closure {
        function: usize,
        captures: Vec<Expr>,
    },
    /// A call of a function value.
    Apply {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Type,
    /// Error type when evaluating it can fail.
    pub fails: Option<Type>,
    pub span: Span,
}

/// Whether the runtime function behind a native also takes the place of the
/// call, to name it when it stops the program: the buffer calls of `bytes`.
pub fn takes_location(symbol: &str) -> bool {
    if matches!(symbol, "ray_memory_read" | "ray_memory_write") {
        return true;
    }
    symbol.strip_prefix("ray_bytes_").is_some_and(|name| {
        ["zeroed", "read", "write", "fill", "copyFrom", "parallelChunks"].iter().any(|p| name.starts_with(p))
    })
}
