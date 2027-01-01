use super::{Parser, Result};
use crate::ast::TypeExpr;

impl Parser<'_> {
    pub(super) fn type_expr(&mut self) -> Result<TypeExpr> {
        let depth = self.depth;
        self.deeper()?;
        let ty = self.nested_type();
        self.depth = depth;
        ty
    }

    /// What follows `fails`: a single type.
    pub(super) fn fails_type(&mut self) -> Result<TypeExpr> {
        let ty = self.type_expr()?;
        if self.is("|") {
            let error = self
                .error("a function has one error type")
                .help("declare a union, `type LoadError = NotFound | Denied`, and write `fails LoadError`");
            self.errors.push(error);
            // Read past the others, so that this is the only report.
            while self.eat("|") {
                self.type_expr()?;
            }
        }
        Ok(ty)
    }

    fn nested_type(&mut self) -> Result<TypeExpr> {
        let start = self.span();
        // A function type, written `(A, B) => C`: an empty path, with the result last.
        if self.eat("(") {
            let mut args = self.list(")", Self::type_expr)?;
            self.expect("=>")?;
            args.push(self.type_expr()?);
            args.shrink_to_fit();
            let fails = if self.eat("fails") { Some(Box::new(self.fails_type()?)) } else { None };
            let span = start.to(self.previous_span());
            return Ok(TypeExpr { path: Vec::new(), args, fails, optional: false, span });
        }
        let mut path = vec![self.ident("a type")?.0];
        while self.eat(".") {
            match self.name("a type") {
                Ok(name) => path.push(name.0),
                Err(error) => {
                    self.errors.push(error);
                    break;
                }
            }
        }
        path.shrink_to_fit();
        let args = if self.eat("<") { self.list(">", Self::type_expr)? } else { Vec::new() };
        if self.is("[") {
            return Err(self.error("lists are written `List<T>`"));
        }
        let optional = self.eat("?");
        Ok(TypeExpr { path, args, fails: None, optional, span: start.to(self.previous_span()) })
    }
}
