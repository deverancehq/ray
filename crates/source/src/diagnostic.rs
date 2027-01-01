use crate::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// A text replacement that may resolve a diagnostic.
#[derive(Clone, Debug)]
pub struct Fix {
    pub span: Span,
    pub replacement: String,
    /// `check --fix` applies it. A guess is only shown.
    pub safe: bool,
}

/// Another place that explains the problem.
#[derive(Clone, Debug)]
pub struct Label {
    pub span: Span,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    /// Written under the span.
    pub label: Option<String>,
    pub secondary: Vec<Label>,
    /// Why the rule exists.
    pub notes: Vec<String>,
    /// How to solve it, in words.
    pub help: Option<String>,
    pub fix: Option<Fix>,
    /// Ways out that change what the program does: an editor offers them.
    pub remedies: Vec<Remedy>,
}

/// One of several solutions; which one is meant only the author knows.
#[derive(Clone, Debug)]
pub enum Remedy {
    /// The optional at `span` falls back to `value` when it is `none`.
    Default { span: Span, value: &'static str },
    /// A `match` around the statement that uses the optional variable at
    /// `span`; `ty` is what it holds.
    Match { span: Span, ty: String },
    /// `span` written between `before` and `after`.
    Wrap { span: Span, before: &'static str, after: &'static str },
}

impl Diagnostic {
    pub fn error(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            code,
            message: message.into(),
            span,
            label: None,
            secondary: Vec::new(),
            notes: Vec::new(),
            help: None,
            fix: None,
            remedies: Vec::new(),
        }
    }

    pub fn warning(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Self { severity: Severity::Warning, ..Self::error(code, span, message) }
    }

    pub fn label(mut self, text: impl Into<String>) -> Self {
        self.label = Some(text.into());
        self
    }

    pub fn secondary(mut self, span: Span, text: impl Into<String>) -> Self {
        self.secondary.push(Label { span, text: text.into() });
        self
    }

    pub fn note(mut self, text: impl Into<String>) -> Self {
        self.notes.push(text.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn remedy(mut self, remedy: Remedy) -> Self {
        self.remedies.push(remedy);
        self
    }

    /// A change that is known to be right.
    pub fn fix(mut self, span: Span, replacement: impl Into<String>) -> Self {
        self.fix = Some(Fix { span, replacement: replacement.into(), safe: true });
        self
    }

    /// A change that is probably what was meant.
    pub fn suggest(mut self, span: Span, replacement: impl Into<String>) -> Self {
        self.fix = Some(Fix { span, replacement: replacement.into(), safe: false });
        self
    }

    /// "Did you mean" for a misspelled name, when something is close enough.
    pub fn did_you_mean<'a>(self, span: Span, written: &str, known: impl IntoIterator<Item = &'a str>) -> Self {
        match crate::closest(written, known) {
            Some(found) => self.help(format!("did you mean `{found}`?")).suggest(span, found),
            None => self,
        }
    }
}

pub type Diagnostics = Vec<Diagnostic>;
