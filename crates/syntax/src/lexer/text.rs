use crate::token::{TextPart, TokenKind};
use rose_source::{Diagnostic, Span};

/// Lexes a `"..."` literal with `{code}` interpolations.
pub(super) fn text(file: u32, src: &str, pos: &mut usize) -> Result<TokenKind, Diagnostic> {
    let start = *pos;
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = src[start + 1..].char_indices().map(|(i, c)| (i + start + 1, c));
    let unterminated = || {
        Diagnostic::error("syntax", Span::new(file, start, start + 1), "unterminated text")
            .help("add `\"` at the end; write `\\{` for a literal brace")
    };

    while let Some((i, c)) = chars.next() {
        match c {
            '"' => {
                *pos = i + 1;
                if !literal.is_empty() || parts.is_empty() {
                    parts.push(TextPart::Literal(literal));
                }
                return Ok(TokenKind::Text(parts));
            }
            '\n' => return Err(unterminated()),
            '\\' => {
                let (j, escape) = chars.next().ok_or_else(unterminated)?;
                literal.push(match escape {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '"' | '\\' | '{' | '}' => escape,
                    _ => {
                        let span = Span::new(file, i, j + escape.len_utf8());
                        return Err(Diagnostic::error("syntax", span, "unknown escape")
                            .help("the valid ones are \\n \\t \\r \\\" \\\\ \\{ \\}"));
                    }
                });
            }
            '{' => {
                if !literal.is_empty() {
                    parts.push(TextPart::Literal(std::mem::take(&mut literal)));
                }
                let mut depth = 1;
                let mut quoted = false;
                let end = loop {
                    let (j, c) = chars.next().ok_or_else(unterminated)?;
                    match c {
                        '"' => quoted = !quoted,
                        '{' if !quoted => depth += 1,
                        '}' if !quoted => depth -= 1,
                        '\n' => return Err(unterminated()),
                        _ => {}
                    }
                    if depth == 0 {
                        break j;
                    }
                };
                parts.push(TextPart::Code(i + 1, end));
            }
            _ => literal.push(c),
        }
    }
    Err(unterminated())
}
