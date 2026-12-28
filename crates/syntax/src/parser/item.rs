use super::{Parser, Result};
use crate::ast::*;
use crate::TokenKind;
use rose_source::Diagnostic;

impl Parser<'_> {
    pub(super) fn top_level(&mut self, module: &mut Module) -> Result<()> {
        let start = self.span();
        let doc = self.doc_before(start.start);
        if self.eat("import") {
            let mut path = vec![self.ident("el nombre del módulo")?.0];
            while self.eat(".") {
                path.push(self.ident("el nombre del módulo")?.0);
            }
            module.imports.push(Import { path, span: start.to(self.previous_span()) });
            return Ok(());
        }
        let public = self.eat("public");
        let kind = if self.eat("type") {
            ItemKind::Type(self.type_decl()?)
        } else if self.eat("function") {
            ItemKind::Function(self.function()?)
        } else if self.eat("test") {
            ItemKind::Test(self.test()?)
        } else {
            return Err(self.foreign_keyword());
        };
        module.items.push(Item { public, doc, kind, span: start.to(self.previous_span()) });
        Ok(())
    }

    /// Error for code written by TypeScript habit.
    fn foreign_keyword(&self) -> Diagnostic {
        let help = match self.peek() {
            TokenKind::Ident(w) if w == "class" => "Rose no tiene clases: declara los datos con `type` y el comportamiento con `function`",
            TokenKind::Ident(w) if w == "interface" || w == "struct" || w == "enum" => "usa `type Nombre { campo: Tipo }` o `type Nombre = A | B`",
            TokenKind::Ident(w) if w == "const" || w == "let" || w == "var" => "en el nivel superior solo hay `import`, `type`, `function` y `test`",
            TokenKind::Ident(w) if w == "export" => "se escribe `public`",
            TokenKind::Ident(w) if w == "fn" || w == "func" || w == "def" || w == "async" => "se escribe `function`, sin `async`",
            _ => "aquí solo puede ir `import`, `type`, `function` o `test`",
        };
        self.error("declaración no válida").help(help)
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
        let (name, name_span) = self.ident("el nombre del tipo")?;
        let def = if self.eat("{") {
            TypeDef::Record(self.list("}", Self::field)?)
        } else {
            self.expect("=")?;
            // A leading `|` declares a single variant without fields.
            let leading = self.eat("|");
            let is_variant = matches!(self.peek(), TokenKind::Ident(_))
                && (leading || matches!(self.peek_at(1), TokenKind::Punct("(" | "|")));
            if is_variant {
                let mut variants = vec![self.variant()?];
                while self.eat("|") {
                    variants.push(self.variant()?);
                }
                TypeDef::Union(variants)
            } else {
                TypeDef::Alias(self.type_expr()?)
            }
        };
        Ok(TypeDecl { name, name_span, def })
    }

    fn field(&mut self) -> Result<Field> {
        let (name, span) = self.ident("el nombre del campo")?;
        self.expect(":")?;
        let ty = self.type_expr()?;
        Ok(Field { name, ty, span })
    }

    fn variant(&mut self) -> Result<Variant> {
        let (name, span) = self.ident("el nombre de la variante")?;
        let fields = if !self.newline_before() && self.eat("(") { self.list(")", Self::field)? } else { Vec::new() };
        Ok(Variant { name, fields, span })
    }

    fn function(&mut self) -> Result<Function> {
        let (name, name_span) = self.ident("el nombre de la función")?;
        if self.is("<") {
            return Err(self.error("las funciones genéricas no existen todavía").help("escribe el tipo concreto"));
        }
        self.expect("(")?;
        let params = self.list(")", |p| {
            let field = p.field()?;
            Ok(Param { name: field.name, ty: field.ty, span: field.span })
        })?;
        let ret = if self.eat(":") { Some(self.type_expr()?) } else { None };
        if self.is("=>") {
            return Err(self.error("el tipo de retorno va tras `:`"));
        }
        let fails = if self.eat("fails") { Some(self.type_expr()?) } else { None };
        let mut signature_end = self.previous_span().end;
        let uses = self.uses(&mut signature_end)?;
        let body = self.block()?;
        Ok(Function { name, name_span, params, ret, fails, uses, signature_end, body })
    }

    fn test(&mut self) -> Result<Function> {
        let name_span = self.span();
        let name = match self.peek().clone() {
            TokenKind::Text(parts) => match parts.as_slice() {
                [crate::TextPart::Literal(s)] => s.clone(),
                _ => return Err(self.error("el nombre de un test es texto sin interpolación")),
            },
            _ => return Err(self.error("se esperaba el nombre del test entre comillas")),
        };
        self.advance();
        let mut signature_end = name_span.end;
        let uses = self.uses(&mut signature_end)?;
        let body = self.block()?;
        Ok(Function { name, name_span, params: Vec::new(), ret: None, fails: None, uses, signature_end, body })
    }

    fn uses(&mut self, signature_end: &mut u32) -> Result<Vec<Permission>> {
        let mut uses = Vec::new();
        if !self.eat("uses") {
            return Ok(uses);
        }
        loop {
            let (name, span) = self.ident("un permiso")?;
            let mut host = None;
            if self.eat("(") {
                match self.advance().kind {
                    TokenKind::Text(parts) => match parts.as_slice() {
                        [crate::TextPart::Literal(s)] => host = Some(s.clone()),
                        _ => return Err(self.error("el host es texto sin interpolación")),
                    },
                    _ => return Err(self.error("se esperaba el host entre comillas")),
                }
                self.expect(")")?;
            }
            uses.push(Permission { name, host, span: span.to(self.previous_span()) });
            if !self.eat(",") {
                break;
            }
        }
        *signature_end = self.previous_span().end;
        Ok(uses)
    }
}
