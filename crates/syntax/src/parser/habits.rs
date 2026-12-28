//! Words that other languages use and Rose does not.
use super::Parser;
use crate::TokenKind;
use rose_source::Diagnostic;

impl Parser<'_> {
    /// `?` after a value: a ternary, `?.` or `??`.
    pub(super) fn question_mark(&self) -> Diagnostic {
        let next = |p: &str| matches!(self.peek_at(1), TokenKind::Punct(found) if *found == p);
        let (message, help) = if next(".") {
            ("Rose has no `?.`", "open the `T?` first: `match value { found: Type => ... none => ... }`")
        } else if next("?") {
            ("Rose has no `??`", "give the fallback in a `match`: `found: Type => found` and `none => fallback`")
        } else {
            ("Rose has no `condition ? a : b`", "`match` is a value: `match condition { true => a` / `_ => b }`")
        };
        self.error(message).help(help)
    }

    /// The error for a statement or expression written by habit.
    pub(super) fn habit(&self) -> Option<Diagnostic> {
        if self.is("function") {
            return Some(
                self.error("anonymous functions do not use `function`")
                    .help("write `x => value` or `(a, b) => { ... }`"),
            );
        }
        let TokenKind::Ident(word) = self.peek() else { return None };
        let next_is_name = matches!(self.peek_at(1), TokenKind::Ident(_));
        let next = |p: &str| matches!(self.peek_at(1), TokenKind::Punct(found) if *found == p);
        let next_is_text = matches!(self.peek_at(1), TokenKind::Text(_));
        let value_follows = next_is_name || next_is_text;
        let error = |message: &str| self.error(format!("Rose has no {message}"));
        Some(match word.as_str() {
            "new" if next_is_name => {
                let span = self.span();
                let to = self.tokens[self.pos + 1].span.start;
                error("`new`")
                    .help("call the type: `User(name: \"Ann\")`")
                    .fix(rose_source::Span { end: to, ..span }, "")
            }
            "switch" if value_follows || next("(") => error("`switch`").help("use `match value { pattern => ... }`"),
            "throw" if value_follows => error("exceptions").help("use `fail Variant(...)` in a function that `fails`"),
            "catch" if next("(") || next("{") => error("`catch`").help("handle errors with `match call() { ... }`"),
            "await" if value_follows => error("`await`")
                .help("calls wait by themselves; use `parallel { ... }` to run several at once")
                .fix(rose_source::Span { end: self.tokens[self.pos + 1].span.start, ..self.span() }, ""),
            "elif" | "elseif" => error("`elif`").help("write `else if`"),
            _ => return None,
        })
    }
}
