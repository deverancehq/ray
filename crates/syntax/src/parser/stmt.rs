use super::{Parser, Result};
use crate::ast::*;
use crate::TokenKind;

impl Parser<'_> {
    /// A statement that does not parse is reported and skipped, so that the
    /// rest of the block is still checked while code is being written.
    /// Reads with or without trailing blocks.
    pub(super) fn bare<T>(&mut self, bare: bool, read: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let outer = std::mem::replace(&mut self.bare, bare);
        let out = read(self);
        self.bare = outer;
        out
    }

    pub(super) fn block(&mut self) -> Result<Block> {
        self.bare(false, Self::braces)
    }

    fn braces(&mut self) -> Result<Block> {
        let start = self.expect("{")?;
        let mut stmts = Vec::new();
        while !self.is("}") {
            if self.at_end() || self.starts_item() {
                let error = self.error("missing `}`").secondary(start, "this block is never closed");
                self.errors.push(error);
                return Ok(Block { stmts, span: start.to(self.previous_span()) });
            }
            let depth = self.depth;
            let before = self.pos;
            match self.stmt() {
                Ok(stmt) => {
                    stmts.push(stmt);
                    if !self.is("}") && !self.newline_before() && !self.at_end() {
                        let mut error = self.error("each statement goes on its own line");
                        if self.is("{") && self.previous_is("loop") {
                            error = self.error("Ray has no `loop`").help("write `while true { ... }`");
                        }
                        self.errors.push(error);
                        self.skip_line();
                    }
                }
                Err(error) => {
                    self.errors.push(error);
                    self.depth = depth;
                    self.skip_line();
                }
            }
            // Whatever was wrong with it, the block moves on.
            if self.pos == before && !self.is("}") {
                self.advance();
            }
        }
        let end = self.expect("}")?;
        stmts.shrink_to_fit();
        Ok(Block { stmts, span: start.to(end) })
    }

    /// A declaration at the start of a line: the block above was not closed.
    pub(super) fn starts_item(&self) -> bool {
        let keyword = ["function", "type", "test", "public", "import"].iter().any(|k| self.is(k));
        let start = self.span().start as usize;
        keyword && (start == 0 || self.source.as_bytes()[start - 1] == b'\n')
    }

    /// Past the rest of the broken line, keeping braces balanced.
    fn skip_line(&mut self) {
        let mut open = 0;
        while !self.at_end() && !(open == 0 && self.is("}")) {
            if self.is("{") {
                open += 1;
            } else if self.is("}") {
                open -= 1;
            }
            self.advance();
            if open == 0 && self.newline_before() {
                break;
            }
        }
    }

    /// The block of an `if` or a loop. With its `{` not written yet, the
    /// header is kept and reported.
    fn body(&mut self) -> Result<Block> {
        if self.is("{") {
            return self.block();
        }
        let span = self.previous_span();
        let error = self.error("expected `{`");
        if !self.newline_before() && !self.is("}") {
            return Err(error);
        }
        self.errors.push(error);
        Ok(Block { stmts: Vec::new(), span })
    }

    pub(super) fn stmt(&mut self) -> Result<Stmt> {
        let start = self.span();
        let depth = self.depth;
        self.deeper()?;
        let outer = std::mem::replace(&mut self.statement, self.pos);
        let kind = self.stmt_kind();
        self.statement = outer;
        let kind = kind?;
        self.depth = depth;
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
            // `name: Type` with its value still to write.
            if let Err(error) = self.expect("=") {
                if !self.newline_before() && !self.is("}") {
                    return Err(error);
                }
                self.errors.push(error);
                let value = Expr { kind: ExprKind::Name(MISSING.into()), span: name_span };
                return Ok(StmtKind::Declare { mutable: false, name, name_span, ty, value });
            }
            return Ok(StmtKind::Declare { mutable: false, name, name_span, ty, value: self.expr()? });
        }
        if let TokenKind::Ident(word) = self.peek() {
            if matches!(word.as_str(), "let" | "var" | "const") && matches!(self.peek_at(1), TokenKind::Ident(_)) {
                let name = self.tokens[self.pos + 1].span;
                let written = &self.source[name.start as usize..name.end as usize];
                let replacement = if word == "var" { format!("mutable {written}") } else { written.to_string() };
                return Err(self
                    .error(format!("Ray has no `{word}`"))
                    .help("write `name = value`, or `mutable name = value` if it will change")
                    .fix(self.span().to(name), replacement));
            }
        }
        if let Some(error) = self.habit() {
            return Err(error);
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
            if self.is("(") {
                return Err(self
                    .error("`for` takes no parentheses")
                    .help("write `for item in list` or `for i in range(0, n)`"));
            }
            let (name, name_span) = self.ident("the variable name")?;
            let value = if self.eat(",") { Some(self.ident("the value name")?) } else { None };
            if let Err(error) = self.expect("in") {
                if !self.newline_before() {
                    return Err(error);
                }
                self.errors.push(error);
                let iterable = Expr { kind: ExprKind::Name(MISSING.into()), span: name_span };
                return Ok(StmtKind::For {
                    name,
                    name_span,
                    value,
                    iterable,
                    body: Block { stmts: Vec::new(), span: name_span },
                });
            }
            let iterable = self.bare(true, Self::expr)?;
            return Ok(StmtKind::For { name, name_span, value, iterable, body: self.body()? });
        }
        if self.eat("while") {
            let cond = self.condition()?;
            return Ok(StmtKind::While { cond, body: self.body()? });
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

    /// The condition of `if` or `while`.
    pub(super) fn condition(&mut self) -> Result<Expr> {
        let cond = self.bare(true, Self::expr)?;
        if self.is("=") {
            let at = self.span();
            let error = self.error("`=` assigns; a condition compares").help("use `==`").fix(at, "==");
            self.errors.push(error);
            // What would be compared is still read.
            self.advance();
            if !self.newline_before() && !self.is("{") {
                self.expr()?;
            }
        }
        Ok(cond)
    }

    fn if_stmt(&mut self) -> Result<StmtKind> {
        self.deeper()?;
        let cond = self.condition()?;
        let then = self.body()?;
        let mut otherwise = None;
        if self.eat("else") {
            let start = self.span();
            let kind = if self.eat("if") { self.if_stmt()? } else { StmtKind::Block(self.body()?) };
            otherwise = Some(Box::new(Stmt { kind, span: start.to(self.previous_span()) }));
        }
        Ok(StmtKind::If { cond, then, otherwise })
    }

    fn match_stmt(&mut self) -> Result<StmtKind> {
        let (subject, arms) = self.match_parts()?;
        Ok(StmtKind::Match { subject, arms })
    }

    pub(super) fn match_parts(&mut self) -> Result<(Expr, Vec<Arm>)> {
        let subject = self.bare(true, Self::expr)?;
        if let Err(error) = self.expect("{") {
            if !self.newline_before() {
                return Err(error);
            }
            self.errors.push(error);
            return Ok((subject, Vec::new()));
        }
        let mut arms = Vec::new();
        while !self.eat("}") {
            let pattern = self.pattern()?;
            if let Err(error) = self.expect("=>") {
                // The pattern is written: what it matches is already known.
                self.errors.push(error);
                if !self.newline_before() && !self.is("}") {
                    self.skip_line();
                }
                let body = Block { stmts: Vec::new(), span: pattern.span };
                arms.push(Arm { pattern, body, braced: false });
                continue;
            }
            let braced = self.is("{");
            let body = if braced {
                self.block()?
            } else if self.newline_before() || self.is("}") {
                let missing = self.error("expected what this case does");
                self.errors.push(missing);
                Block { stmts: Vec::new(), span: pattern.span }
            } else {
                match self.stmt() {
                    Ok(stmt) => Block { span: stmt.span, stmts: vec![stmt] },
                    Err(error) => {
                        self.errors.push(error);
                        self.skip_line();
                        arms.push(Arm { body: Block { stmts: Vec::new(), span: pattern.span }, pattern, braced });
                        continue;
                    }
                }
            };
            arms.push(Arm { pattern, body, braced });
            if !self.is("}") && !self.newline_before() {
                let crowded = self.error("each `match` case goes on its own line");
                self.errors.push(crowded);
                self.skip_line();
            }
        }
        arms.shrink_to_fit();
        Ok((subject, arms))
    }
}
