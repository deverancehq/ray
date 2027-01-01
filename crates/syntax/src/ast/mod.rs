mod expr;
mod item;
mod stmt;

/// Starts the name of a `benchmark`, which is otherwise a test: no title can.
pub const BENCHMARK: char = '\u{2}';

pub use expr::{Arg, BinaryOp, Expr, ExprKind, LambdaParam, OrFail, TextSegment, UnaryOp};
pub use item::{
    Field, Foreign, Function, Import, Item, ItemKind, MethodSig, Module, Param, Permission, Suite, TypeDecl, TypeDef,
    TypeExpr, Variant, MISSING,
};
pub use stmt::{Arm, Block, Pattern, PatternKind, Stmt, StmtKind};
