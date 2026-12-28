//! Output buffer: indentation, comments and blank lines.
use rose_source::Span;
use rose_syntax::Comment;

pub struct Printer<'a> {
    pub source: &'a str,
    comments: &'a [Comment],
    next: usize,
    out: String,
    pub indent: usize,
}

impl<'a> Printer<'a> {
    pub fn new(source: &'a str, comments: &'a [Comment]) -> Self {
        Printer { source, comments, next: 0, out: String::new(), indent: 0 }
    }

    pub fn slice(&self, span: Span) -> &'a str {
        &self.source[span.start as usize..span.end as usize]
    }

    /// Whether the author broke lines between the two offsets.
    pub fn broken(&self, from: u32, to: u32) -> bool {
        from < to && self.source[from as usize..to as usize].contains('\n')
    }

    pub fn push(&mut self, text: &str) {
        if self.out.ends_with('\n') {
            self.out.push_str(&"  ".repeat(self.indent));
        }
        self.out.push_str(text);
    }

    pub fn newline(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    /// Characters already written on the current line.
    pub fn column(&self) -> usize {
        self.out.rsplit('\n').next().map_or(0, |l| l.chars().count())
    }

    /// Keeps one blank line where the author left one before `position`.
    fn blank_before(&mut self, position: u32) {
        let before = self.source[..position as usize].trim_end();
        let gap = &self.source[before.len()..position as usize];
        let opened = self.out.trim_end().ends_with(['{', '[', '(']);
        if gap.matches('\n').count() > 1 && !opened && !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    /// Writes the comments found before `position`, then prepares its line.
    pub fn start_line(&mut self, position: u32) {
        self.newline();
        self.flush(position);
        self.blank_before(position);
    }

    pub fn has_comments_before(&self, position: u32) -> bool {
        self.comments.get(self.next).is_some_and(|c| c.span.start < position)
    }

    pub fn flush(&mut self, position: u32) {
        while let Some(comment) = self.comments.get(self.next).filter(|c| c.span.start < position) {
            self.next += 1;
            if comment.own_line || self.out.is_empty() {
                self.newline();
                self.blank_before(comment.span.start);
                self.push(&comment.text);
            } else {
                self.trailing(&comment.text);
            }
            self.newline();
        }
    }

    fn trailing(&mut self, text: &str) {
        let end = self.out.trim_end_matches('\n').len();
        self.out.insert_str(end, &format!("  {text}"));
    }

    /// A comment on the same line as the text ending at `end`.
    pub fn end_line(&mut self, end: u32) {
        let Some(comment) = self.comments.get(self.next) else { return };
        if !comment.own_line && comment.span.start >= end && !self.broken(end, comment.span.start) {
            self.next += 1;
            self.push(&format!("  {}", comment.text));
        }
    }

    /// One blank line between top-level items.
    pub fn separate(&mut self) {
        self.newline();
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    /// `open a, b close`, one per line when the author broke it.
    pub fn list<T>(
        &mut self,
        brackets: (&str, &str),
        items: &[T],
        multiline: bool,
        span: impl Fn(&T) -> Span,
        mut print: impl FnMut(&mut Self, &T),
    ) {
        let spaced = brackets.0 == "{";
        self.push(brackets.0);
        if multiline && !items.is_empty() {
            self.indent += 1;
            for item in items {
                self.start_line(span(item).start);
                print(self, item);
                self.push(",");
                self.end_line(span(item).end);
            }
            self.indent -= 1;
            self.newline();
        } else {
            if spaced {
                self.push(" ");
            }
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    self.push(", ");
                }
                print(self, item);
            }
            if spaced {
                self.push(" ");
            }
        }
        self.push(brackets.1);
    }

    pub fn finish(mut self) -> String {
        self.flush(self.source.len() as u32);
        let mut out = self.out.trim_end().to_string();
        out.push('\n');
        out
    }
}
