//! Lexer, parser and syntax tree. Knows nothing about types.
pub mod ast;
mod lexer;
mod parser;
mod token;

pub use lexer::{lex, Comment};
pub use parser::{parse, Parsed};
pub use token::{TextPart, Token, TokenKind, KEYWORDS};
