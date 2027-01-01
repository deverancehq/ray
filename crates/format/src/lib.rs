//! The one and only style. Comments and blank lines survive.
mod expr;
mod item;
mod layout;
mod printer;
mod stmt;

use ray_source::Diagnostics;
use ray_syntax::{parse, Parsed, TokenKind};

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
    let written = parse(0, &out);
    let comments = |parsed: &Parsed| parsed.comments.iter().map(|c| c.text.clone()).collect::<Vec<_>>();
    if !written.diagnostics.is_empty()
        || comments(&parsed) != comments(&written)
        || tokens(source, &parsed) != tokens(&out, &written)
    {
        return Err(Error::Unsafe);
    }
    Ok(out)
}

/// Token texts, ignoring optional commas and the leading `|` of a union.
/// Imports may change places: they are compared apart, sorted.
fn tokens<'a>(source: &'a str, parsed: &Parsed) -> (Vec<&'a str>, Vec<String>) {
    let tokens = &parsed.tokens;
    let imports = &parsed.module.imports;
    let mut moved = vec![String::new(); imports.len()];
    let mut out: Vec<&str> = Vec::with_capacity(tokens.len());
    // The first import that does not end before the token; both are in order.
    let mut import = 0;
    for (i, token) in tokens.iter().enumerate() {
        let start = token.span.start;
        let text = &source[start as usize..token.span.end as usize];
        while imports.get(import).is_some_and(|next| next.span.end <= start) {
            import += 1;
        }
        if imports.get(import).is_some_and(|next| next.span.start <= start) {
            if !(text == "," && tokens.get(i + 1).is_some_and(|t| matches!(t.kind, TokenKind::Punct("}")))) {
                moved[import].push_str(text);
                moved[import].push(' ');
            }
            continue;
        }
        let closes = matches!(token.kind, TokenKind::Punct(")" | "]" | "}" | ">"));
        if closes && out.last() == Some(&",") {
            out.pop();
        }
        let lone = text == "|" && matches!(tokens.get(i + 2).map(|t| &t.kind), Some(TokenKind::Punct("(" | "|")));
        if lone && out.last() == Some(&"=") {
            continue;
        }
        // `List<T>=` is written apart, which is the same program.
        if text == ">=" {
            out.extend([">", "="]);
            continue;
        }
        out.push(text);
    }
    moved.sort();
    (out, moved)
}
