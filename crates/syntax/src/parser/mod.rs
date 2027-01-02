mod expr;
mod habits;
mod item;
mod pattern;
mod stmt;
mod ty;

use crate::{ast, lex, Comment, Token, TokenKind};
use ray_source::{Diagnostic, Diagnostics, Span};

#[derive(Clone)]
pub struct Parsed {
    pub module: ast::Module,
    pub comments: Vec<Comment>,
    pub diagnostics: Diagnostics,
    /// What the parser read; empty when the source could not be lexed.
    pub tokens: Vec<Token>,
}

pub fn parse(file: u32, source: &str) -> Parsed {
    let empty = ast::Module { doc: None, imports: Vec::new(), items: Vec::new() };
    let mut readable = source.to_string();
    let mut unreadable = Vec::new();
    let (tokens, comments) = loop {
        match lex(file, &readable, 0, readable.len()) {
            Ok(lexed) => break lexed,
            Err(d) => {
                let start = d.span.start as usize;
                let end = readable.get(start..).and_then(|rest| rest.find('\n')).map_or(readable.len(), |i| start + i);
                unreadable.push(d);
                // Spaces of the same length, so that every position holds.
                if start >= end || !readable.is_char_boundary(start) || unreadable.len() > LINES {
                    return Parsed { module: empty, comments: Vec::new(), diagnostics: unreadable, tokens: Vec::new() };
                }
                readable.replace_range(start..end, &" ".repeat(end - start));
            }
        }
    };
    let mut parser = Parser {
        source: &readable,
        file,
        tokens,
        pos: 0,
        statement: 0,
        comments: &comments,
        depth: 0,
        bare: false,
        errors: Vec::new(),
    };
    let mut module = empty;
    module.doc = parser.module_doc();
    let mut diagnostics = Vec::new();
    while !parser.at_end() {
        if let Err(d) = parser.top_level(&mut module) {
            diagnostics.push(d);
            parser.recover();
            parser.depth = 0;
        }
    }
    diagnostics.append(&mut parser.errors);
    // What follows from the blanked text would only be noise.
    if !unreadable.is_empty() {
        unreadable.truncate(1);
        diagnostics = unreadable;
    }
    diagnostics.sort_by_key(|d| d.span.start);
    module.items.shrink_to_fit();
    module.imports.shrink_to_fit();
    let tokens = parser.tokens;
    Parsed { module, comments, diagnostics, tokens }
}

/// Lines that may be skipped before giving a file up.
const LINES: usize = 20;

pub(crate) type Result<T> = std::result::Result<T, Diagnostic>;

pub(crate) struct Parser<'a> {
    source: &'a str,
    file: u32,
    tokens: Vec<Token>,
    pos: usize,
    /// First token of the statement being read.
    statement: usize,
    comments: &'a [Comment],
    /// Reading a condition: a `{` after a call opens the block, not children.
    bare: bool,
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

    fn previous_is(&self, name: &str) -> bool {
        let previous = &self.tokens[self.pos.saturating_sub(1)];
        matches!(&previous.kind, TokenKind::Ident(found) if found == name)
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
            TokenKind::Keyword(k) => {
                Err(self.error(format!("`{k}` is a reserved word")).help(format!("use another name for {what}")))
            }
            _ => Err(self.error(format!("expected {what}"))),
        }
    }

    /// A text literal without interpolation, such as a library name.
    fn literal_text(&mut self, what: &str) -> Result<String> {
        match self.peek().clone() {
            TokenKind::Text(parts) => match parts.as_slice() {
                [crate::TextPart::Literal(text)] => {
                    self.advance();
                    Ok(text.clone())
                }
                _ => Err(self.error(format!("{what} must be a text without interpolation"))),
            },
            _ => Err(self.error(format!("expected {what} in quotes"))),
        }
    }

    /// A name of a function, field, method or member: keywords are allowed.
    fn name(&mut self, what: &str) -> Result<(String, Span)> {
        match self.peek().clone() {
            TokenKind::Ident(name) => Ok((name, self.advance().span)),
            TokenKind::Keyword(word) => Ok((word.to_string(), self.advance().span)),
            _ => Err(self.error(format!("expected {what}"))),
        }
    }

    /// Parses `item (, item)* [,]` up to and including `close`.
    fn list<T>(&mut self, close: &str, mut item: impl FnMut(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let open = self.previous_span();
        let mut items = Vec::new();
        loop {
            // `List<T>=` closes the list and then assigns.
            if close == ">" {
                self.split_greater_equal();
            }
            if self.eat(close) {
                break;
            }
            // Nothing more of this list can follow: it was left open.
            if self.at_end() || [")", "]", "}"].iter().any(|p| *p != close && self.is(p)) || self.starts_item() {
                let error = self.error(format!("expected `{close}`")).secondary(open, "opened here");
                self.errors.push(error);
                break;
            }
            match item(self) {
                Ok(found) => items.push(found),
                // It ran into the next line: the list was left open.
                Err(error) if self.newline_before() => {
                    self.errors.push(error);
                    break;
                }
                Err(error) => return Err(error),
            }
            if !self.eat(",") {
                if close == ">" {
                    self.split_greater_equal();
                }
                // Left open, what was listed still stands.
                let closed = self.expect(close).map_err(|d| d.secondary(open, "opened here"));
                if let Err(error) = closed {
                    self.errors.push(error);
                }
                break;
            }
        }
        // The tree is kept whole: no room is held that will not be used.
        items.shrink_to_fit();
        Ok(items)
    }

    /// Reads a `>=` as `>` followed by `=`.
    fn split_greater_equal(&mut self) {
        if !self.is(">=") {
            return;
        }
        let mut first = self.tokens[self.pos].clone();
        let middle = first.span.start + 1;
        let second = &mut self.tokens[self.pos];
        second.kind = TokenKind::Punct("=");
        second.span.start = middle;
        second.newline_before = false;
        first.kind = TokenKind::Punct(">");
        first.span.end = middle;
        self.tokens.insert(self.pos, first);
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
