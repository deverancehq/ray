mod expr;
mod habits;
mod item;
mod pattern;
mod stmt;
mod ty;

use crate::{ast, lex, Comment, Token, TokenKind};
use rose_source::{Diagnostic, Diagnostics, Span};

#[derive(Clone)]
pub struct Parsed {
    pub module: ast::Module,
    pub comments: Vec<Comment>,
    pub diagnostics: Diagnostics,
}

pub fn parse(file: u32, source: &str) -> Parsed {
    let empty = ast::Module { imports: Vec::new(), items: Vec::new() };
    let (tokens, comments) = match lex(file, source, 0, source.len()) {
        Ok(lexed) => lexed,
        Err(d) => return Parsed { module: empty, comments: Vec::new(), diagnostics: vec![d] },
    };
    let mut parser = Parser { source, file, tokens, pos: 0, comments: &comments, depth: 0, errors: Vec::new() };
    let mut module = empty;
    let mut diagnostics = Vec::new();
    while !parser.at_end() {
        if let Err(d) = parser.top_level(&mut module) {
            diagnostics.push(d);
            parser.recover();
            parser.depth = 0;
        }
    }
    diagnostics.append(&mut parser.errors);
    diagnostics.sort_by_key(|d| d.span.start);
    Parsed { module, comments, diagnostics }
}

pub(crate) type Result<T> = std::result::Result<T, Diagnostic>;

pub(crate) struct Parser<'a> {
    source: &'a str,
    file: u32,
    tokens: Vec<Token>,
    pos: usize,
    comments: &'a [Comment],
    /// How deep the tree being built is.
    depth: usize,
    /// Errors of statements that were skipped to keep parsing their block.
    errors: Diagnostics,
}

/// Far beyond any real program; keeps every later recursion within the stack.
const DEPTH: usize = 500;

impl Parser<'_> {
    /// Counts one more level of the tree; the caller restores `depth`.
    fn deeper(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > DEPTH {
            return Err(self.error("this is nested too deeply").help("split it into smaller functions or variables"));
        }
        Ok(())
    }

    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn peek_at(&self, n: usize) -> &TokenKind {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].kind
    }

    fn span(&self) -> Span {
        self.tokens[self.pos].span
    }

    fn previous_span(&self) -> Span {
        self.tokens[self.pos.saturating_sub(1)].span
    }

    fn newline_before(&self) -> bool {
        self.tokens[self.pos].newline_before
    }

    fn at_end(&self) -> bool {
        matches!(self.peek(), TokenKind::Eof)
    }

    fn advance(&mut self) -> Token {
        let token = self.tokens[self.pos].clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        token
    }

    fn is(&self, text: &str) -> bool {
        matches!(self.peek(), TokenKind::Punct(p) | TokenKind::Keyword(p) if *p == text)
    }

    fn eat(&mut self, text: &str) -> bool {
        let found = self.is(text);
        if found {
            self.advance();
        }
        found
    }

    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::error("syntax", self.span(), message)
    }

    fn expect(&mut self, text: &str) -> Result<Span> {
        if self.is(text) {
            Ok(self.advance().span)
        } else {
            Err(self.error(format!("expected `{text}`")))
        }
    }

    fn ident(&mut self, what: &str) -> Result<(String, Span)> {
        match self.peek().clone() {
            TokenKind::Ident(name) => Ok((name, self.advance().span)),
            TokenKind::Keyword(k) => Err(self.error(format!("`{k}` is a reserved word")).help(format!("use another name for {what}"))),
            _ => Err(self.error(format!("expected {what}"))),
        }
    }

    /// Parses `item (, item)* [,]` up to and including `close`.
    fn list<T>(&mut self, close: &str, mut item: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let open = self.previous_span();
        let mut items = Vec::new();
        while !self.eat(close) {
            items.push(item(self)?);
            if !self.eat(",") {
                self.expect(close).map_err(|d| d.secondary(open, "opened here"))?;
                break;
            }
        }
        Ok(items)
    }

    /// Skips to the next line that can start a top-level item.
    fn recover(&mut self) {
        loop {
            self.advance();
            let starts = ["type", "function", "test", "public", "import"].iter().any(|k| self.is(k));
            if self.at_end() || (starts && self.newline_before()) {
                break;
            }
        }
    }
}
