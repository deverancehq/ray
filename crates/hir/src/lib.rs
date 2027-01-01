//! Typed program: the contract between the checker and the backend.
mod cost;
mod expr;
mod moves;
mod reach;
mod stmt;
mod types;

pub use cost::{copies, CopySite};
pub use expr::{takes_location, BinaryOp, Builtin, CParam, CSource, Expr, ExprKind, OnError};
pub use moves::mark_moves;
pub use reach::{calls_itself, reachable, renumber, runs_tasks};
pub use stmt::{Block, Function, Local, LocalId, Place, Program, Proj, Stmt, Task, Test, UnionArm};
pub use types::{
    c_type_name, heap, refined_id, repr, type_name, CType, Field, Type, TypeDef, TypeId, TypeKind, Variant,
};
