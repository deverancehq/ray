use super::{Parser, Result};
use crate::ast::TypeExpr;

impl Parser<'_> {
    pub(super) fn type_expr(&mut self) -> Result<TypeExpr> {
        let start = self.span();
        let mut path = vec![self.ident("un tipo")?.0];
        while self.eat(".") {
            path.push(self.ident("un tipo")?.0);
        }
        let args = if self.eat("<") { self.list(">", Self::type_expr)? } else { Vec::new() };
        if self.is("[") {
            return Err(self.error("las listas se escriben `List<T>`"));
        }
        let optional = self.eat("?");
        Ok(TypeExpr { path, args, optional, span: start.to(self.previous_span()) })
    }
}
