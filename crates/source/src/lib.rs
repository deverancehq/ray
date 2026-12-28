//! Shared kernel: source files, spans and diagnostics.
mod diagnostic;
mod map;
mod render;
mod span;

pub use diagnostic::{Diagnostic, Diagnostics, Fix, Severity};
pub use map::{SourceFile, SourceMap};
pub use render::{render_human, render_json};
pub use span::Span;
