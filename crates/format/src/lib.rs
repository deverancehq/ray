//! The one and only style. Comments and blank lines survive.
mod expr;
mod item;
mod printer;
mod stmt;

use rose_source::Diagnostics;
use rose_syntax::{lex, parse, TokenKind};

#[derive(Debug)]
pub enum Error {
    /// The source does not parse.
    Syntax(Diagnostics),
    /// The result would not mean the same; nothing should be written.
    Unsafe,
}

pub fn format(source: &str) -> Result<String, Error> {
    let parsed = parse(0, source);
    if !parsed.diagnostics.is_empty() {
        return Err(Error::Syntax(parsed.diagnostics));
    }
    let mut printer = printer::Printer::new(source, &parsed.comments);
    printer.module(&parsed.module);
    let out = printer.finish();
    let comments = |text: &str| parse(0, text).comments.into_iter().map(|c| c.text).collect::<Vec<_>>();
    if tokens(source) != tokens(&out) || comments(source) != comments(&out) {
        return Err(Error::Unsafe);
    }
    Ok(out)
}

/// Token texts, ignoring optional commas and the leading `|` of a union.
fn tokens(source: &str) -> Option<Vec<String>> {
    let (tokens, _) = lex(0, source, 0, source.len()).ok()?;
    let mut out: Vec<String> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let text = &source[token.span.start as usize..token.span.end as usize];
        let closes = matches!(token.kind, TokenKind::Punct(")" | "]" | "}" | ">"));
        if closes && out.last().is_some_and(|l| l == ",") {
            out.pop();
        }
        let lone = text == "|" && matches!(tokens.get(i + 2).map(|t| &t.kind), Some(TokenKind::Punct("(" | "|")));
        if lone && out.last().is_some_and(|l| l == "=") {
            continue;
        }
        // `List<T>=` is written apart, which is the same program.
        if text == ">=" {
            out.extend([">".to_string(), "=".to_string()]);
            continue;
        }
        out.push(text.to_string());
    }
    Some(out)
}
