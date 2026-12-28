mod habits;
mod text;

use crate::token::{Token, TokenKind, KEYWORDS, PUNCT};
use rose_source::{Diagnostic, Span};

#[derive(Clone, Debug)]
pub struct Comment {
    pub span: Span,
    pub text: String,
    /// Only whitespace precedes it on its line.
    pub own_line: bool,
}

/// Lexes `source[from..to]`; spans are absolute offsets in `source`.
pub fn lex(file: u32, source: &str, from: usize, to: usize) -> Result<(Vec<Token>, Vec<Comment>), Diagnostic> {
    let mut tokens = Vec::new();
    let mut comments = Vec::new();
    let mut pos = from;
    let mut newline = false;
    let src = &source[..to];

    while pos < to {
        let rest = &src[pos..];
        let c = rest.chars().next().unwrap_or(' ');
        if c.is_whitespace() || c == ';' {
            if c == ';' {
                let span = Span::new(file, pos, pos + 1);
                let line = src[..pos].rsplit('\n').next().unwrap_or("").trim_start();
                if line.starts_with("for ") || line.starts_with("for(") {
                    return Err(Diagnostic::error("syntax", span, "Rose has no three-part `for`")
                        .help("write `for i in range(0, n)` or `for item in list`; `while` for the rest"));
                }
                return Err(Diagnostic::error("syntax", span, "Rose does not use `;`")
                    .help("delete the `;`: each statement ends at the end of its line")
                    .fix(span, ""));
            }
            newline |= c == '\n';
            pos += c.len_utf8();
            continue;
        }
        if rest.starts_with("//") {
            let len = rest.find('\n').unwrap_or(rest.len());
            let line_start = src[..pos].rfind('\n').map_or(0, |i| i + 1);
            comments.push(Comment {
                span: Span::new(file, pos, pos + len),
                text: rest[..len].trim_end().to_string(),
                own_line: src[line_start..pos].trim().is_empty(),
            });
            pos += len;
            continue;
        }
        if let Some(error) = habits::operator(file, src, pos) {
            return Err(error);
        }
        let start = pos;
        let kind = if c.is_alphabetic() || c == '_' {
            let len = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let word = &rest[..len];
            pos += len;
            match KEYWORDS.iter().find(|k| **k == word) {
                Some(k) => TokenKind::Keyword(k),
                None => TokenKind::Ident(word.to_string()),
            }
        } else if c.is_ascii_digit() {
            number(rest, &mut pos)
        } else if c == '"' {
            text::text(file, src, &mut pos)?
        } else if let Some(p) = PUNCT.iter().find(|p| rest.starts_with(**p)) {
            pos += p.len();
            TokenKind::Punct(p)
        } else {
            let span = Span::new(file, pos, pos + c.len_utf8());
            return Err(Diagnostic::error("syntax", span, format!("unexpected character `{c}`")));
        };
        tokens.push(Token { kind, span: Span::new(file, start, pos), newline_before: newline });
        newline = false;
    }
    tokens.push(Token { kind: TokenKind::Eof, span: Span::new(file, to, to), newline_before: true });
    Ok((tokens, comments))
}

fn number(rest: &str, pos: &mut usize) -> TokenKind {
    let digits = |s: &str| s.find(|c: char| !(c.is_ascii_digit() || c == '_')).unwrap_or(s.len());
    let mut len = digits(rest);
    let mut fraction = false;
    if rest[len..].starts_with('.') && rest[len + 1..].starts_with(|c: char| c.is_ascii_digit()) {
        len += 1 + digits(&rest[len + 1..]);
        fraction = true;
    }
    *pos += len;
    let clean = rest[..len].replace('_', "");
    if fraction {
        TokenKind::Number(clean)
    } else {
        TokenKind::Integer(clean)
    }
}
