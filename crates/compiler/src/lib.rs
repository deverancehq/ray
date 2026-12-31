//! The Ray compiler: from a checked program to a native binary through clang.
mod driver;
mod frontend;

pub use driver::{compile, Profile};
pub use frontend::{check, open, project, report, Target};
pub use ray_codegen::Entry;
