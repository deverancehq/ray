use super::{Parser, Result};
use crate::ast::*;
use crate::TokenKind;
use ray_source::{Diagnostic, Span};

impl Parser<'_> {
    pub(super) fn top_level(&mut self, module: &mut Module) -> Result<()> {
        let start = self.span();
        let doc = self.doc_before(start.start);
        if self.eat("import") {
            let mut path = vec![self.ident("the module name")?.0];
            while self.eat(".") {
                path.push(self.ident("the module name")?.0);
            }
            let mut names = Vec::new();
            if !self.newline_before() && self.eat("{") {
                names = self.list("}", |p| p.name("a name of the module"))?;
                if names.is_empty() {
                    return Err(self.error("write the names to import, or remove the braces"));
                }
            }
            module.imports.push(Import { path, names, span: start.to(self.previous_span()) });
            return Ok(());
        }
        let public = self.eat("public");
        if matches!(self.peek(), TokenKind::Ident(_)) && matches!(self.peek_at(1), TokenKind::Punct("=" | ":")) {
            let (name, name_span) = self.ident("the constant name")?;
            let ty = if self.eat(":") { Some(self.type_expr()?) } else { None };
            self.expect("=")?;
            let value = self.expr()?;
            let kind = ItemKind::Constant { name, name_span, ty, value };
            module.items.push(Item { public, doc, kind, span: start.to(self.previous_span()) });
            return Ok(());
        }
        let native = matches!(self.peek(), TokenKind::Ident(w) if w == "native")
            && (matches!(self.peek_at(1), TokenKind::Keyword("type" | "function"))
                || matches!(self.peek_at(1), TokenKind::Ident(w) if w == "substitute"));
        let foreign = matches!(self.peek(), TokenKind::Ident(w) if w == "foreign")
            && matches!(self.peek_at(1), TokenKind::Keyword("function" | "type"));
        if native || foreign {
            self.advance();
        }
        let substitute = native
            && matches!(self.peek(), TokenKind::Ident(w) if w == "substitute")
            && matches!(self.peek_at(1), TokenKind::Keyword("function"));
        if substitute {
            self.advance();
        }
        // `suite` is a word only here, followed by the name in quotes.
        if !public
            && matches!(self.peek(), TokenKind::Ident(w) if w == "suite")
            && matches!(self.peek_at(1), TokenKind::Text(_))
        {
            return self.suite(module, start);
        }
        // Words only here, so that they stay free as names elsewhere.
        let benchmark = self.at_benchmark();
        let interface = matches!(self.peek(), TokenKind::Ident(w) if w == "interface")
            && matches!(self.peek_at(1), TokenKind::Ident(_));
        let kind = if interface {
            self.advance();
            ItemKind::Type(self.interface()?)
        } else if foreign && self.eat("type") {
            ItemKind::Type(self.foreign_type()?)
        } else if native && self.eat("type") {
            let (name, name_span) = self.ident("the type name")?;
            let type_params = self.type_params()?;
            ItemKind::Type(TypeDecl {
                name,
                name_span,
                type_params,
                def: TypeDef::Native,
                foreign: false,
                implements: Vec::new(),
                condition: None,
            })
        } else if self.eat("type") {
            ItemKind::Type(self.type_decl()?)
        } else if self.eat("function") {
            ItemKind::Function(Function { substitute, ..self.function(native, foreign)? })
        } else if benchmark {
            ItemKind::Test(self.benchmark()?)
        } else if self.eat("test") {
            ItemKind::Test(self.test()?)
        } else {
            return Err(self.foreign_keyword());
        };
        module.items.push(Item { public, doc, kind, span: start.to(self.previous_span()) });
        Ok(())
    }

    /// `foreign type Name { field: CType }`, or `foreign type Name` when C
    /// keeps what is inside to itself.
    fn foreign_type(&mut self) -> Result<TypeDecl> {
        let (name, name_span) = self.ident("the type name")?;
        let def = if self.eat("{") {
            TypeDef::Record(self.list("}", Self::field)?)
        } else if self.eat("=") {
            // A C union: one variant for each of its members.
            self.eat("|");
            let mut members = vec![self.variant()?];
            while self.eat("|") {
                members.push(self.variant()?);
            }
            TypeDef::Union(members)
        } else {
            TypeDef::Native
        };
        Ok(TypeDecl {
            name,
            name_span,
            type_params: Vec::new(),
            def,
            implements: Vec::new(),
            condition: None,
            foreign: true,
        })
    }

    /// Error for code written by TypeScript habit.
    fn foreign_keyword(&self) -> Diagnostic {
        let help = match self.peek() {
            TokenKind::Ident(w) if w == "class" => {
                "Ray has no classes: declare data with `type` and behaviour with `function`"
            }
            TokenKind::Ident(w) if w == "struct" || w == "enum" => {
                "use `type Name { field: Type }` or `type Name = A | B`"
            }
            TokenKind::Ident(w) if w == "implements" || w == "impl" => "write `type Name { .. } is Interface`",
            TokenKind::Ident(w) if w == "const" || w == "let" || w == "var" => {
                "there are no global variables: `name = value` declares a constant"
            }
            TokenKind::Ident(w) if w == "export" => "it is written `public`",
            TokenKind::Ident(w) if w == "fn" || w == "func" || w == "def" => "it is written `function`",
            TokenKind::Ident(w) if w == "async" => "there is no `async`: write `function`",
            _ => "only `import`, `type`, `function` or `test` can go here",
        };
        self.error("invalid declaration").help(help)
    }

    /// A leading `///` block that no declaration touches documents the module.
    pub(super) fn module_doc(&self) -> Option<String> {
        let mut lines = Vec::new();
        let mut end = 0;
        for c in self.comments {
            let gap = &self.source[end..c.span.start as usize];
            let apart = !gap.trim().is_empty() || gap.matches('\n').count() > usize::from(!lines.is_empty());
            if apart || !c.text.starts_with("///") {
                break;
            }
            let body = &c.text[3..];
            lines.push(body.strip_prefix(' ').unwrap_or(body));
            end = c.span.end as usize;
        }
        // Without the blank line it belongs to what follows.
        let blank = self.source[end..].split('\n').nth(1).is_some_and(|line| line.trim().is_empty());
        (!lines.is_empty() && blank).then(|| lines.join("\n"))
    }

    fn doc_before(&self, start: u32) -> Option<String> {
        let mut lines = Vec::new();
        let mut end = start as usize;
        for c in self.comments.iter().rev().filter(|c| c.span.start < start) {
            // Only contiguous `///` lines directly above the item.
            let gap = &self.source[c.span.end as usize..end];
            if !c.text.starts_with("///") || !gap.trim().is_empty() || gap.matches('\n').count() > 1 {
                break;
            }
            let body = &c.text[3..];
            lines.push(body.strip_prefix(' ').unwrap_or(body).to_string());
            end = c.span.start as usize;
        }
        lines.reverse();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn type_decl(&mut self) -> Result<TypeDecl> {
        let (name, name_span) = self.ident("the type name")?;
        let type_params = self.type_params()?;
        let def = if self.eat("{") {
            TypeDef::Record(self.list("}", Self::field)?)
        } else if let Err(error) = self.expect("=") {
            self.errors.push(error);
            let at = self.previous_span();
            TypeDef::Alias(TypeExpr {
                path: vec![MISSING.into()],
                args: Vec::new(),
                fails: None,
                optional: false,
                span: at,
            })
        } else {
            // A leading `|` declares a single variant without fields.
            let leading = self.eat("|");
            let is_variant = matches!(self.peek(), TokenKind::Ident(_))
                && (leading || matches!(self.peek_at(1), TokenKind::Punct("(" | "|")));
            if is_variant {
                let mut variants = vec![self.variant()?];
                while self.eat("|") {
                    let next = self.variant();
                    match self.soft(next) {
                        Some(variant) => variants.push(variant),
                        None => break,
                    }
                }
                TypeDef::Union(variants)
            } else {
                let ty = self.type_expr();
                let at = self.previous_span();
                let unwritten =
                    TypeExpr { path: vec![MISSING.into()], args: Vec::new(), fails: None, optional: false, span: at };
                TypeDef::Alias(self.soft(ty).unwrap_or(unwritten))
            }
        };
        let mut condition = None;
        if matches!(def, TypeDef::Alias(_)) && matches!(self.peek(), TokenKind::Ident(w) if w == "where") {
            self.advance();
            condition = Some(Box::new(self.condition()?));
        }
        let mut implements = Vec::new();
        if !self.newline_before() && matches!(self.peek(), TokenKind::Ident(w) if w == "is") {
            self.advance();
            loop {
                implements.push(self.type_expr()?);
                if !self.eat(",") {
                    break;
                }
            }
        }
        Ok(TypeDecl { name, name_span, type_params, def, implements, condition, foreign: false })
    }

    fn interface(&mut self) -> Result<TypeDecl> {
        let (name, name_span) = self.ident("the interface name")?;
        let type_params = self.type_params()?;
        let open = self.expect("{")?;
        let mut methods = Vec::new();
        while !self.eat("}") {
            if self.at_end() || self.starts_item() {
                let error = self.error("missing `}`").secondary(open, "this interface is never closed");
                self.errors.push(error);
                break;
            }
            methods.push(self.method()?);
        }
        let def = TypeDef::Interface(methods);
        Ok(TypeDecl { name, name_span, type_params, def, implements: Vec::new(), condition: None, foreign: false })
    }

    /// `name(self, a: A): R fails E uses p`
    fn method(&mut self) -> Result<MethodSig> {
        let start = self.span();
        let doc = self.doc_before(start.start);
        let (name, name_span) = self.name("the method name")?;
        self.expect("(")?;
        if !matches!(self.peek(), TokenKind::Ident(w) if w == "self") {
            return Err(self
                .error("the first parameter of a method is `self`")
                .help("write `name(self, other: Type)`"));
        }
        self.advance();
        let mut params = Vec::new();
        while self.eat(",") && !self.is(")") {
            let (name, span) = self.ident("the parameter name")?;
            let ty = self.annotation();
            params.push(Param { doc: self.doc_before(span.start), name, ty, span, mutable: false, default: None });
        }
        self.expect(")")?;
        let ret = if self.eat(":") { Some(self.type_expr()?) } else { None };
        let fails = if self.eat("fails") { Some(self.fails_type()?) } else { None };
        let mut end = self.previous_span().end;
        let uses = self.uses(&mut end)?;
        let span = start.to(self.previous_span());
        Ok(MethodSig { doc, name, name_span, params, ret, fails, uses, span })
    }

    fn type_params(&mut self) -> Result<Vec<(String, ray_source::Span)>> {
        if !self.eat("<") {
            return Ok(Vec::new());
        }
        self.list(">", |p| {
            let parameter = p.ident("a type parameter")?;
            if p.is(":") {
                let error = p.error("only a function bounds its type parameters");
                p.errors.push(error.help("write the bound on the functions that use the type: `<T: Shape>`"));
                p.advance();
                p.ident("the bound")?;
            }
            Ok(parameter)
        })
    }

    fn field(&mut self) -> Result<Field> {
        let (name, span) = self.name("the field name")?;
        let ty = self.annotation();
        let default = if self.eat("=") {
            let value = self.expr();
            self.soft(value)
        } else {
            None
        };
        Ok(Field { doc: self.doc_before(span.start), name, ty, span, default })
    }

    /// `: Type`. Half written, it is reported and the name is kept, so that an
    /// editor still knows the declaration around it.
    fn annotation(&mut self) -> TypeExpr {
        match self.expect(":").and_then(|_| self.type_expr()) {
            Ok(ty) => ty,
            Err(error) => {
                self.errors.push(error);
                while !self.at_end() && !self.newline_before() && ![",", ")", "{", "}"].iter().any(|p| self.is(p)) {
                    self.advance();
                }
                let at = self.previous_span().end;
                let span = ray_source::Span { start: at, end: at, ..self.previous_span() };
                TypeExpr { path: vec![MISSING.into()], args: Vec::new(), fails: None, optional: false, span }
            }
        }
    }

    /// Keeps what was parsed when a later part of a signature was not.
    fn soft<T>(&mut self, result: Result<T>) -> Option<T> {
        result.map_err(|error| self.errors.push(error)).ok()
    }

    fn params(&mut self) -> Result<Vec<Param>> {
        let opened = self.expect("(");
        if self.soft(opened).is_none() {
            return Ok(Vec::new());
        }
        let open = self.previous_span();
        let mut params = Vec::new();
        while !self.eat(")") {
            // Where C takes a variable number of arguments: kept as a parameter
            // of that name, which only a foreign function may have.
            if self.is("...") {
                self.advance();
                let span = self.previous_span();
                let path = vec!["Unit".into()];
                let ty = TypeExpr { path, args: Vec::new(), fails: None, optional: false, span };
                params.push(Param { doc: None, name: "...".into(), ty, span, mutable: false, default: None });
                if !self.eat(",") {
                    let closed = self.expect(")").map_err(|d| d.secondary(open, "opened here"));
                    self.soft(closed);
                    break;
                }
                continue;
            }
            let mutable = self.eat("mutable");
            let name = self.ident("the parameter name");
            let Some((name, span)) = self.soft(name) else { break };
            let ty = self.annotation();
            let default = if self.eat("=") {
                let value = self.expr();
                self.soft(value)
            } else {
                None
            };
            params.push(Param { doc: self.doc_before(span.start), name, ty, span, mutable, default });
            if !self.eat(",") {
                let closed = self.expect(")").map_err(|d| d.secondary(open, "opened here"));
                self.soft(closed);
                break;
            }
        }
        params.shrink_to_fit();
        Ok(params)
    }

    fn variant(&mut self) -> Result<Variant> {
        let (name, span) = self.name("the variant name")?;
        let fields = if !self.newline_before() && self.eat("(") { self.list(")", Self::field)? } else { Vec::new() };
        Ok(Variant { doc: self.doc_before(span.start), name, fields, span })
    }

    fn function(&mut self, native: bool, foreign: bool) -> Result<Function> {
        let (name, name_span) = self.name("the function name")?;
        let mut bounds = Vec::new();
        let type_params = if self.eat("<") {
            self.list(">", |p| {
                let (name, span) = p.ident("a type parameter")?;
                if p.eat(":") {
                    bounds.push((name.clone(), p.ident("`Number` or `Ordered`")?.0));
                }
                Ok((name, span))
            })?
        } else {
            Vec::new()
        };
        let params = self.params()?;
        let ret = if self.eat(":") {
            let ty = self.type_expr();
            self.soft(ty)
        } else {
            None
        };
        if self.is("=>") {
            return Err(self.error("the return type goes after `:`"));
        }
        let fails_at = self.previous_span().end;
        let fails = if self.eat("fails") {
            let ty = self.fails_type();
            self.soft(ty)
        } else {
            None
        };
        let mut signature_end = self.previous_span().end;
        let uses = self.uses(&mut signature_end);
        let uses = self.soft(uses).unwrap_or_else(|| {
            while !self.at_end() && !self.newline_before() && !self.is("{") {
                self.advance();
            }
            Vec::new()
        });
        if self.is("fails") {
            return Err(self
                .error("`fails` goes before `uses`")
                .help("write `function name(): Result fails Error uses console`"));
        }
        let foreign = if foreign {
            if !matches!(self.peek(), TokenKind::Ident(w) if w == "from") {
                return Err(self
                    .error("a `foreign function` names its library")
                    .help("write `foreign function name(...) from \"c\"`"));
            }
            self.advance();
            let library = if matches!(self.peek(), TokenKind::Ident(w) if w == "address") {
                self.advance();
                None
            } else {
                Some(self.literal_text("the library name")?)
            };
            let symbol = if matches!(self.peek(), TokenKind::Ident(w) if w == "as") {
                self.advance();
                Some(self.literal_text("the C symbol")?)
            } else {
                None
            };
            Some(Foreign { library, symbol })
        } else {
            None
        };
        if let Some(dots) = params.iter().find(|p| p.name == "...").filter(|_| foreign.is_none()) {
            let help = "only a `foreign function` takes `...`: take a `List<T>` instead";
            self.errors.push(Diagnostic::error("syntax", dots.span, "Ray has no variadic functions").help(help));
        }
        let empty = Block { stmts: Vec::new(), span: self.previous_span() };
        let body = if native || foreign.is_some() {
            empty
        } else if self.is("{") {
            self.block()?
        } else {
            let missing = self.error("expected `{`");
            self.errors.push(missing);
            empty
        };
        Ok(Function {
            name,
            name_span,
            type_params,
            params,
            ret,
            fails,
            uses,
            fails_at,
            signature_end,
            bounds,
            native,
            substitute: false,
            foreign,
            body,
            suite: None,
        })
    }

    /// The name of a test or a suite: a text without interpolation.
    fn title(&mut self) -> Result<(String, Span)> {
        let span = self.span();
        let name = match self.peek().clone() {
            TokenKind::Text(parts) => match parts.as_slice() {
                [crate::TextPart::Literal(s)] => s.clone(),
                _ => return Err(self.error("a test name is a text without interpolation")),
            },
            _ => return Err(self.error("expected the test name in quotes")),
        };
        self.advance();
        Ok((name, span))
    }

    /// `with a(), b()`: the substitutes, as the statements they become.
    fn provided(&mut self) -> Result<Vec<Stmt>> {
        let mut provided = Vec::new();
        if matches!(self.peek(), TokenKind::Ident(w) if w == "with") {
            self.advance();
            loop {
                let value = self.condition()?;
                provided.push(Stmt { span: value.span, kind: StmtKind::With(value) });
                if !self.eat(",") {
                    break;
                }
            }
        }
        Ok(provided)
    }

    fn suite(&mut self, module: &mut Module, start: Span) -> Result<()> {
        self.advance();
        let (name, name_span) = self.title()?;
        let with = self.provided()?;
        let mut unused = 0;
        let uses = self.uses(&mut unused)?;
        self.expect("{")?;
        let first = module.items.len();
        while !self.eat("}") {
            let from = self.span();
            let doc = self.doc_before(from.start);
            let benchmark = self.at_benchmark();
            if !benchmark && !self.eat("test") {
                return Err(self.error("a suite holds tests").help("write `test \"name\" { ... }`"));
            }
            let mut test = if benchmark { self.benchmark()? } else { self.test()? };
            let marker = if benchmark { BENCHMARK.to_string() } else { String::new() };
            test.name = format!("{marker}{name}: {}", test.name.trim_start_matches(BENCHMARK));
            test.body.stmts.splice(0..0, with.iter().cloned());
            test.uses.splice(0..0, uses.iter().cloned());
            test.suite = Some(Box::new(Suite { name_span, span: from, with: with.len(), uses: uses.len() }));
            let span = from.to(self.previous_span());
            module.items.push(Item { public: false, doc, kind: ItemKind::Test(test), span });
        }
        let whole = start.to(self.previous_span());
        for item in &mut module.items[first..] {
            if let ItemKind::Test(Function { suite: Some(suite), .. }) = &mut item.kind {
                suite.span = whole;
            }
        }
        Ok(())
    }

    /// `benchmark` is a word only here, followed by the name in quotes.
    fn at_benchmark(&self) -> bool {
        matches!(self.peek(), TokenKind::Ident(w) if w == "benchmark") && matches!(self.peek_at(1), TokenKind::Text(_))
    }

    fn benchmark(&mut self) -> Result<Function> {
        self.advance();
        let mut benchmark = self.test()?;
        if !benchmark.params.is_empty() {
            return Err(self
                .error("a benchmark takes no parameters")
                .help("build the values inside it, or write a `test` to generate them"));
        }
        benchmark.name.insert(0, BENCHMARK);
        Ok(benchmark)
    }

    fn test(&mut self) -> Result<Function> {
        let (name, name_span) = self.title()?;
        // Parameters are generated: the test runs once for each set.
        let params = if self.is("(") { self.params()? } else { Vec::new() };
        let mut signature_end = self.previous_span().end;
        let provided = self.provided()?;
        if !provided.is_empty() {
            signature_end = self.previous_span().end;
        }
        let uses = self.uses(&mut signature_end)?;
        let mut body = self.block()?;
        body.stmts.splice(0..0, provided);
        Ok(Function {
            name,
            name_span,
            type_params: Vec::new(),
            params,
            ret: None,
            fails: None,
            uses,
            fails_at: signature_end,
            signature_end,
            bounds: Vec::new(),
            native: false,
            substitute: false,
            foreign: None,
            body,
            suite: None,
        })
    }

    fn uses(&mut self, signature_end: &mut u32) -> Result<Vec<Permission>> {
        let mut uses = Vec::new();
        if !self.eat("uses") {
            return Ok(uses);
        }
        loop {
            let (name, span) = self.ident("a permission")?;
            let mut host = None;
            if self.eat("(") {
                match self.advance().kind {
                    TokenKind::Text(parts) => match parts.as_slice() {
                        [crate::TextPart::Literal(s)] => host = Some(s.clone()),
                        _ => return Err(self.error("the host is a text without interpolation")),
                    },
                    _ => return Err(self.error("expected the host in quotes")),
                }
                self.expect(")")?;
            }
            uses.push(Permission { name, host, span: span.to(self.previous_span()) });
            if !self.eat(",") {
                break;
            }
        }
        *signature_end = self.previous_span().end;
        uses.shrink_to_fit();
        Ok(uses)
    }
}
