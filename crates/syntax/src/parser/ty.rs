use super::{Parser, Result};
use crate::ast::TypeExpr;

impl Parser<'_> {
    pub(super) fn type_expr(&mut self) -> Result<TypeExpr> {
        let start = self.span();
        // A function type, written `(A, B) => C`: an empty path, with the result last.
        if self.eat("(") {
            let mut args = self.list(")", Self::type_expr)?;
            self.expect("=>")?;
            args.push(self.type_expr()?);
            return Ok(TypeExpr { path: Vec::new(), args, optional: false, span: start.to(self.previous_span()) });
        }
        let mut path = vec![self.ident("a type")?.0];
        while self.eat(".") {
            path.push(self.ident("a type")?.0);
        }
        let args = if self.eat("<") { self.list(">", Self::type_expr)? } else { Vec::new() };
        if self.is("[") {
            return Err(self.error("lists are written `List<T>`"));
        }
        let optional = self.eat("?");
        Ok(TypeExpr { path, args, optional, span: start.to(self.previous_span()) })
    }
}
