//! Shared kernel: source files, spans and diagnostics.
mod diagnostic;
mod map;
mod render;
mod span;
mod suggest;

pub use diagnostic::{Diagnostic, Diagnostics, Fix, Label, Remedy, Severity};
pub use map::{SourceFile, SourceMap};
pub use render::{render_human, render_json};
pub use span::Span;
pub use suggest::closest;

/// Changes whenever any compiler source in the workspace changes.
pub const BUILD_ID: &str = env!("RAYLINE_BUILD_ID");
