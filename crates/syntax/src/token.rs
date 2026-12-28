use rose_source::Span;

#[derive(Clone, Debug, PartialEq)]
pub enum TextPart {
    Literal(String),
    /// Byte range of the code between `{` and `}`.
    Code(usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TokenKind {
    Ident(String),
    Keyword(&'static str),
    Integer(String),
    Number(String),
    Text(Vec<TextPart>),
    Punct(&'static str),
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
    pub newline_before: bool,
}

pub(crate) const KEYWORDS: &[&str] = &[
    "type", "function", "fails", "uses", "return", "fail", "try", "or", "match", "if", "else", "for",
    "in", "while", "break", "continue", "mutable", "import", "public", "test", "expect", "parallel",
    "true", "false", "none",
];

// Longest first: the lexer takes the first prefix that matches.
pub(crate) const PUNCT: &[&str] = &[
    "=>", "==", "!=", "<=", ">=", "&&", "||", "(", ")", "{", "}", "[", "]", ",", ".", ":", "?", "=",
    "<", ">", "+", "-", "*", "/", "%", "!", "|",
];
