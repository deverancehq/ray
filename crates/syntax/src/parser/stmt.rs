use super::{Parser, Result};
use crate::ast::*;
use crate::TokenKind;

impl Parser<'_> {
    pub(super) fn block(&mut self) -> Result<Block> {
        let start = self.expect("{")?;
        let mut stmts = Vec::new();
        while !self.is("}") {
            if self.at_end() {
                return Err(self.error("missing `}`"));
            }
            stmts.push(self.stmt()?);
            if !self.is("}") && !self.newline_before() {
                return Err(self.error("each statement goes on its own line"));
            }
        }
        let end = self.expect("}")?;
        Ok(Block { stmts, span: start.to(end) })
    }

    pub(super) fn stmt(&mut self) -> Result<Stmt> {
        let start = self.span();
        let kind = self.stmt_kind()?;
        Ok(Stmt { kind, span: start.to(self.previous_span()) })
    }

    fn stmt_kind(&mut self) -> Result<StmtKind> {
        if self.eat("mutable") {
            let (name, name_span) = self.ident("the variable name")?;
            let ty = if self.eat(":") { Some(self.type_expr()?) } else { None };
            self.expect("=")?;
            return Ok(StmtKind::Declare { mutable: true, name, name_span, ty, value: self.expr()? });
        }
        if matches!(self.peek(), TokenKind::Ident(_)) && matches!(self.peek_at(1), TokenKind::Punct(":")) {
            let (name, name_span) = self.ident("the variable name")?;
            self.expect(":")?;
            let ty = Some(self.type_expr()?);
            self.expect("=")?;
            return Ok(StmtKind::Declare { mutable: false, name, name_span, ty, value: self.expr()? });
        }
        if let TokenKind::Ident(word) = self.peek() {
            if matches!(word.as_str(), "let" | "var" | "const") && matches!(self.peek_at(1), TokenKind::Ident(_)) {
                let name = self.tokens[self.pos + 1].span;
                let written = &self.source[name.start as usize..name.end as usize];
                let replacement = if word == "var" { format!("mutable {written}") } else { written.to_string() };
                return Err(self
                    .error(format!("Rose has no `{word}`"))
                    .help("write `name = value`, or `mutable name = value` if it will change")
                    .fix(self.span().to(name), replacement));
            }
        }
        if self.eat("return") {
            let bare = self.is("}") || self.newline_before();
            return Ok(StmtKind::Return(if bare { None } else { Some(self.expr()?) }));
        }
        if self.eat("fail") {
            return Ok(StmtKind::Fail(self.expr()?));
        }
        if self.eat("if") {
            return self.if_stmt();
        }
        if self.eat("for") {
            let (name, name_span) = self.ident("the variable name")?;
            self.expect("in")?;
            let iterable = self.expr()?;
            return Ok(StmtKind::For { name, name_span, iterable, body: self.block()? });
        }
        if self.eat("while") {
            let cond = self.expr()?;
            return Ok(StmtKind::While { cond, body: self.block()? });
        }
        if self.eat("break") {
            return Ok(StmtKind::Break);
        }
        if self.eat("continue") {
            return Ok(StmtKind::Continue);
        }
        if self.eat("match") {
            return self.match_stmt();
        }
        if self.eat("parallel") {
            return Ok(StmtKind::Parallel(self.block()?));
        }
        if self.eat("expect") {
            let expr = self.expr()?;
            let fails = if self.eat("fails") { Some(self.ident("the expected variant")?) } else { None };
            return Ok(StmtKind::Expect { expr, fails });
        }
        let target = self.expr()?;
        if self.eat("=") {
            return Ok(StmtKind::Assign { target, value: self.expr()? });
        }
        Ok(StmtKind::Expr(target))
    }

    fn if_stmt(&mut self) -> Result<StmtKind> {
        let cond = self.expr()?;
        let then = self.block()?;
        let mut otherwise = None;
        if self.eat("else") {
            let start = self.span();
            let kind = if self.eat("if") { self.if_stmt()? } else { StmtKind::Block(self.block()?) };
            otherwise = Some(Box::new(Stmt { kind, span: start.to(self.previous_span()) }));
        }
        Ok(StmtKind::If { cond, then, otherwise })
    }

    fn match_stmt(&mut self) -> Result<StmtKind> {
        let (subject, arms) = self.match_parts()?;
        Ok(StmtKind::Match { subject, arms })
    }

    pub(super) fn match_parts(&mut self) -> Result<(Expr, Vec<Arm>)> {
        let subject = self.expr()?;
        self.expect("{")?;
        let mut arms = Vec::new();
        while !self.eat("}") {
            let pattern = self.pattern()?;
            self.expect("=>")?;
            let braced = self.is("{");
            let body = if braced {
                self.block()?
            } else {
                let stmt = self.stmt()?;
                Block { span: stmt.span, stmts: vec![stmt] }
            };
            arms.push(Arm { pattern, body, braced });
            if !self.is("}") && !self.newline_before() {
                return Err(self.error("each `match` case goes on its own line"));
            }
        }
        Ok((subject, arms))
    }
}
