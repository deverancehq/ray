//! The language server: the compiler, answering an editor.
mod analysis;
mod builtins;
mod features;
mod server;
mod text;
mod workspace;

pub use server::run;
