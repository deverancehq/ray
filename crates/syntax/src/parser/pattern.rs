use super::{Parser, Result};
use crate::ast::{Pattern, PatternKind};
use crate::TokenKind;

impl Parser<'_> {
    pub(super) fn pattern(&mut self) -> Result<Pattern> {
        let start = self.span();
        if self.is("case") || matches!(self.peek(), TokenKind::Ident(w) if w == "case") {
            return Err(self.error("`match` does not use `case`").help("write `Pattern => ...`").fix(start, ""));
        }
        let kind = if self.eat("none") {
            PatternKind::None
        } else if matches!(
            self.peek(),
            TokenKind::Integer(_) | TokenKind::Text(_) | TokenKind::Keyword("true" | "false")
        ) || self.is("-")
        {
            PatternKind::Literal(self.expr()?)
        } else {
            let (name, _) = self.ident("a pattern")?;
            if name == "_" && !self.is(":") {
                PatternKind::Wildcard
            } else if self.eat(":") {
                PatternKind::Typed { name, ty: self.type_expr()? }
            } else {
                let mut path = vec![name];
                while self.eat(".") {
                    path.push(self.ident("a variant")?.0);
                }
                let bindings = if self.eat("(") { self.list(")", |p| p.ident("a name"))? } else { Vec::new() };
                PatternKind::Variant { path, bindings }
            }
        };
        Ok(Pattern { kind, span: start.to(self.previous_span()) })
    }
}
