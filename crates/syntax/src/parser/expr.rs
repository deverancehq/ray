use super::{Parser, Result};
use crate::ast::*;
use crate::{lex, TextPart, TokenKind};

impl Parser<'_> {
    pub(super) fn expr(&mut self) -> Result<Expr> {
        if !self.is("try") {
            return self.binary(1);
        }
        let start = self.advance().span;
        if self.is("{") {
            return Err(self
                .error("Ray has no `try { } catch`")
                .help("`try call()` propagates an error; `match call() { ... }` handles it"));
        }
        // `try` takes the call alone: `try f() > 1` compares its result.
        let value = self.unary()?;
        let mut or_fail = None;
        if self.eat("or") {
            let mut binding = None;
            if self.at_handler() {
                let name = self.ident("a name")?;
                self.advance();
                if !self.is("fail") {
                    let recovered = self.handler(value, name, start, true)?;
                    return self.operators(recovered, 1);
                }
                binding = Some(name);
            }
            self.expect("fail")?;
            or_fail = Some(OrFail { binding, error: Box::new(self.expr()?) });
        }
        let span = start.to(self.previous_span());
        let tried = Expr { kind: ExprKind::Try { value: Box::new(value), or_fail }, span };
        self.operators(tried, 1)
    }

    /// `name =>` after `or`.
    fn at_handler(&self) -> bool {
        matches!(self.peek(), TokenKind::Ident(_)) && matches!(self.peek_at(1), TokenKind::Punct("=>"))
    }

    /// What follows `or name =>`, written as the body of a `match` arm is.
    fn handler(
        &mut self,
        call: Expr,
        binding: (String, ray_source::Span),
        start: ray_source::Span,
        tried: bool,
    ) -> Result<Expr> {
        let braced = self.is("{");
        let body = if braced {
            self.block()?
        } else {
            let stmt = self.stmt()?;
            Block { span: stmt.span, stmts: vec![stmt] }
        };
        let span = start.to(self.previous_span());
        let kind = ExprKind::Recover { call: Box::new(call), binding, body, braced, tried };
        Ok(Expr { kind, span })
    }

    fn binary_op(&self) -> Option<BinaryOp> {
        use BinaryOp::*;
        let (TokenKind::Punct(p) | TokenKind::Keyword(p)) = self.peek() else { return None };
        // A leading `-` on a new line starts a new statement.
        if *p == "-" && self.newline_before() {
            return None;
        }
        [Add, Subtract, Multiply, Divide, Remainder, Equal, NotEqual, Less, LessEqual, Greater, GreaterEqual, And, Or]
            .into_iter()
            .find(|op| op.symbol() == *p)
    }

    fn binary(&mut self, min: u8) -> Result<Expr> {
        let left = self.unary()?;
        self.operators(left, min)
    }

    /// The binary operators that follow `left`.
    fn operators(&mut self, mut left: Expr, min: u8) -> Result<Expr> {
        let depth = self.depth;
        while let Some(op) = self.binary_op().filter(|op| op.precedence() >= min) {
            self.deeper()?;
            self.advance();
            // `call() or error => ...` is about the error of the call.
            if op == BinaryOp::Or && self.at_handler() {
                let binding = self.ident("a name")?;
                self.advance();
                let start = left.span;
                left = self.handler(left, binding, start, false)?;
                continue;
            }
            let right = if op == BinaryOp::Or && ["return", "fail", "break", "continue"].iter().any(|w| self.is(w)) {
                let exit = self.stmt()?;
                let span = exit.span;
                Expr { kind: ExprKind::Exit(Box::new(exit)), span }
            } else {
                self.binary(op.precedence() + 1)?
            };
            let span = left.span.to(right.span);
            left = Expr { kind: ExprKind::Binary { op, left: Box::new(left), right: Box::new(right) }, span };
        }
        self.depth = depth;
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr> {
        let depth = self.depth;
        self.deeper()?;
        let value = self.operand();
        self.depth = depth;
        value
    }

    fn operand(&mut self) -> Result<Expr> {
        if self.is("not") {
            // `not a == b` denies the comparison.
            let start = self.advance().span;
            let value = self.binary(BinaryOp::Equal.precedence())?;
            let span = start.to(value.span);
            return Ok(Expr { kind: ExprKind::Unary { op: UnaryOp::Not, value: Box::new(value) }, span });
        }
        let op = if self.is("-") {
            UnaryOp::Negate
        } else {
            return self.postfix();
        };
        let start = self.advance().span;
        // A negative number is one value: `-5.toString()` is about it.
        let number = matches!(self.peek(), TokenKind::Integer(_) | TokenKind::Number(_));
        let signed = op == UnaryOp::Negate && number && matches!(self.peek_at(1), TokenKind::Punct("."));
        let value = if signed { self.primary()? } else { self.unary()? };
        let span = start.to(value.span);
        let negated = Expr { kind: ExprKind::Unary { op, value: Box::new(value) }, span };
        if signed {
            return self.members(negated);
        }
        Ok(negated)
    }

    fn postfix(&mut self) -> Result<Expr> {
        let value = self.primary()?;
        self.members(value)
    }

    /// The calls, fields and indexes that follow a value.
    fn members(&mut self, mut expr: Expr) -> Result<Expr> {
        let depth = self.depth;
        loop {
            self.deeper()?;
            let start = expr.span;
            let kind = if self.eat(".") {
                let (name, name_span) = match self.name("a field or method") {
                    Ok(named) => named,
                    Err(error) if self.newline_before() || [")", ",", "]", "}"].iter().any(|p| self.is(p)) => {
                        self.errors.push(error);
                        let at = self.previous_span().end;
                        (MISSING.into(), ray_source::Span { start: at, end: at, ..self.previous_span() })
                    }
                    Err(error) => return Err(error),
                };
                ExprKind::Field { base: Box::new(expr), name, name_span }
            } else if self.is("(") && !self.newline_before() {
                self.advance();
                ExprKind::Call { callee: Box::new(expr), type_args: Vec::new(), args: self.call_args()? }
            } else if self.is("[") && !self.newline_before() {
                self.advance();
                let index = self.expr()?;
                self.expect("]")?;
                ExprKind::Index { base: Box::new(expr), index: Box::new(index) }
            } else if let Some(type_args) = self.type_args() {
                self.expect("(")?;
                ExprKind::Call { callee: Box::new(expr), type_args, args: self.call_args()? }
            } else if self.is("?") {
                return Err(self.question_mark());
            } else {
                self.depth = depth;
                return Ok(expr);
            };
            expr = Expr { kind, span: start.to(self.previous_span()) };
        }
    }

    /// `<T>(` written without spaces is a generic call; anything else is a comparison.
    fn type_args(&mut self) -> Option<Vec<crate::ast::TypeExpr>> {
        let adjacent = self.pos > 0 && self.previous_span().end == self.span().start;
        if !self.is("<") || !adjacent {
            return None;
        }
        let checkpoint = self.pos;
        self.advance();
        match self.list(">", Self::type_expr) {
            Ok(args) if self.is("(") => Some(args),
            _ => {
                self.pos = checkpoint;
                None
            }
        }
    }

    /// What follows the `(` of a call, with the block of its `children`.
    fn call_args(&mut self) -> Result<Vec<Arg>> {
        let mut args = self.bare(false, |p| p.list(")", Self::arg))?;
        if !self.bare && !self.newline_before() && self.is("{") {
            let block = self.block()?;
            let value = Expr { span: block.span, kind: ExprKind::Children(Box::new(block)) };
            args.push(Arg { name: Some("children".into()), name_span: None, value, mutable: false });
        }
        args.shrink_to_fit();
        Ok(args)
    }

    fn arg(&mut self) -> Result<Arg> {
        let mut name = None;
        let mut name_span = None;
        if matches!(self.peek(), TokenKind::Ident(_)) && matches!(self.peek_at(1), TokenKind::Punct(":")) {
            let (written, span) = self.ident("the argument")?;
            name = Some(written);
            name_span = Some(span);
            self.advance();
        }
        let mutable = self.eat("mutable");
        Ok(Arg { name, name_span, value: self.expr()?, mutable })
    }

    fn primary(&mut self) -> Result<Expr> {
        let start = self.span();
        if self.at_lambda() {
            return self.lambda();
        }
        if matches!(self.peek(), TokenKind::Ident(w) if w == "new" || w == "await") {
            if let Some(error) = self.habit() {
                return Err(error);
            }
        }
        let token = self.peek().clone();
        let kind = match token {
            TokenKind::Integer(digits) => {
                self.advance();
                ExprKind::Integer(digits)
            }
            TokenKind::Number(digits) => {
                self.advance();
                ExprKind::Number(digits)
            }
            TokenKind::Text(parts) => {
                self.advance();
                ExprKind::Text(self.text_segments(parts)?)
            }
            TokenKind::Ident(name) => {
                self.advance();
                ExprKind::Name(name)
            }
            TokenKind::Keyword(word @ ("true" | "false")) => {
                self.advance();
                ExprKind::Boolean(word == "true")
            }
            TokenKind::Keyword("none") => {
                self.advance();
                ExprKind::None
            }
            TokenKind::Punct("(") => {
                let open = self.advance().span;
                let inner = self.bare(false, Self::expr)?;
                self.expect(")").map_err(|d| d.secondary(open, "opened here"))?;
                ExprKind::Group(Box::new(inner))
            }
            TokenKind::Punct("[") => {
                self.advance();
                let outer = std::mem::replace(&mut self.bare, false);
                let items = self.list("]", |p| {
                    if p.is("if") || p.is("for") {
                        let stmt = p.stmt()?;
                        return Ok(Expr { span: stmt.span, kind: ExprKind::Element(Box::new(stmt)) });
                    }
                    let item = p.expr()?;
                    if p.is(":") {
                        return Err(p.error("a map is written with braces").help("write `{key: value}`"));
                    }
                    Ok(item)
                });
                self.bare = outer;
                ExprKind::List(items?)
            }
            // Blocks never reach here: arms and functions read their `{` first.
            TokenKind::Punct("{") => {
                self.advance();
                // The first item says whether this is a `Map` or a `Set`.
                let mut keyed = None;
                let entries = self.list("}", |p| {
                    let key = p.expr()?;
                    let value = if *keyed.get_or_insert_with(|| p.is(":")) {
                        p.expect(":")?;
                        Some(p.expr()?)
                    } else if p.is(":") {
                        return Err(p
                            .error("a `Set` holds values alone")
                            .help("a `Map` writes `key: value` in every entry"));
                    } else {
                        None
                    };
                    Ok((key, value))
                })?;
                if keyed == Some(false) {
                    ExprKind::Set(entries.into_iter().map(|(item, _)| item).collect())
                } else {
                    ExprKind::Map(entries.into_iter().filter_map(|(key, value)| Some((key, value?))).collect())
                }
            }
            TokenKind::Keyword("try") => return self.expr(),
            TokenKind::Keyword("if") => {
                let stmt = self.stmt()?;
                ExprKind::If(Box::new(stmt))
            }
            TokenKind::Keyword("match") => {
                self.advance();
                let (subject, arms) = self.match_parts()?;
                ExprKind::Match { subject: Box::new(subject), arms }
            }
            _ => {
                let error = self
                    .habit()
                    .unwrap_or_else(|| self.error("expected an expression").label("nothing that has a value"));
                if !self.half_written() {
                    return Err(error);
                }
                // Reported, and the rest of the statement still means something.
                self.errors.push(error);
                let at = self.previous_span().end;
                let span = ray_source::Span { start: at, end: at, ..self.previous_span() };
                return Ok(Expr { kind: ExprKind::Name(MISSING.into()), span });
            }
        };
        Ok(Expr { kind, span: start.to(self.previous_span()) })
    }

    /// A value missing where one was being written: `f(name: )`, `1 + )`. Only
    /// right after what asks for it, so that the parser always moves forward.
    fn half_written(&self) -> bool {
        // Something of this statement has to have been read: otherwise the
        // parser would give back the same place again and again.
        let asks = self.pos > self.statement
            && match &self.tokens[self.pos - 1].kind {
                TokenKind::Punct(p) => !matches!(*p, ")" | "]" | "}" | "{"),
                TokenKind::Keyword(k) => matches!(*k, "in" | "if" | "while" | "match" | "return" | "fail"),
                _ => false,
            };
        asks && (self.newline_before() || [")", ",", "]", "}"].iter().any(|p| self.is(p)))
    }

    fn at_lambda(&self) -> bool {
        match self.peek() {
            TokenKind::Ident(_) => matches!(self.peek_at(1), TokenKind::Punct("=>")),
            TokenKind::Punct("(") => {
                let mut depth = 0;
                for n in 0.. {
                    match self.peek_at(n) {
                        TokenKind::Punct("(") => depth += 1,
                        TokenKind::Punct(")") => depth -= 1,
                        TokenKind::Eof => return false,
                        _ => {}
                    }
                    if depth == 0 {
                        return matches!(self.peek_at(n + 1), TokenKind::Punct("=>"));
                    }
                }
                false
            }
            _ => false,
        }
    }

    fn lambda(&mut self) -> Result<Expr> {
        let start = self.span();
        let param = |p: &mut Self| {
            let (name, span) = p.ident("a parameter name")?;
            let ty = if p.eat(":") { Some(p.type_expr()?) } else { None };
            Ok(LambdaParam { name, ty, span })
        };
        let params = if self.eat("(") { self.list(")", param)? } else { vec![param(self)?] };
        self.expect("=>")?;
        let braced = self.is("{");
        let body = if braced {
            self.block()?
        } else {
            let value = self.expr()?;
            let span = value.span;
            Block { stmts: vec![Stmt { kind: StmtKind::Expr(value), span }], span }
        };
        let span = start.to(self.previous_span());
        Ok(Expr { kind: ExprKind::Lambda { params, body, braced }, span })
    }

    fn text_segments(&mut self, parts: Vec<TextPart>) -> Result<Vec<TextSegment>> {
        let mut segments = Vec::new();
        for part in parts {
            segments.push(match part {
                TextPart::Literal(s) => TextSegment::Literal(s),
                TextPart::Code(from, to) => {
                    let (tokens, _) = lex(self.file, self.source, from, to)?;
                    let depth = self.depth;
                    let mut inner = Parser {
                        source: self.source,
                        file: self.file,
                        tokens,
                        pos: 0,
                        statement: 0,
                        comments: &[],
                        bare: false,
                        depth,
                        errors: Vec::new(),
                    };
                    let expr = inner.expr()?;
                    if !inner.at_end() {
                        return Err(inner.error("unexpected code inside `{}`"));
                    }
                    TextSegment::Expr(Box::new(expr))
                }
            });
        }
        segments.shrink_to_fit();
        Ok(segments)
    }
}
