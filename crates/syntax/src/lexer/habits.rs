//! Characters that other languages use and Ray does not, with the fix.
use ray_source::{Diagnostic, Span};

pub(super) fn operator(file: u32, src: &str, pos: usize) -> Option<Diagnostic> {
    let rest = &src[pos..];
    // Every token passes here: most start with none of these.
    if !rest.starts_with(['=', '!', '&', '|', '+', '-', '*', '/', '%', '\'', '`', '.']) {
        return None;
    }
    let at = |len: usize| Span::new(file, pos, pos + len);
    let error = |len: usize, message: &str| Diagnostic::error("syntax", at(len), message);
    for (written, right) in [("===", "=="), ("!==", "!=")] {
        if rest.starts_with(written) {
            let message = format!("Ray has no `{written}`");
            return Some(error(3, &message).help(format!("`{right}` already compares values")).fix(at(3), right));
        }
    }
    for (written, word) in [("&&", "and"), ("||", "or")] {
        if rest.starts_with(written) {
            let message = format!("Ray writes `{word}`, not `{written}`");
            return Some(error(2, &message).help(format!("write `{word}`")).fix(at(2), word));
        }
    }
    if rest.starts_with('!') && !rest.starts_with("!=") {
        return Some(error(1, "Ray writes `not`, not `!`").help("write `not`").fix(at(1), "not "));
    }
    let assignments = ["+=", "-=", "*=", "/=", "%=", "++", "--"];
    if let Some(operator) = assignments.into_iter().find(|operator| rest.starts_with(operator)) {
        // The variable on the left, when it is a plain one.
        let line = src[..pos].rsplit('\n').next().unwrap_or("").trim();
        let plain = !line.is_empty() && line.chars().all(|c| c.is_alphanumeric() || "_.[]".contains(c));
        let target = plain.then_some(line);
        let symbol = &operator[..1];
        let step = matches!(operator, "++" | "--");
        // `a - -b` and `x + +y` are written with a space; `x++` is not.
        if !(step && (src[..pos].ends_with(' ') || target.is_none())) {
            let diagnostic =
                error(2, &format!("Ray has no `{operator}`")).note("assignments are always written in full");
            return Some(match target {
                Some(target) if step => diagnostic
                    .help(format!("write `{target} = {target} {symbol} 1`"))
                    .fix(at(2), format!(" = {target} {symbol} 1")),
                Some(target) => diagnostic
                    .help(format!("write `{target} = {target} {symbol} value`"))
                    .fix(at(2), format!("= {target} {symbol}")),
                None => diagnostic.help(format!("write `name = name {symbol} value`")),
            });
        }
    }
    if rest.starts_with('\'') || rest.starts_with('`') {
        let quote = rest.chars().next()?;
        let close = rest[1..].find([quote, '\n']).filter(|i| rest[1 + i..].starts_with(quote));
        let diagnostic = error(1, "texts use double quotes").help("write `\"...\"`; interpolate with `{value}`");
        let plain = close.map(|end| &rest[1..1 + end]).filter(|body| !body.contains(['"', '{', '\\', '$']));
        return Some(match plain {
            Some(body) => diagnostic.fix(at(body.len() + 2), format!("\"{body}\"")),
            None => diagnostic,
        });
    }
    if rest.starts_with("/*") {
        return Some(error(2, "Ray has no block comments").help("start each line with `//`"));
    }
    if rest.starts_with("..") && !rest.starts_with("...") {
        return Some(error(2, "Ray has no `..` ranges").help("write `range(start, end)`; `end` is left out"));
    }
    if rest.starts_with("->") {
        return Some(
            error(2, "Ray has no `->`").help("the result of a function goes after `:`; a `match` arm uses `=>`"),
        );
    }
    None
}
